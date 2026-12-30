//! Durable spool snapshots and enrollment.
use super::{
	Context, LimitedWriter, MAX_DIRECTORY_ENTRIES, MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_FILES,
	OpenOptions, Path, PathBuf, Result, State, Store, Uuid, Write, ensure, fs, read_snapshot,
	sync_directory,
};
impl Store {
	/// Inspect initialized state without creating an enrollment in an empty directory.
	///
	/// # Errors
	///
	/// Returns an error if the snapshot directory or persisted state is unavailable or invalid,
	/// or a filesystem operation fails.
	pub fn open_if_initialized(directory: &Path) -> Result<Option<Self>> {
		if !directory.exists() {
			return Ok(None);
		}
		ensure!(
			directory.is_dir(),
			"collector state directory must be a directory"
		);
		if snapshots(directory)?.is_empty() {
			return Ok(None);
		}
		Ok(Some(Self::open_existing(directory)?))
	}

	/// Opens the state directory, creates it if necessary, and locks it.
	///
	/// # Errors
	///
	/// Returns an error if the required directory, lock, profile, or persisted state cannot be
	/// opened or validated.
	pub fn open(directory: &Path) -> Result<Self> {
		let mut builder = fs::DirBuilder::new();
		builder.recursive(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::DirBuilderExt;
			builder.mode(0o700);
		}
		builder.create(directory)?;
		let mut options = OpenOptions::new();
		options.create(true).truncate(false).read(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600);
		}
		let lock = options.open(directory.join("collector.lock"))?;
		fs2::FileExt::try_lock_exclusive(&lock)
			.context("another collector is using this state directory")?;
		let mut snapshots = snapshots(directory)?;
		snapshots.sort_by_key(|(generation, _)| *generation);
		let (generation, state) = if let Some((generation, path)) = snapshots.last() {
			// Never silently fall back to an older snapshot: that could reuse sequence IDs.
			(*generation, read_snapshot(path, MAX_SNAPSHOT_BYTES)?)
		} else {
			(0, State::default())
		};
		let mut store = Self {
			directory: directory.into(),
			generation,
			last_unavailable_count: None,
			_lock: lock,
			state,
		};
		store.validate_rejection()?;
		if generation == 0 {
			store.persist()?;
		}
		Ok(store)
	}

	/// Offline operator access never creates a new enrollment/state directory.
	///
	/// # Errors
	///
	/// Returns an error if the snapshot directory or persisted state is unavailable or invalid,
	/// or a filesystem operation fails.
	pub fn open_existing(directory: &Path) -> Result<Self> {
		ensure!(
			directory.is_dir(),
			"existing collector state directory required"
		);
		ensure!(
			!snapshots(directory)?.is_empty(),
			"existing collector snapshot required"
		);
		Self::open(directory)
	}

	/// Sets the collector ID of a new state directory. The same ID again changes nothing.
	///
	/// # Errors
	///
	/// Returns an error if the collector ID is invalid, enrollment conflicts with current state,
	/// or the snapshot cannot be persisted.
	pub fn enroll(&mut self, collector_id: &str) -> Result<()> {
		ensure!(
			!collector_id.is_empty() && collector_id.len() <= 128,
			"collector ID must be 1–128 bytes"
		);
		if self.state.collector_id == collector_id {
			return Ok(());
		}
		ensure!(
			!self.is_paused(),
			"collector paused; resume before changing enrollment"
		);
		ensure!(
			self.state.next_sequence == 1
				&& self.state.files.is_empty()
				&& self.state.pending.is_empty(),
			"state directory belongs to another collector ID"
		);
		let before = std::mem::replace(&mut self.state.collector_id, collector_id.into());
		if let Err(error) = self.persist() {
			self.state.collector_id = before;
			return Err(error);
		}
		Ok(())
	}

	/// Keeps this store for one commander from now on.
	pub(crate) fn bind(&mut self, commander: &str) -> Result<()> {
		if let Some(own) = &self.state.commander {
			ensure!(
				own == commander,
				"state directory belongs to another commander"
			);
			return Ok(());
		}
		self.state.commander = Some(commander.into());
		if let Err(error) = self.persist() {
			self.state.commander = None;
			return Err(error);
		}
		Ok(())
	}

	/// How far each journal file is captured.
	pub(crate) fn captured(&self) -> impl Iterator<Item = (&str, u64)> {
		let files = self.state.files.iter();
		files.map(|(name, checkpoint)| (name.as_str(), checkpoint.offset))
	}

	#[must_use]
	pub fn state(&self) -> &State {
		&self.state
	}

	pub(super) fn persist(&mut self) -> Result<()> {
		let next = self
			.generation
			.checked_add(1)
			.context("snapshot generation exhausted")?;
		let temp = self
			.directory
			.join(format!("snapshot-{next:020}-{}.tmp", Uuid::new_v4()));
		let final_path = self.directory.join(format!("snapshot-{next:020}.json"));
		let mut options = OpenOptions::new();
		options.create_new(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600);
		}
		let mut file = options.open(&temp)?;
		serde_json::to_writer(
			&mut LimitedWriter {
				inner: &mut file,
				remaining: MAX_SNAPSHOT_BYTES,
				exceeded: false,
			},
			&self.state,
		)?;
		file.flush()?;
		file.sync_all()?;
		drop(file);
		// Destination is new; this works on Windows without replacing an open/existing file.
		#[cfg(unix)]
		edd_files::publish_new(&temp, &final_path)?;
		#[cfg(not(unix))]
		fs::rename(&temp, &final_path)?;
		sync_directory(&self.directory)?;
		self.generation = next;
		// Keep the previous committed generation as well. Interrupted temp files are never read.
		for (generation, path) in snapshots(&self.directory)? {
			if generation < next - 1 {
				fs::remove_file(path)?;
			}
		}
		for (index, entry) in fs::read_dir(&self.directory)?.enumerate() {
			ensure!(
				index < MAX_DIRECTORY_ENTRIES,
				"collector cleanup entry capacity reached; committed data preserved"
			);
			let path = entry?.path();
			if snapshot_temp(&path) {
				fs::remove_file(path)?;
			}
		}
		Ok(())
	}
}
pub(super) fn snapshot_temp(path: &Path) -> bool {
	let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
		return false;
	};
	let Some(stem) = name
		.strip_prefix("snapshot-")
		.and_then(|v| v.strip_suffix(".tmp"))
	else {
		return false;
	};
	stem.get(..20)
		.is_some_and(|v| v.bytes().all(|c| c.is_ascii_digit()))
		&& stem.as_bytes().get(20) == Some(&b'-')
		&& stem
			.get(21..)
			.is_some_and(|v| v.len() == 36 && Uuid::parse_str(v).is_ok())
}

pub(super) fn snapshots(directory: &Path) -> Result<Vec<(u64, PathBuf)>> {
	let mut result = Vec::new();
	for (index, entry) in fs::read_dir(directory)?.enumerate() {
		ensure!(
			index < MAX_DIRECTORY_ENTRIES,
			"collector state directory entry capacity reached; existing data preserved"
		);
		let path = entry?.path();
		if let Some(number) = path
			.file_name()
			.and_then(|v| v.to_str())
			.and_then(|v| v.strip_prefix("snapshot-"))
			.and_then(|v| v.strip_suffix(".json"))
			.and_then(|v| v.parse::<u64>().ok())
		{
			ensure!(
				result.len() < MAX_SNAPSHOT_FILES,
				"collector snapshot history capacity reached; existing data preserved"
			);
			result.push((number, path));
		}
	}
	Ok(result)
}
