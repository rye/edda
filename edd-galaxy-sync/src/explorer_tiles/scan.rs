//! The first phase: read the stored systems in heap order into address buckets.
use super::{
	builder::Builder,
	format::Format,
	options::BuildOptions,
	pacing::Ranges,
	scratch::{self, partition_file},
	state::{Phase, State},
	stop::Stop,
};
use crate::database::{Cause, Connection, tiles as stored, tiles::ScannedSystem};
use anyhow::{Result, ensure};
use edd_galaxy::{
	explorer::{Fine, LEAF_RECORD_BYTES, System, UNKNOWN_DAY, day_number},
	storage_limit::check_space,
};
use serde_json::json;
use std::{
	fs::{self, OpenOptions},
	io::Write,
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};

/// Scratch bytes buffered in memory before a checkpoint.
pub(super) const FLUSH_BYTES: usize = 64 << 20;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(30);
const MAX_RETRIES: u32 = 5;

/// What one scanned row contributes.
pub(super) enum Read {
	Placed(System),
	Missing,
	Outside,
	InvalidKey,
}

pub(super) fn classify(row: &ScannedSystem) -> Result<Read> {
	let Ok(address) = u64::try_from(row.address) else {
		return Ok(Read::InvalidKey);
	};
	Ok(place_row(
		address,
		[row.x, row.y, row.z],
		row.seen.map_or(UNKNOWN_DAY, day_number),
		u8::try_from(row.flags)?,
	))
}

pub(super) fn place_row(address: u64, coords: [Option<f32>; 3], day: u16, flags: u8) -> Read {
	let [Some(x), Some(y), Some(z)] = coords else {
		return Read::Missing;
	};
	if ![x, y, z].into_iter().all(f32::is_finite) {
		return Read::Missing;
	}
	if Fine::locate(x, z).is_none() {
		return Read::Outside;
	}
	Read::Placed(System {
		address,
		x,
		y,
		z,
		day,
		flags,
	})
}

/// Reads `start..end`, or a shorter prefix of it: a range that hits the
/// statement timeout, for example on a busy disk, is halved down to one block
/// before ordinary retries. Returns the rows and the end actually read, or `None` if the
/// read was given up because the build stops.
pub(super) async fn read_range(
	db: &mut Connection,
	start: u64,
	mut end: u64,
	codec: Format,
	options: &BuildOptions,
	stop: &AtomicBool,
) -> Result<Option<(Vec<ScannedSystem>, u64)>> {
	let mut retries = 0;
	loop {
		let read = stored::scan(
			db,
			start..end,
			codec.unscanned_check(),
			options.statement_timeout_seconds,
		)
		.await;
		let cause = read.as_ref().err().and_then(Cause::of);
		let is_stopped = stop.load(Ordering::Relaxed);
		match read {
			Err(_) if is_stopped && matches!(cause, Some(Cause::Canceled | Cause::Contended)) => {
				return Ok(None);
			}
			Err(_) if end - start > 1 && cause == Some(Cause::Canceled) => {
				end = start + (end - start) / 2;
				eprintln!(
					"Map tiles: reading the systems took too long; reading the smaller block range {start}..{end} instead"
				);
			}
			Err(error)
				if retries < MAX_RETRIES
					&& matches!(cause, Some(Cause::Canceled | Cause::Contended)) =>
			{
				retries += 1;
				eprintln!(
					"warning: map tiles: the block range {start}..{end} could not be read; trying again, {retries} of {MAX_RETRIES}: {error:#}"
				);
				tokio::time::sleep(Duration::from_millis(250 << retries)).await;
			}
			result => return result.map(|rows| Some((rows, end))),
		}
	}
}

