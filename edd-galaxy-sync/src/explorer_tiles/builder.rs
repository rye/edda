//! One build invocation: start or resume a generation and run its phases.
use super::{
	format::Format,
	options::BuildOptions,
	pacing,
	progress::Progress,
	scratch::{self, read_summary},
	state::{
		PartitionState, Phase, STATE, STATE_VERSION, State, current_state, save_state, stored_state,
	},
	stop::Stop,
};
use crate::{
	database::{self, Connection, tiles as stored},
	explorer_coverage,
};
use anyhow::{Context, Result, bail, ensure};
use edd_eddn::storage::{contended, lock};
use edd_galaxy::explorer::{
	self, AgeEdges, CellSum, FORMAT, Pyramid, Summary, TileCounts, v3::UnscannedCheck,
};
use serde_json::{Value, json};
use std::{
	collections::BTreeMap,
	fs,
	path::{Path, PathBuf},
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};

/// One build invocation.
pub(super) struct Builder<'a> {
	pub(super) db: Connection,
	pub(super) options: &'a BuildOptions,
	/// Spool root whose Spansh coverage goes in the coverage snapshot.
	root: &'a Path,
	pub(super) scratch: PathBuf,
	pub(super) volume: Option<&'a Path>,
	pub(super) reserve: u64,
	pub(super) stop: &'a AtomicBool,
	pub(super) batches: u64,
	pub(super) ranges: u64,
	pub(super) progress: Progress,
}

/// Outcome of one invocation: whether every phase finished.
pub(crate) struct Outcome {
	pub(crate) complete: bool,
	pub(crate) report: Value,
}

