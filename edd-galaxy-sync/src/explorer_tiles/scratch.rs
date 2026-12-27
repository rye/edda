//! Deduplicate by address before choosing spatial partitions. An update during
//! a block walk can move the same address across a level-6 boundary.
use super::{
	format::Cells,
	nodes::NodeCounts,
	state::{Phase, State, save_state},
	stop::Stop,
};
use anyhow::{Context, Result, ensure};
use edd_galaxy::{
	explorer::{Encoded, LEAF_RECORD_BYTES, PARTITION_LEVEL, PARTITIONS, Pyramid, System, TileId},
	storage_limit::check_space,
};
use sha2::{Digest, Sha256};
use std::{
	collections::BTreeMap,
	fs::{self, OpenOptions},
	io::Write,
	path::{Path, PathBuf},
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};

/// Fibonacci hashing, using the high byte to spread nearby addresses.
pub(super) fn bucket(address: u64) -> u16 {
	u16::from(address.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_be_bytes()[0])
}

pub(super) fn redistribute(
	scratch: &Path,
	state: &mut State,
	reserve: u64,
	stop: &AtomicBool,
) -> Result<()> {
	let sorted = scratch.join("sorted");
	fs::create_dir_all(&sorted)?;
	// Replay only the last uncommitted bucket after an interrupted append.
	for partition in 0..u16::try_from(PARTITIONS)? {
		let path = partition_file(scratch, "sorted", partition);
		let saved = state.partitions.get(&partition).map_or(0, |p| p.raw_bytes);
		if saved != 0 || path.try_exists()? {
			let file = OpenOptions::new().write(true).open(path)?;
			ensure!(
				file.metadata()?.len() >= saved,
				Stop::unusable(format!("lost spatial partition {partition}"))
			);
			file.set_len(saved)?;
		}
	}
	for (&index, &length) in state.raw.range(state.next_bucket..) {
		if stop.load(Ordering::Relaxed) {
			return Ok(());
		}
		check_space(scratch, reserve.saturating_add(length))?;
		ensure!(
			length.is_multiple_of(LEAF_RECORD_BYTES as u64),
			Stop::unusable("torn address bucket")
		);
		let mut rows = read_records(
			&partition_file(scratch, "raw", index),
			length / LEAF_RECORD_BYTES as u64,
		)?;
		state.duplicates += dedupe(&mut rows) as u64;
		let mut buffers = BTreeMap::<u16, Vec<u8>>::new();
		for row in rows {
			ensure!(bucket(row.address) == index, "wrong scratch address bucket");
			let partition = row
				.fine()
				.context("invalid scratch coordinate")?
				.partition();
			buffers.entry(partition).or_default().extend(row.to_bytes());
		}
		for (partition, bytes) in buffers {
			OpenOptions::new()
				.create(true)
				.append(true)
				.open(partition_file(scratch, "sorted", partition))?
				.write_all(&bytes)?;
			state.partitions.entry(partition).or_default().raw_bytes += bytes.len() as u64;
		}
		state.next_bucket = index + 1;
		save_state(scratch, state)?;
	}
	state.phase = Phase::Summarize;
	save_state(scratch, state)
}

pub(super) fn summarize(
	scratch: &Path,
	state: &mut State,
	pyramid: &Pyramid,
	reserve: u64,
	stop: &AtomicBool,
) -> Result<()> {
	let raw = scratch.join("raw");
	if raw.try_exists()? {
		fs::remove_dir_all(raw)?;
	}
	fs::create_dir_all(scratch.join("summary"))?;
	let pending: Vec<u16> = state
		.partitions
		.iter()
		.filter(|(_, p)| p.systems.is_none())
		.map(|(&key, _)| key)
		.collect();
	let mut last_save = Instant::now();
	for partition in pending {
		if stop.load(Ordering::Relaxed) {
			return save_state(scratch, state);
		}
		let p = state.partitions.get_mut(&partition).expect("pending");
		let path = partition_file(scratch, "sorted", partition);
		check_space(scratch, reserve.saturating_add(p.raw_bytes))?;
		let mut systems = read_records(&path, p.raw_bytes / LEAF_RECORD_BYTES as u64)?;
		systems.sort_unstable_by_key(|s| s.address);
		replace_scratch(
			&path,
			&systems
				.iter()
				.flat_map(System::to_bytes)
				.collect::<Vec<_>>(),
		)?;
		let mut summary = state.codec.header(partition);
		state
			.codec
			.summarize(pyramid, &systems, PARTITION_LEVEL - 1)?
			.append(&mut summary);
		check_space(scratch, reserve.saturating_add(summary.len() as u64))?;
		replace_scratch(&partition_file(scratch, "summary", partition), &summary)?;
		p.summary_digest = Sha256::digest(&summary).into();
		p.summary_bytes = summary.len() as u64;
		p.systems = Some(systems.len() as u64);
		p.populated = systems.iter().filter(|s| s.populated()).count() as u64;
		p.population_unknown = systems.iter().filter(|s| !s.population_known()).count() as u64;
		p.unscanned = systems.iter().filter(|s| s.unscanned()).count() as u64;
		p.min_y = systems.iter().map(|s| s.y).reduce(f32::min);
		p.max_y = systems.iter().map(|s| s.y).reduce(f32::max);
		if last_save.elapsed() >= Duration::from_secs(2) {
			save_state(scratch, state)?;
			last_save = Instant::now();
		}
	}
	state.phase = Phase::Partitions;
	save_state(scratch, state)
}

