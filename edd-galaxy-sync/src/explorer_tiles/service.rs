//! What the maintenance service needs of the builder. It has the same scratch directory as
//! the command line, so each can go on with a build of the other.
use super::{
	builder::{self, build},
	options::BuildOptions,
	removal,
	state::{Phase, STATE, State, current_state, stored_state},
	stop::Stop,
};
use crate::database::{self, Connection, tiles as stored};
use anyhow::Result;
use edd_galaxy::explorer::v3::UnscannedCheck;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	path::{Path, PathBuf},
	sync::atomic::AtomicBool,
	time::{Duration, SystemTime},
};

/// What two generations are compared by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Numbers {
	pub(crate) systems: u64,
	pub(crate) tiles: u64,
	pub(crate) payload_bytes: u64,
	/// Rows that are not on the map: without a usable position or address.
	pub(crate) left_out: u64,
	pub(crate) unscanned: Option<u64>,
}

impl Numbers {
	/// Of a published generation. Large numbers are decimal text there.
	pub(crate) fn of_manifest(manifest: &Value) -> Self {
		let number = |value: &Value| {
			value
				.as_u64()
				.or_else(|| value.as_str().and_then(|text| text.parse().ok()))
		};
		let or_zero = |value: &Value| number(value).unwrap_or(0);
		Self {
			systems: or_zero(&manifest["systems"]),
			tiles: or_zero(&manifest["tiles"]["aggregate"]) + or_zero(&manifest["tiles"]["leaf"]),
			payload_bytes: or_zero(&manifest["payload_bytes"]),
			left_out: or_zero(&manifest["without_coordinates"])
				+ or_zero(&manifest["outside"])
				+ or_zero(&manifest["scan"]["invalid_keys"]),
			unscanned: number(&manifest["unscanned"]),
		}
	}

	fn of_state(state: &State) -> Self {
		let tiles = state.tiles();
		Self {
			systems: state.systems(),
			tiles: tiles.aggregate + tiles.leaf,
			payload_bytes: state.payload_bytes(),
			left_out: state.without_coordinates + state.outside + state.invalid_keys,
			unscanned: state.codec.unscanned_check().map(|_| state.unscanned()),
		}
	}
}

/// The unfinished build of a scratch directory.
#[derive(Clone, Debug)]
pub(crate) struct Checkpoint {
	pub(crate) generation: i64,
	/// None if an earlier version wrote it, or it can't be read. It can only be discarded.
	pub(crate) build: Option<Unfinished>,
}

#[derive(Clone, Debug)]
pub(crate) struct Unfinished {
	pub(crate) format: i16,
	/// Only format 3 has one.
	pub(crate) check: Option<UnscannedCheck>,
	pub(crate) phase: Phase,
	pub(crate) part: Option<f64>,
	/// Rows read so far.
	pub(crate) rows: u64,
	pub(crate) numbers: Numbers,
}

impl Unfinished {
	/// Everything is built, and only the publication is left, or was interrupted.
	pub(crate) fn is_staged(&self) -> bool {
		matches!(self.phase, Phase::Publish | Phase::Prune)
	}
}

/// What `scratch` has of a build that has not ended. The builder replaces the file as a
/// whole, so this can be asked while it runs.
pub(crate) fn checkpoint(scratch: &Path) -> Option<Checkpoint> {
	let stored = match stored_state(&scratch.join(STATE)) {
		Ok(stored) => stored?,
		Err(_) => {
			return Some(Checkpoint {
				generation: 0,
				build: None,
			});
		}
	};
	if stored["phase"] == json!(Phase::Done) {
		return None;
	}
	let generation = stored["generation"].as_i64().unwrap_or(0);
	let build = current_state(stored).ok().map(|state| Unfinished {
		format: state.codec.number,
		check: state.codec.unscanned_check(),
		phase: state.phase,
		part: state.part(),
		rows: state.rows,
		numbers: Numbers::of_state(&state),
	});
	Some(Checkpoint { generation, build })
}

/// Reads the checkpoint only if it has changed, since that of a big build is a big file.
#[derive(Default)]
pub(crate) struct Checkpoints {
	of: Option<(SystemTime, u64)>,
	found: Option<Checkpoint>,
}

impl Checkpoints {
	pub(crate) fn read(&mut self, scratch: &Path) -> Option<Checkpoint> {
		let of = std::fs::metadata(scratch.join(STATE))
			.and_then(|file| Ok((file.modified()?, file.len())))
			.ok();
		if of.is_none() || of != self.of {
			self.found = checkpoint(scratch);
			self.of = of;
		}
		self.found.clone()
	}
}

/// What a build is expected to take, from a sample of the stored systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Estimate {
	pub(crate) systems: u64,
	/// To read the systems, with the rests between the reads. The other steps take much less.
	pub(crate) read_seconds: u64,
	pub(crate) scratch_bytes: u64,
	/// The tiles and the log of their changes.
	pub(crate) database_bytes: u64,
	pub(crate) memory_bytes: u64,
}

/// Free space that a build may use, and what it needs at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Room {
	pub(crate) needed_bytes: u64,
	pub(crate) free_bytes: u64,
}

impl Room {
	pub(crate) fn is_enough(self) -> bool {
		self.needed_bytes <= self.free_bytes
	}
}

/// The scratch directory, which is also the default of the command line.
pub(crate) fn scratch(root: &Path) -> PathBuf {
	root.join("explorer-tiles")
}