impl Builder<'_> {
	pub(super) fn codec(&self) -> Result<Format> {
		Format::new(self.options.format, self.options.unscanned_check)
	}
	pub(super) fn stopped(&self) -> bool {
		self.stop.load(Ordering::Relaxed)
	}
	pub(super) fn save(&self, state: &State) -> Result<()> {
		save_state(&self.scratch, state)
	}
	pub(super) async fn delay(&self) {
		if self.options.delay_ms != 0 && !self.stopped() {
			tokio::time::sleep(Duration::from_millis(self.options.delay_ms)).await;
		}
	}
	/// Rests after a range read of that length. Returns how long.
	pub(super) async fn rest_after(&self, read: Duration) -> Duration {
		let least = Duration::from_millis(self.options.delay_ms);
		let rest = pacing::rest(least, self.options.rest_percent, read);
		let started = Instant::now();
		// In steps, so that a signal does not wait for a long rest.
		while let Some(left) = rest.checked_sub(started.elapsed())
			&& !left.is_zero()
			&& !self.stopped()
		{
			tokio::time::sleep(left.min(Duration::from_millis(250))).await;
		}
		started.elapsed()
	}
	/// Deletes a generation. Returns false if stopped.
	pub(super) async fn delete_generation(&mut self, generation: i64) -> Result<bool> {
		let delay = Duration::from_millis(self.options.delay_ms);
		delete_generation(&mut self.db, generation, delay, self.stop).await
	}
	pub(super) fn clear_scratch(&self) -> Result<()> {
		for dir in ["raw", "sorted", "summary"] {
			let dir = self.scratch.join(dir);
			if dir.try_exists()? {
				fs::remove_dir_all(dir)?;
			}
		}
		Ok(())
	}
	/// Deletes every unfinished generation and what the scratch directory has. Returns false
	/// if stopped, and the next call goes on. The checkpoint goes last, so that until then
	/// there is something that says so.
	pub(super) async fn discard(&mut self) -> Result<bool> {
		for generation in stored::unfinished(&mut self.db).await? {
			if !self.delete_generation(generation).await? {
				return Ok(false);
			}
		}
		self.clear_scratch()?;
		let path = self.scratch.join(STATE);
		if path.try_exists()? {
			fs::remove_file(&path)?;
		}
		Ok(true)
	}
	/// A checkpoint resumes only its own generation, in the status its phase implies.
	async fn verify_resume(&mut self, state: &mut State) -> Result<()> {
		let mut mismatch = state.codec.mismatch(self.codec()?);
		if mismatch.is_none() && state.leaf_cap != self.options.leaf_cap {
			mismatch = Some(format!(
				"it has --leaf-cap {}, and this command --leaf-cap {}",
				state.leaf_cap, self.options.leaf_cap
			));
		}
		if let Some(setting) = mismatch {
			bail!(Stop::unusable(format!(
				"build {} in this scratch directory cannot go on: {setting}. Rerun with its settings, or pass --restart to discard it",
				state.generation
			)));
		}
		let found = stored::newest(&mut self.db, &state.stored())
			.await?
			.context(Stop::unusable("generation does not match checkpoint"))?;
		if found.status == stored::Status::Ready {
			// COMMIT can succeed just before the process loses its scratch checkpoint.
			ensure!(
				matches!(state.phase, Phase::Publish | Phase::Prune)
					&& found.manifest == state.stored_manifest()?,
				Stop::unusable("ready manifest does not match checkpoint")
			);
			state.completed_at = found.completed_at;
			state.phase = Phase::Prune;
		} else {
			ensure!(
				state.phase < Phase::Prune && found.manifest == state.codec.binding(state.leaf_cap),
				Stop::unusable("generation format or edges changed")
			);
		}
		Ok(())
	}
	/// A lower format than the active one takes something from the map, such as the systems
	/// without a scan. That must not happen because somebody left out `--format`.
	async fn verify_format(&mut self) -> Result<()> {
		let asked = self.options.format;
		if let Some(active) = stored::active_format(&mut self.db).await?
			&& asked < active
			&& !self.options.allow_lower_format
		{
			bail!(
				"the active generation has format {active}, and this build would replace it with format {asked}. \
				Add --format {active} to keep what the map shows, or --allow-lower-format to go back"
			);
		}
		Ok(())
	}
	/// Loads the checkpoint, or starts a generation. `None` if stopped while discarding.
	async fn start(&mut self) -> Result<Option<State>> {
		let path = self.scratch.join(STATE);
		let active = if self.options.restart {
			None
		} else {
			stored_state(&path)?
				.filter(|stored| stored["phase"] != json!(Phase::Done))
				.map(current_state)
				.transpose()?
		};
		if let Some(generation) = self.options.publish_generation {
			ensure!(
				self.options.confirm_compatible_reader,
				"publishing a staged generation needs --confirm-compatible-reader"
			);
			let Some(state) = &active else {
				bail!(
					"no unfinished build in {}; name the --scratch directory of generation {generation}",
					self.scratch.display()
				);
			};
			ensure!(
				state.generation == generation,
				"{} holds generation {}, not {generation}",
				self.scratch.display(),
				state.generation
			);
			ensure!(
				matches!(state.phase, Phase::Publish | Phase::Prune),
				"generation {generation} is not complete yet; rerun without --publish-generation"
			);
		}
		// The builder's lock keeps the active generation as it is until this ends.
		self.verify_format().await?;
		if self.options.restart {
			if !self.discard().await? {
				return Ok(None);
			}
		} else if let Some(mut state) = active {
			self.verify_resume(&mut state).await?;
			return Ok(Some(state));
		} else {
			let unfinished = stored::unfinished(&mut self.db).await?;
			ensure!(
				unfinished.is_empty(),
				"unfinished explorer generation(s) {unfinished:?} exist; resume with their scratch directory or pass --restart to discard them"
			);
		}
		self.clear_scratch()?;
		fs::create_dir_all(self.scratch.join("raw"))?;
		let (blocks, block_size) = stored::heap_blocks(&mut self.db).await?;
		let codec = self.codec()?;
		let binding = codec.binding(self.options.leaf_cap);
		let stored::Generation {
			number: generation,
			started_at,
			midnight,
			..
		} = stored::create(&mut self.db, codec.number, &binding).await?;
		AgeEdges::new(midnight)?;
		let state = State {
			codec,
			raw: BTreeMap::new(),
			next_bucket: 0,
			duplicates: 0,
			without_coordinates: 0,
			version: STATE_VERSION,
			generation,
			started_at,
			midnight,
			leaf_cap: self.options.leaf_cap,
			block_size,
			end_block: blocks,
			next_block: 0,
			phase: Phase::Scan,
			rows: 0,
			outside: 0,
			invalid_keys: 0,
			scan_seconds: 0.,
			range_blocks: None,
			partitions: BTreeMap::new(),
			top_tiles: TileCounts::default(),
			top_digest: [0; 32],
			top_payload_bytes: 0,
			completed_at: None,
		};
		self.save(&state)?;
		eprintln!(
			"{}",
			json!({"event": "explorer_generation_started", "generation": generation.to_string(),
				"end_block": state.end_block, "heap_bytes": state.end_block * block_size})
		);
		Ok(Some(state))
	}
	/// The coverage snapshot of the systems in this build.
	pub(super) async fn coverage(&mut self, state: &State) -> Result<Value> {
		let mut cells = Summary::new();
		for &partition in state.partitions.keys() {
			explorer_coverage::add(
				&mut cells,
				&read_summary(&self.scratch, state, partition)?.into_base(),
			);
		}
		let count = |f: fn(&PartitionState) -> u64| state.partitions.values().map(f).sum::<u64>();
		ensure!(
			cells.values().map(CellSum::systems).sum::<u64>() == state.systems()
				&& cells.values().map(CellSum::populated).sum::<u64>() == count(|p| p.populated),
			"coverage totals mismatch"
		);
		explorer_coverage::snapshot(
			&mut self.db,
			self.root,
			&AgeEdges::new(state.midnight)?,
			&cells,
			explorer_coverage::Counts {
				systems: state.systems(),
				populated: count(|p| p.populated),
				population_unknown: count(|p| p.population_unknown),
			},
		)
		.await
	}
	async fn run(&mut self) -> Result<Outcome> {
		let Some(mut state) = self.start().await? else {
			return Ok(Outcome {
				complete: false,
				report: json!({"phase": "restart", "interrupted": true}),
			});
		};
		let mut pyramid = Pyramid::new(AgeEdges::new(state.midnight)?);
		pyramid.leaf_cap = state.leaf_cap;
		while !self.stopped() {
			let before = state.phase;
			#[cfg(test)]
			if self.options.stop_before == Some(before) {
				break;
			}
			if before == Phase::Publish
				&& state.codec.number != FORMAT
				&& !self.options.confirm_compatible_reader
			{
				break;
			}
			match state.phase {
				Phase::Scan => self.scan(&mut state).await?,
				Phase::Dedupe => {
					scratch::redistribute(&self.scratch, &mut state, self.reserve, self.stop)?;
				}
				Phase::Summarize => scratch::summarize(
					&self.scratch,
					&mut state,
					&pyramid,
					self.reserve,
					self.stop,
				)?,
				Phase::Partitions => self.partitions(&mut state, &pyramid).await?,
				Phase::Top => self.top(&mut state, &pyramid).await?,
				Phase::Publish => self.publish(&mut state).await?,
				Phase::Prune => self.prune(&mut state).await?,
				Phase::Done => break,
			}
			if state.phase == before {
				// Bounded by --limit-ranges or stopped.
				break;
			}
		}
		let mut report = state.report();
		report["ranges_this_run"] = json!(self.ranges);
		report["elapsed_seconds"] = json!(self.progress.started.elapsed().as_secs_f64());
		report["interrupted"] = json!(self.stopped());
		Ok(Outcome {
			complete: state.phase == Phase::Done,
			report,
		})
	}
}

