//! Opaque journal tailing and bounded capture.
use super::{
	BufRead, BufReader, Checkpoint, Context, Digest, File, HashSet, JournalRecord,
	MAX_BATCH_RECORDS, MAX_DIRECTORY_ENTRIES, MAX_RECORD_BYTES, MAX_SPOOL_BYTES, OpenOptions, Path,
	PathBuf, Read, Result, Seek, SeekFrom, Sha256, Store, Uuid, bail, digest, ensure, event_id, fs,
	state_fits,
};
use crate::survey::Survey;
impl Store {
	/// Reads new complete lines from the journal files into the spool, and returns how
	/// many.
	///
	/// It reads at most 256 lines, from the oldest journal file to the newest. So call it
	/// again until it returns 0: then nothing is new, or the spool is full. The files are
	/// those in `journal_directory` with names like `Journal.*.log`. A last line without
	/// a line ending is left for a later call.
	///
	/// `max_spool_bytes` limits the size of the saved state, which is mostly the spool: 2
	/// MiB to [`MAX_SPOOL_BYTES`]. If the limit is reached, nothing more is read until
	/// the server has confirmed some records.
	///
	/// If a journal file was cut short or replaced since the last call, it is read again
	/// from its start, as a new file. If the server has some of the lines already, it
	/// cannot tell, and their events can count twice. All lines are taken, whoever plays.
	/// Companion files are not read here.
	///
	/// # Errors
	///
	/// Returns an error, for example, if
	///
	/// - the store is paused or blocked,
	/// - `journal_directory` cannot be read, or `max_spool_bytes` is out of range,
	/// - a line is not UTF-8 or longer than the server accepts,
	/// - `max_spool_bytes` is too small for even one record,
	/// - the state cannot be written.
	///
	/// Lines that were read before a bad one are kept in the spool. The bad line and all
	/// after it, also those in newer files, are never read. Each further call returns the
	/// error again.
	pub fn capture(&mut self, journal_directory: &Path, max_spool_bytes: usize) -> Result<usize> {
		self.capture_own(journal_directory, max_spool_bytes, None)
	}

	/// The same, but with a survey only the lines of the store's own commander. Each
	/// cursor stays in front of the lines of others until an own line follows.
	pub(crate) fn capture_own(
		&mut self,
		journal_directory: &Path,
		max_spool_bytes: usize,
		survey: Option<&Survey>,
	) -> Result<usize> {
		self.ensure_unblocked()?;
		let before = self.state.clone();
		let result = self.capture_pending(journal_directory, max_spool_bytes, survey);
		// One durable commit per bounded burst, including valid records before a
		// later source error. Raw lines and their cursor updates commit together.
		if (self.state.next_sequence != before.next_sequence || self.state.files != before.files)
			&& let Err(error) = self.persist()
		{
			self.state = before;
			return Err(error);
		}
		result
	}