impl Builder<'_> {
	/// Appends buffered records and checkpoints the cursor.
	fn checkpoint(&self, state: &mut State, buffers: &mut [Vec<u8>]) -> Result<()> {
		let pending = buffers.iter().map(|b| b.len() as u64).sum();
		check_space(&self.scratch, self.reserve.saturating_add(pending))?;
		for (partition, buffer) in (0u16..).zip(buffers.iter_mut()) {
			if buffer.is_empty() {
				continue;
			}
			let mut file = OpenOptions::new()
				.create(true)
				.append(true)
				.open(partition_file(&self.scratch, "raw", partition))?;
			file.write_all(buffer)?;
			*state.raw.entry(partition).or_default() += buffer.len() as u64;
			buffer.clear();
		}
		self.save(state)
	}
	/// Truncates raw files to the checkpoint so a partial append is discarded.
	fn rewind_scan(&self, state: &State) -> Result<()> {
		let raw = self.scratch.join("raw");
		fs::create_dir_all(&raw)?;
		for entry in fs::read_dir(&raw)? {
			let path = entry?.path();
			let known = path
				.file_stem()
				.and_then(|stem| stem.to_str())
				.and_then(|stem| stem.parse::<u16>().ok())
				.filter(|_| path.extension().is_some_and(|ext| ext == "bin"))
				.and_then(|partition| state.raw.get(&partition));
			match known {
				Some(&length_saved) => {
					let file = OpenOptions::new().write(true).open(&path)?;
					let length = file.metadata()?.len();
					ensure!(
						length >= length_saved,
						Stop::unusable(format!(
							"{} is shorter than its checkpoint",
							path.display()
						))
					);
					file.set_len(length_saved)?;
					file.sync_all()?;
				}
				None => fs::remove_file(&path)?,
			}
		}
		for (&partition, &length) in &state.raw {
			ensure!(
				length == 0 || partition_file(&self.scratch, "raw", partition).try_exists()?,
				Stop::unusable(format!(
					"scratch partition {partition} is missing; pass --restart"
				))
			);
		}
		Ok(())
	}
	pub(super) async fn scan(&mut self, state: &mut State) -> Result<()> {
		self.rewind_scan(state)?;
		check_space(&self.scratch, self.reserve)?;
		let mut buffers = vec![Vec::new(); 256];
		let mut buffered = 0usize;
		let mut last_checkpoint = Instant::now();
		let limit = self.options.limit_ranges.unwrap_or(u64::MAX);
		let resumed_at = state.next_block;
		let started = Instant::now();
		let base_seconds = state.scan_seconds;
		let timeout = Duration::from_secs(self.options.statement_timeout_seconds);
		let mut ranges = Ranges::new(self.options.blocks(), state.range_blocks);
		while state.next_block < state.end_block && !self.stopped() && self.ranges < limit {
			let start = state.next_block;
			let asked = (start + ranges.blocks()).min(state.end_block);
			let read = Instant::now();
			let Some((rows, end)) = read_range(
				&mut self.db,
				start,
				asked,
				state.codec,
				self.options,
				self.stop,
			)
			.await?
			else {
				break;
			};
			let read = read.elapsed();
			ranges.note(asked - start, end - start, read, timeout);
			state.range_blocks = ranges.reduced();
			for row in &rows {
				state.rows += 1;
				match classify(row)? {
					Read::Placed(system) => {
						buffers[usize::from(scratch::bucket(system.address))]
							.extend_from_slice(&system.to_bytes());
						buffered += LEAF_RECORD_BYTES;
					}
					Read::Outside => state.outside += 1,
					Read::Missing => state.without_coordinates += 1,
					Read::InvalidKey => state.invalid_keys += 1,
				}
			}
			state.next_block = end;
			self.ranges += 1;
			state.scan_seconds = base_seconds + started.elapsed().as_secs_f64();
			if buffered >= FLUSH_BYTES || last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
				self.checkpoint(state, &mut buffers)?;
				buffered = 0;
				last_checkpoint = Instant::now();
			}
			if self.progress.due() {
				let blocks = state.next_block - resumed_at;
				let seconds = started.elapsed().as_secs_f64();
				#[expect(clippy::cast_precision_loss, reason = "approximate telemetry")]
				let (rate, eta) = {
					let rate = blocks as f64 * state.block_size as f64 / seconds;
					let left =
						(state.end_block - state.next_block) as f64 * state.block_size as f64;
					(rate, (rate > 0.).then(|| left / rate))
				};
				eprintln!(
					"{}",
					json!({"event": "explorer_scan_progress", "generation": state.generation.to_string(),
						"next_block": state.next_block, "end_block": state.end_block, "rows": state.rows,
						"read_bytes_per_second": rate, "eta_seconds": eta})
				);
			}
			if state.next_block < state.end_block {
				self.rest_after(read).await;
			}
		}
		self.checkpoint(state, &mut buffers)?;
		if state.next_block >= state.end_block {
			state.phase = Phase::Dedupe;
			self.save(state)?;
		}
		Ok(())
	}
}