/// Deletes a generation's tiles in batches, then its row. Returns false if stopped.
pub(super) async fn delete_generation(
	db: &mut Connection,
	generation: i64,
	delay: Duration,
	stop: &AtomicBool,
) -> Result<bool> {
	loop {
		if stop.load(Ordering::Relaxed) {
			return Ok(false);
		}
		if stored::delete_some(db, generation).await? == 0 {
			break;
		}
		tokio::time::sleep(delay).await;
	}
	stored::delete_generation(db, generation).await?;
	eprintln!("Deleted generation {generation} of the map tiles");
	Ok(true)
}

pub(super) async fn preflight(db: &mut Connection) -> Result<()> {
	ensure!(
		edd_galaxy_store::is_ready(db).await?,
		"the map tiles are built from the galaxy tables, which are missing or out of date; run `eddington galaxy migrate`"
	);
	ensure!(
		stored::exists(db).await?,
		"explorer tile tables are missing; run eddington galaxy migrate"
	);
	Ok(())
}

/// Deletes the unfinished build that belongs to `scratch`, and any other in the database.
/// Returns false if stopped before that was done.
pub(crate) async fn discard(
	url: Option<&str>,
	root: &Path,
	scratch: &Path,
	stop: &AtomicBool,
) -> Result<bool> {
	let options = BuildOptions::service(UnscannedCheck::Bodies);
	let mut db = database::connect(url).await?;
	preflight(&mut db).await?;
	lock_database(&mut db).await?;
	let mut builder = Builder {
		db,
		options: &options,
		root,
		scratch: scratch.to_path_buf(),
		volume: None,
		reserve: 0,
		stop,
		batches: 0,
		ranges: 0,
		progress: Progress::new(),
	};
	fs::create_dir_all(scratch)?;
	let _lock = lock_scratch(scratch)?;
	let discarded = builder.discard().await;
	let _ = stored::unlock(&mut builder.db).await;
	discarded
}

async fn lock_database(db: &mut Connection) -> Result<()> {
	ensure!(
		stored::lock(db).await?,
		Stop::OtherBuild("another explorer tile build holds the database lock")
	);
	Ok(())
}

fn lock_scratch(scratch: &Path) -> Result<fs::File> {
	const TEXT: &str = "another build uses this scratch directory";
	lock(scratch, "build.lock").map_err(|error| {
		if contended(&error) {
			error.context(Stop::OtherBuild(TEXT))
		} else {
			error.context(TEXT)
		}
	})
}

/// Runs one `build` invocation against `url`.
pub(crate) async fn build(
	url: Option<&str>,
	options: &BuildOptions,
	root: &Path,
	scratch: &Path,
	volume: Option<&Path>,
	reserve: u64,
	stop: &AtomicBool,
) -> Result<Outcome> {
	ensure!(
		(1..=explorer::MAX_LEAF_RECORDS).contains(&options.leaf_cap),
		"leaf cap must be 1..{}",
		explorer::MAX_LEAF_RECORDS
	);
	let mut db = database::connect(url).await?;
	preflight(&mut db).await?;
	if !options.dry_run {
		lock_database(&mut db).await?;
	}
	let mut builder = Builder {
		db,
		options,
		root,
		scratch: scratch.to_path_buf(),
		volume,
		reserve,
		stop,
		batches: 0,
		ranges: 0,
		progress: Progress::new(),
	};
	if options.dry_run {
		return builder.sample().await;
	}
	fs::create_dir_all(scratch)?;
	let _lock = lock_scratch(scratch)?;
	let outcome = builder.run().await;
	// If that fails, the connection is gone, and the lock with it.
	let _ = stored::unlock(&mut builder.db).await;
	outcome
}