	pub(super) fn capture_pending(
		&mut self,
		journal_directory: &Path,
		max_spool_bytes: usize,
		survey: Option<&Survey>,
	) -> Result<usize> {
		let own = match survey {
			Some(survey) => {
				let commander = self.state.commander.clone();
				Some((survey, commander.context("the state has no commander")?))
			}
			None => None,
		};
		ensure!(
			(MAX_RECORD_BYTES * 2..=MAX_SPOOL_BYTES).contains(&max_spool_bytes),
			"spool cap must be 2..64 MiB"
		);
		let paths = journal_files(journal_directory)?;
		self.observe_present(&paths);
		let mut captured = 0;
		for (name, path) in paths {
			if own
				.as_ref()
				.is_some_and(|(survey, commander)| !survey.has_lines_of(commander, &name))
			{
				continue;
			}
			let mut file = open_journal(&path)?;
			let Some(mut cp) = self.checkpoint_for(&name, &mut file)? else {
				continue;
			};
			file.seek(SeekFrom::Start(cp.offset))?;
			loop {
				if let Some((survey, commander)) = &own {
					let next = survey.next(commander, &name, &cp.first_line_digest, cp.offset);
					let Some(run) = next else { break };
					if let Some(before) = run.before {
						(cp.last_start, cp.last_digest) = before;
						cp.offset = run.start;
						file.seek(SeekFrom::Start(cp.offset))?;
					}
				}
				let bytes = read_line(&mut file)?;
				if bytes.is_empty() || !bytes.ends_with(b"\n") {
					break;
				}
				let raw_line = String::from_utf8(bytes).with_context(|| {
					format!(
						"the journal file {name} has a line that is not UTF-8 text, so the collector cannot send it or what follows"
					)
				})?;
				let record = JournalRecord {
					sequence: self.state.next_sequence,
					file_id: cp.file_id.clone(),
					byte_offset: cp.offset,
					event_id: event_id(&cp.file_id, cp.offset, &raw_line),
					raw_line,
				};
				let previous_checkpoint = self.state.files.get(&name).cloned();
				let previous_sequence = self.state.next_sequence;
				let next_sequence = previous_sequence
					.checked_add(1)
					.context("transport sequence exhausted")?;
				cp.last_start = cp.offset;
				cp.offset = cp
					.offset
					.checked_add(record.raw_line.len() as u64)
					.context("file offset exhausted")?;
				cp.last_digest = digest(record.raw_line.as_bytes());
				self.state.files.insert(name.clone(), cp.clone());
				self.state.next_sequence = next_sequence;
				self.state.pending.push(record);
				if !state_fits(&self.state, max_spool_bytes)? {
					self.state.pending.pop();
					self.state.next_sequence = previous_sequence;
					if let Some(previous) = previous_checkpoint {
						self.state.files.insert(name.clone(), previous);
					} else {
						self.state.files.remove(&name);
					}
					if self.state.pending.is_empty() {
						bail!(
							"--max-spool-bytes is too small for the next journal line. Set a larger value"
						);
					}
					return Ok(captured);
				}
				captured += 1;
				// Yield to delivery promptly during large first-run backfills instead
				// of filling the entire disk spool before the first HTTP request.
				if captured >= MAX_BATCH_RECORDS {
					return Ok(captured);
				}
			}
		}
		Ok(captured)
	}

	/// Remembers which files that were read before are gone, and says so if that changed.
	fn observe_present(&mut self, paths: &[(String, PathBuf)]) {
		let present: HashSet<&str> = paths.iter().map(|(name, _)| name.as_str()).collect();
		let unavailable = self
			.state
			.files
			.keys()
			.filter(|name| !present.contains(name.as_str()))
			.count();
		if unavailable > 0 && self.last_unavailable_count != Some(unavailable) {
			eprintln!(
				"warning: the journal folder no longer has {} that the collector read earlier. Lines that it had not read yet cannot be sent",
				crate::count(unavailable, "file")
			);
		}
		self.last_unavailable_count = Some(unavailable);
		// The observation is durable even if no new complete record is captured.
		// Reappearance clears only current absence, never the historical caveat.
		for (name, checkpoint) in &mut self.state.files {
			checkpoint.source_unavailable = !present.contains(name.as_str());
			checkpoint.source_unavailability_observed |= checkpoint.source_unavailable;
		}
	}