/// Reads samples from the whole table and writes nothing. `None` if it was stopped.
pub(crate) async fn estimate(
	url: Option<&str>,
	root: &Path,
	check: UnscannedCheck,
	stop: &AtomicBool,
) -> Result<Option<Estimate>> {
	let mut options = BuildOptions::service(check);
	options.dry_run = true;
	let outcome = build(url, &options, root, &scratch(root), None, 0, stop).await?;
	if !outcome.complete {
		return Ok(None);
	}
	let report = &outcome.report;
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "rough, positive and far below the limit"
	)]
	let number = |name: &str| report[name].as_f64().unwrap_or(0.) as u64;
	Ok(Some(Estimate {
		systems: number("projected_systems"),
		read_seconds: number("projected_scan_seconds"),
		scratch_bytes: number("projected_scratch_bytes"),
		database_bytes: number("projected_database_growth_bytes") + number("projected_wal_bytes"),
		memory_bytes: number("projected_peak_memory_bytes"),
	}))
}

/// How a generation in the database stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
	pub(crate) generation: i64,
	/// By a rollback.
	pub(crate) is_withdrawn: bool,
	/// Neither readers nor a rollback need it.
	pub(crate) can_go: bool,
	/// A page from before the newer formats may still ask for it.
	pub(crate) last_of_format: bool,
}

pub(crate) async fn standings(db: &mut Connection) -> Result<Vec<Standing>> {
	Ok(removal::standings(&stored::brief(db).await?))
}

/// Deletes one generation that can go. Returns false if it was stopped.
pub(crate) async fn remove(url: Option<&str>, generation: i64, stop: &AtomicBool) -> Result<bool> {
	let mut db = database::connect(url).await?;
	builder::preflight(&mut db).await?;
	let delay = Duration::from_millis(BuildOptions::service(UnscannedCheck::Bodies).delay_ms);
	let removed = removal::remove(&mut db, &[generation].into(), delay, stop).await?;
	Ok(!removed.is_empty())
}

/// Returns false if it was stopped.
pub(crate) async fn discard(url: Option<&str>, root: &Path, stop: &AtomicBool) -> Result<bool> {
	builder::discard(url, root, &scratch(root), stop).await
}

/// Where the service builds, and what it has to leave free.
#[derive(Clone)]
pub(crate) struct Place {
	pub(crate) url: Option<String>,
	pub(crate) root: PathBuf,
	/// Of the database.
	pub(crate) volume: PathBuf,
	pub(crate) reserve: u64,
}

impl Place {
	/// Whether an estimate fits. If the scratch files and the database are on different
	/// disks, this is about the one that is shorter of space.
	pub(crate) fn room(&self, estimate: &Estimate) -> Result<Room> {
		let free = |path: &Path| -> Result<u64> {
			Ok(fs2::available_space(path)?.saturating_sub(self.reserve))
		};
		let scratch = Room {
			needed_bytes: estimate.scratch_bytes,
			free_bytes: free(&self.root)?,
		};
		let database = Room {
			needed_bytes: estimate.database_bytes,
			free_bytes: free(&self.volume)?,
		};
		if share_a_disk(&self.root, &self.volume)? {
			return Ok(Room {
				needed_bytes: scratch.needed_bytes + database.needed_bytes,
				..database
			});
		}
		let spare = |room: &Room| i128::from(room.free_bytes) - i128::from(room.needed_bytes);
		Ok(if spare(&scratch) < spare(&database) {
			scratch
		} else {
			database
		})
	}

	/// Starts a build, or goes on with the one in the scratch directory, until it is ready to
	/// be published or stopped.
	pub(crate) async fn build(&self, check: UnscannedCheck, stop: &AtomicBool) -> Result<()> {
		let mut options = BuildOptions::service(check);
		// The command line may have begun one in format 2.
		if let Some(unfinished) = checkpoint(&scratch(&self.root)).and_then(|found| found.build) {
			options.format = unfinished.format;
		}
		self.run(&options, stop).await?;
		Ok(())
	}

	/// Checks the tiles of a staged generation, publishes it and deletes the ones that are
	/// obsolete then. Returns false if it was stopped.
	pub(crate) async fn publish(
		&self,
		generation: i64,
		format: i16,
		check: UnscannedCheck,
		stop: &AtomicBool,
	) -> Result<bool> {
		let mut options = BuildOptions::service(check);
		options.format = format;
		options.publish_generation = Some(generation);
		// Its own dashboard and API read this format, and one of them has just asked.
		options.confirm_compatible_reader = true;
		Ok(self.run(&options, stop).await?.complete)
	}

	async fn run(&self, options: &BuildOptions, stop: &AtomicBool) -> Result<builder::Outcome> {
		let scratch = scratch(&self.root);
		let volume = Some(&*self.volume);
		let url = self.url.as_deref();
		build(
			url,
			options,
			&self.root,
			&scratch,
			volume,
			self.reserve,
			stop,
		)
		.await
	}
}

#[cfg(unix)]
fn share_a_disk(one: &Path, other: &Path) -> Result<bool> {
	use std::os::unix::fs::MetadataExt;
	Ok(std::fs::metadata(one)?.dev() == std::fs::metadata(other)?.dev())
}

/// Takes more space than needed if they don't.
#[cfg(not(unix))]
fn share_a_disk(_: &Path, _: &Path) -> Result<bool> {
	Ok(true)
}

/// Whether another build is at work, so that this one can be tried again later.
pub(crate) fn is_other_build(error: &anyhow::Error) -> bool {
	matches!(error.downcast_ref(), Some(Stop::OtherBuild(_)))
}

/// Whether only discarding the build helps.
pub(crate) fn is_unusable(error: &anyhow::Error) -> bool {
	matches!(error.downcast_ref(), Some(Stop::Unusable(_)))
		|| error
			.downcast_ref::<std::io::Error>()
			.is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}
