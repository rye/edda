//! Opaque journal tailing and bounded capture.
use super::*;
impl Store {
    /// Capture a bounded burst, stopping earlier if the spool is full or no complete lines remain.
    /// Returns the number of newly captured lines. Every cursor advance is committed
    /// in the same snapshot as its raw pending record.
    pub fn capture(&mut self, journal_directory: &Path, max_spool_bytes: usize) -> Result<usize> {
        self.ensure_unblocked()?;
        let before = self.state.clone();
        let result = self.capture_pending(journal_directory, max_spool_bytes);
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
    ) -> Result<usize> {
        ensure!(
            (MAX_RECORD_BYTES * 2..=MAX_SPOOL_BYTES).contains(&max_spool_bytes),
            "spool cap must be 2..64 MiB"
        );
        let mut paths = Vec::new();
        for (index, entry) in fs::read_dir(journal_directory)?.enumerate() {
            ensure!(
                index < MAX_DIRECTORY_ENTRIES,
                "journal directory entry capacity reached; cursors preserved"
            );
            let path = entry?.path();
            if path
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.starts_with("Journal.") && v.ends_with(".log"))
            {
                paths.push(path);
            }
        }
        paths.sort();
        let present: HashSet<&str> = paths
            .iter()
            .filter_map(|path| path.file_name()?.to_str())
            .collect();
        let unavailable = self
            .state
            .files
            .keys()
            .filter(|name| !present.contains(name.as_str()))
            .count();
        if unavailable > 0 && self.last_unavailable_count != Some(unavailable) {
            eprintln!(
                "{unavailable} checkpointed journal files unavailable; checkpoints retained; uncaptured history cannot be verified"
            );
        }
        self.last_unavailable_count = Some(unavailable);
        // The observation is durable even if no new complete record is captured.
        // Reappearance clears only current absence, never the historical caveat.
        for (name, checkpoint) in &mut self.state.files {
            checkpoint.source_unavailable = !present.contains(name.as_str());
            checkpoint.source_unavailability_observed |= checkpoint.source_unavailable;
        }
        let mut captured = 0;
        for path in paths {
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .context("journal filename is not UTF-8")?
                .to_owned();
            let mut file = open_journal(&path)?;
            let length = file.metadata()?.len();
            if let Some(cp) = self.state.files.get_mut(&name)
                && length < cp.offset
            {
                // A temporarily empty/partial rewrite must not erase evidence
                // of truncation if it regrows before the next scan or restart.
                cp.observe_replacement();
            }
            let first = read_line(&mut file)?;
            if first.is_empty() || !first.ends_with(b"\n") {
                if let Some(cp) = self.state.files.get_mut(&name) {
                    cp.observe_replacement();
                }
                continue;
            }
            let first_digest = digest(&first);
            let mut checkpoint = self.state.files.get(&name).cloned();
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
                    digest(&read_line(&mut file)?) != cp.last_digest
                } else {
                    false
                };
                if changed {
                    self.state
                        .files
                        .get_mut(&name)
                        .expect("checkpoint was just read")
                        .observe_replacement();
                    eprintln!(
                        "journal replacement/truncation detected; preserving pending records and starting a new file generation"
                    );
                    checkpoint = None;
                }
            }
            let replacement_observed = self
                .state
                .files
                .get(&name)
                .is_some_and(|cp| cp.replacement_observed);
            let mut cp = checkpoint.unwrap_or_else(|| {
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
            });
            file.seek(SeekFrom::Start(cp.offset))?;
            loop {
                let bytes = read_line(&mut file)?;
                if bytes.is_empty() || !bytes.ends_with(b"\n") {
                    break;
                }
                let raw_line = String::from_utf8(bytes)
                    .context("journal line is not UTF-8; cursor preserved")?;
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
                        bail!("spool cap too small for a captured record and checkpoints");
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
    let buffered = reader.buffer().len() as i64;
    let file = reader.into_inner().into_inner();
    file.seek(SeekFrom::Current(-buffered))?;
    ensure!(
        bytes.len() <= MAX_RECORD_BYTES,
        "journal line exceeds {} bytes; cursor preserved",
        MAX_RECORD_BYTES
    );
    Ok(bytes)
}