	fn checkpoint_for(&mut self, name: &str, file: &mut File) -> Result<Option<Checkpoint>> {
		let length = file.metadata()?.len();
		if let Some(cp) = self.state.files.get_mut(name)
			&& length < cp.offset
		{
			// A temporarily empty/partial rewrite must not erase evidence
			// of truncation if it regrows before the next scan or restart.
			cp.observe_replacement();
		}
		let first = read_line(file)?;
		if first.is_empty() || !first.ends_with(b"\n") {
			if let Some(cp) = self.state.files.get_mut(name) {
				cp.observe_replacement();
			}
			return Ok(None);
		}
		let first_digest = digest(&first);
		let mut checkpoint = self.state.files.get(name).cloned();
		let source_unavailability_observed = checkpoint
			.as_ref()
			.is_some_and(|cp| cp.source_unavailability_observed);
		if let Some(cp) = &checkpoint {
			let changed = if cp.replacement_pending
				|| cp.offset > length
				|| cp.first_line_digest != first_digest
			{
				true
			} else if cp.offset > 0 {
				file.seek(SeekFrom::Start(cp.last_start))?;
				digest(&read_line(file)?) != cp.last_digest
			} else {
				false
			};
			if changed {
				self.state
					.files
					.get_mut(name)
					.expect("checkpoint was just read")
					.observe_replacement();
				eprintln!(
					"warning: the journal file {name} was replaced or shortened. The collector reads it again from the start. Lines that wait to be sent are kept"
				);
				checkpoint = None;
			}
		}
		let replacement_observed = self
			.state
			.files
			.get(name)
			.is_some_and(|cp| cp.replacement_observed);
		Ok(Some(checkpoint.unwrap_or_else(|| {
			let mut hash = Sha256::new();
			hash.update(name.as_bytes());
			hash.update(first_digest.as_bytes());
			// New generation is persisted together with the first captured record.
			hash.update(Uuid::new_v4().as_bytes());
			Checkpoint {
				file_id: format!("{:x}", hash.finalize()),
				first_line_digest: first_digest,
				offset: 0,
				last_start: 0,
				last_digest: String::new(),
				source_unavailable: false,
				source_unavailability_observed,
				replacement_pending: false,
				replacement_observed,
			}
		})))
	}
}
/// The journal files with their names, from the oldest to the newest.
pub(crate) fn journal_files(directory: &Path) -> Result<Vec<(String, PathBuf)>> {
	let mut files = Vec::new();
	for (index, entry) in fs::read_dir(directory)?.enumerate() {
		ensure!(
			index < MAX_DIRECTORY_ENTRIES,
			"journal directory entry capacity reached; cursors preserved"
		);
		let path = entry?.path();
		if let Some(name) = path.file_name().and_then(|name| name.to_str())
			&& name.starts_with("Journal.")
			&& name.strip_suffix(".log").is_some()
		{
			files.push((name.to_owned(), path));
		}
	}
	files.sort_by_cached_key(|(name, _)| (written(name), name.clone()));
	Ok(files)
}

/// The part of a journal's name that says when it was started. Until 2022 that was
/// `Journal.210512193000.01.log`, now it is `Journal.2026-05-12T193000.01.log`.
fn written(name: &str) -> String {
	let time = name.split('.').nth(1).unwrap_or_default();
	if time.len() == 12 && time.bytes().all(|b| b.is_ascii_digit()) {
		let (year, month, day) = (&time[..2], &time[2..4], &time[4..6]);
		format!("20{year}-{month}-{day}T{}", &time[6..])
	} else {
		time.to_owned()
	}
}
pub(super) fn open_journal(path: &Path) -> Result<File> {
	ensure!(
		fs::symlink_metadata(path)?.is_file(),
		"journal source must be a regular file; cursors preserved"
	);
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		// Protect the interval between the metadata check and open: a replaced
		// symlink must not be followed and a FIFO must not block.
		options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
	}
	let file = options.open(path).context("cannot open journal")?;
	ensure!(
		file.metadata()?.is_file(),
		"opened journal source must be a regular file; cursors preserved"
	);
	Ok(file)
}

pub(super) fn read_line(file: &mut File) -> Result<Vec<u8>> {
	let mut bytes = Vec::new();
	let mut reader = BufReader::new(file.take((MAX_RECORD_BYTES + 1) as u64));
	reader.read_until(b'\n', &mut bytes)?;
	// BufReader may have read ahead; restore to immediately after the returned line.
	let buffered = i64::try_from(reader.buffer().len())?;
	let file = reader.into_inner().into_inner();
	file.seek(SeekFrom::Current(-buffered))?;
	ensure!(
		bytes.len() <= MAX_RECORD_BYTES,
		"a journal line has more than {MAX_RECORD_BYTES} bytes, so the collector cannot send it or what follows"
	);
	Ok(bytes)
}