/// Build levels 0–5 and return cells at the parent's resolution.
pub(super) fn top_node(
	scratch: &Path,
	id: TileId,
	state: &State,
	counts: &NodeCounts,
	pyramid: &Pyramid,
	out: &mut Vec<Encoded>,
) -> Result<Cells> {
	let count = counts.get(id);
	let codec = state.codec;
	if count == 0 {
		return Ok(codec.empty());
	}
	if let Some(partition) = id.partition() {
		return read_summary(scratch, state, partition);
	}
	if count <= pyramid.leaf_cap as u64 {
		let shift = PARTITION_LEVEL - id.level;
		let mut systems = Vec::new();
		for pz in id.z << shift..(id.z + 1) << shift {
			for px in id.x << shift..(id.x + 1) << shift {
				let tile = TileId {
					level: PARTITION_LEVEL,
					x: px,
					z: pz,
				};
				let partition = tile.partition().expect("level 6");
				let count = counts.get(tile);
				if count != 0 {
					systems.extend(read_records(
						&partition_file(scratch, "sorted", partition),
						count,
					)?);
				}
			}
		}
		systems.sort_unstable_by_key(|system| system.address);
		out.push(codec.leaf(pyramid, id, &systems)?);
		return codec.summarize(pyramid, &systems, id.level.saturating_sub(1));
	}
	let mut cells = codec.empty();
	let mut mask = 0;
	for i in 0..4 {
		let child = id.child(i);
		if counts.get(child) != 0 {
			mask |= 1 << i;
			cells.merge(top_node(scratch, child, state, counts, pyramid, out)?)?;
		}
	}
	cells.aggregate(pyramid, id, mask, out)
}

/// Sorts records by address and keeps the last read of each one, which is the
/// newest version of its row. Returns the number removed.
pub(super) fn dedupe(systems: &mut Vec<System>) -> usize {
	let read = systems.len();
	// The stable sort keeps the last read of an address first.
	systems.reverse();
	systems.sort_by_key(|system| system.address);
	systems.dedup_by_key(|system| system.address);
	read - systems.len()
}

pub(super) fn partition_file(scratch: &Path, dir: &str, partition: u16) -> PathBuf {
	scratch.join(dir).join(format!("{partition:04}.bin"))
}

/// Scratch data files are not synced one by one: the checkpoint records
/// their lengths and is synced, and every read checks the length. A file lost
/// to a system crash stops the build and asks for a restart.
fn read_scratch(path: &Path, expected: u64) -> Result<Vec<u8>> {
	ensure!(
		fs::metadata(path)?.len() == expected,
		Stop::unusable("unexpected scratch length, pass --restart")
	);
	let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
	ensure!(
		bytes.len() as u64 == expected,
		Stop::unusable(format!(
			"{} has {} bytes, not the {expected} its checkpoint records; scratch data was lost, pass --restart",
			path.display(),
			bytes.len()
		))
	);
	Ok(bytes)
}

/// Replaces a scratch file by rename, so a reader never sees a partial file.
fn replace_scratch(path: &Path, bytes: &[u8]) -> Result<()> {
	let tmp = path.with_extension("tmp");
	fs::write(&tmp, bytes)?;
	fs::rename(tmp, path)?;
	Ok(())
}

pub(super) fn read_records(path: &Path, systems: u64) -> Result<Vec<System>> {
	let bytes = read_scratch(path, systems * LEAF_RECORD_BYTES as u64)?;
	Ok(bytes
		.as_chunks::<LEAF_RECORD_BYTES>()
		.0
		.iter()
		.map(|record| System::from_bytes(record))
		.collect())
}

pub(super) fn read_summary(scratch: &Path, state: &State, partition: u16) -> Result<Cells> {
	let p = &state.partitions[&partition];
	let bytes = read_scratch(
		&partition_file(scratch, "summary", partition),
		p.summary_bytes,
	)?;
	ensure!(
		<[u8; 32]>::from(Sha256::digest(&bytes)) == p.summary_digest,
		Stop::unusable("scratch summary changed")
	);
	state.codec.restore(partition, &bytes)
}
