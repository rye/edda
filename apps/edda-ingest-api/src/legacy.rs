//! Filesystem authority: immutable acceptance, indexing and ordered replay.
use crate::{now, valid_event_type};
use anyhow::{Context, Result, bail};
use edda_commander::{Projection, StoredRecord};
use edda_events::Hub;
use edda_journal_archive::ArchiveBatch as StoredBatch;
use edda_journal_protocol::{
    BatchReceipt, JournalBatch, JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS,
    MAX_RECORD_BYTES, RecordRejection, SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;
pub(crate) struct Store {
    pub(crate) dir: PathBuf,
    pub(crate) _lock: File,
    pub(crate) collector_id: String,
    pub(crate) stream_id: Option<String>,
    pub(crate) sequences: BTreeMap<u64, RecordIndex>,
    pub(crate) cached_batch: Option<(PathBuf, Vec<StoredRecord>)>,
    pub(crate) failed: bool,
    #[cfg(test)]
    pub(crate) fail_after_commit: bool,
    pub(crate) events: HashMap<String, u64>,
    pub(crate) received_through: u64,
    pub(crate) projection: Projection,
    pub(crate) construction: crate::construction::Index,
    pub(crate) event_hub: Option<Hub>,
    pub(crate) event_startup_sequence: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct RecordIndex {
    pub(crate) event_id: String,
    pub(crate) location: RawLocation,
}

#[derive(Debug, Clone)]
pub(crate) enum RawLocation {
    Legacy(PathBuf),
    Batch { path: PathBuf, index: usize },
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Enrollment {
    pub(crate) collector_id: String,
    pub(crate) stream_id: String,
}

pub(crate) fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    Ok(())
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_mode(path, bytes, false)
}
pub(crate) fn atomic_write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_mode(path, bytes, true)
}
pub(crate) fn atomic_write_mode(path: &Path, bytes: &[u8], exclusive: bool) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    let temp = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    if exclusive {
        edda_files::publish_new(&temp, path)?;
    } else {
        fs::rename(&temp, path)?;
    }
    #[cfg(not(unix))]
    {
        let _ = exclusive;
        fs::rename(&temp, path)?;
    }
    sync_dir(parent)?;
    Ok(())
}

impl Store {
    #[cfg(test)]
    pub(crate) fn open(dir: PathBuf, collector_id: String) -> Result<Self> {
        Self::open_with_preflight(dir, collector_id, || Ok(()))
    }
    pub(crate) fn open_with_parser(
        dir: PathBuf,
        collector_id: String,
        parser: u32,
    ) -> Result<Self> {
        anyhow::ensure!(
            matches!(parser, 1..=3),
            "unsupported filesystem replay parser"
        );
        Self::open_versioned(dir, collector_id, parser, || Ok(()))
    }
    #[cfg(test)]
    pub(crate) fn open_with_preflight(
        dir: PathBuf,
        collector_id: String,
        after_preflight: impl FnOnce() -> Result<()>,
    ) -> Result<Self> {
        Self::open_versioned(dir, collector_id, 1, after_preflight)
    }
    fn open_versioned(
        dir: PathBuf,
        collector_id: String,
        parser: u32,
        after_preflight: impl FnOnce() -> Result<()>,
    ) -> Result<Self> {
        match fs::symlink_metadata(dir.join(".commander-authority")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => anyhow::bail!(
                "raw store has explicit SQL commander authority; legacy Store refused"
            ),
        }
        match fs::symlink_metadata(dir.join(".restore-incomplete")) {
            Ok(_) => bail!("restore archive is incomplete; explicit operator recovery required"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        after_preflight()?;
        fs::create_dir_all(dir.join("records"))?;
        fs::create_dir_all(dir.join("batches"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&dir, &dir.join("records"), &dir.join("batches")] {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
        }
        // Persist new archive directories before committing files inside them.
        sync_dir(&dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("store.lock"))?;
        lock.try_lock()
            .context("data directory is already locked by another server")?;
        // An explicit authority preparation/restore may have acquired and
        // released this lock after the early check. Refuse again under lock.
        for marker in [".commander-authority", ".restore-incomplete"] {
            match fs::symlink_metadata(dir.join(marker)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
                Ok(_) => anyhow::bail!(
                    "raw store authority changed before lock acquisition; legacy Store refused"
                ),
            }
        }
        let enrollment = dir.join("enrollment.json");
        let stream_id = if enrollment.exists() {
            let e: Enrollment = serde_json::from_slice(&fs::read(enrollment)?)?;
            if e.collector_id != collector_id {
                bail!("configured collector differs from durable enrollment");
            }
            Some(e.stream_id)
        } else {
            None
        };
        let mut store = Self {
            dir,
            _lock: lock,
            collector_id,
            stream_id,
            sequences: BTreeMap::new(),
            events: HashMap::new(),
            cached_batch: None,
            failed: false,
            #[cfg(test)]
            fail_after_commit: false,
            received_through: 0,
            projection: Projection {
                parser_version: parser,
                ..Default::default()
            },
            construction: crate::construction::Index::default(),
            event_hub: None,
            event_startup_sequence: 0,
        };
        for entry in fs::read_dir(store.dir.join("records"))? {
            let path = entry?.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let stored: StoredRecord =
                Self::read_archive(&path).context("corrupt durable journal record")?;
            if path != store.record_path(stored.record.sequence) {
                bail!("durable record filename/sequence mismatch");
            }
            store.index_record(&stored, RawLocation::Legacy(path))?;
        }
        for entry in fs::read_dir(store.dir.join("batches"))? {
            let path = entry?.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let batch = Self::read_batch(&path)?;
            for (index, stored) in batch.records.iter().enumerate() {
                store.index_record(
                    stored,
                    RawLocation::Batch {
                        path: path.clone(),
                        index,
                    },
                )?;
            }
        }
        if !store.sequences.is_empty() && store.stream_id.is_none() {
            bail!("records exist without enrollment");
        }
        store.event_startup_sequence = store.highest_stored_sequence();
        store.advance_received();
        // Derived state is disposable. Rebuild from immutable legacy and batch records.
        atomic_write(&store.dir.join("processing.jsonl"), b"")?;
        store.process_contiguous()?;
        Ok(store)
    }
    pub(crate) fn read_archive<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
        // Source wire batches are capped at 4 MiB; allow bounded storage metadata overhead.
        if fs::metadata(path)?.len() > edda_journal_archive::MAX_ARTIFACT_BYTES {
            bail!("durable archive exceeds size limit");
        }
        let bytes = edda_journal_archive::read_bytes(
            &mut File::open(path)?,
            edda_journal_archive::MAX_ARTIFACT_BYTES,
        )?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub(crate) fn read_batch(path: &Path) -> Result<StoredBatch> {
        let batch: StoredBatch =
            Self::read_archive(path).context("corrupt durable journal batch")?;
        if batch.archive_version != edda_journal_archive::ARCHIVE_VERSION
            || batch.records.is_empty()
            || batch.records.len() > MAX_BATCH_RECORDS
        {
            bail!("invalid durable batch version/count");
        }
        Ok(batch)
    }
    pub(crate) fn index_record(
        &mut self,
        stored: &StoredRecord,
        location: RawLocation,
    ) -> Result<()> {
        let record = &stored.record;
        if Self::validate_record(record).is_some() {
            bail!("durable record failed integrity validation");
        }
        if self.events.contains_key(&record.event_id)
            || self.sequences.contains_key(&record.sequence)
        {
            bail!("duplicate/conflicting durable records");
        }
        self.events.insert(record.event_id.clone(), record.sequence);
        self.sequences.insert(
            record.sequence,
            RecordIndex {
                event_id: record.event_id.clone(),
                location,
            },
        );
        Ok(())
    }
    pub(crate) fn read_record(&mut self, seq: u64) -> Result<StoredRecord> {
        let location = self
            .sequences
            .get(&seq)
            .context("missing indexed record")?
            .location
            .clone();
        match location {
            RawLocation::Legacy(path) => Self::read_archive(&path),
            RawLocation::Batch { path, index } => {
                if !self
                    .cached_batch
                    .as_ref()
                    .is_some_and(|(cached, _)| cached == &path)
                {
                    self.cached_batch = Some((path.clone(), Self::read_batch(&path)?.records));
                }
                self.cached_batch
                    .as_ref()
                    .and_then(|(_, records)| records.get(index))
                    .cloned()
                    .context("invalid batch record locator")
            }
        }
    }
    pub(crate) fn record_path(&self, seq: u64) -> PathBuf {
        self.dir.join("records").join(format!("{seq:020}.json"))
    }
    pub(crate) fn validate_record(r: &JournalRecord) -> Option<&'static str> {
        if r.sequence == 0 {
            Some("sequence_must_start_at_one")
        } else if r.file_id.is_empty() || r.file_id.len() > 256 {
            Some("invalid_file_id")
        } else if r.raw_line.len() > MAX_RECORD_BYTES {
            Some("record_too_large")
        } else if !r.raw_line.ends_with('\n') {
            Some("incomplete_line")
        } else if r.raw_line[..r.raw_line.len() - 1].contains('\n') {
            Some("multiple_lines")
        } else if r.byte_offset.checked_add(r.raw_line.len() as u64).is_none() {
            Some("offset_overflow")
        } else if r.expected_event_id() != r.event_id {
            Some("digest_mismatch")
        } else {
            None
        }
    }
    pub(crate) fn advance_received(&mut self) {
        while self.received_through < u64::MAX
            && self.sequences.contains_key(&(self.received_through + 1))
        {
            self.received_through += 1;
        }
    }
    pub(crate) fn ingest(&mut self, batch: JournalBatch) -> Result<BatchReceipt> {
        if self.failed {
            return Err(crate::failure::StoreFailure::RestartRequired.into());
        }
        if self
            .stream_id
            .as_ref()
            .is_some_and(|stream| stream != &batch.stream_id)
        {
            return Err(crate::failure::StoreFailure::StreamConflict.into());
        }
        let result = self.ingest_inner(batch);
        // A failed sync may have already renamed a durable file. Stop rather than commit
        // overlapping raw data with stale indexes. Restart rebuilds indexes from disk.
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    pub(crate) fn ingest_inner(&mut self, batch: JournalBatch) -> Result<BatchReceipt> {
        let started = Instant::now();
        if self.stream_id.is_none() {
            let enrollment = Enrollment {
                collector_id: self.collector_id.clone(),
                stream_id: batch.stream_id.clone(),
            };
            atomic_write_new(
                &self.dir.join("enrollment.json"),
                &serde_json::to_vec(&enrollment)?,
            )?;
            self.stream_id = Some(batch.stream_id.clone());
        }
        let mut receipt = BatchReceipt {
            schema_version: SCHEMA_VERSION,
            batch_id: batch.batch_id,
            accepted: vec![],
            duplicates: vec![],
            rejected: vec![],
            received_through: 0,
            processed_through: 0,
        };
        let mut pending: Vec<StoredRecord> = Vec::new();
        let mut pending_sequences: HashMap<u64, usize> = HashMap::new();
        let mut pending_events: HashMap<String, u64> = HashMap::new();
        let received_at_unix = now();
        for record in batch.records {
            let reason = if let Some(reason) = Self::validate_record(&record) {
                Some(reason)
            } else if let Some(existing) = self.sequences.get(&record.sequence) {
                if existing.event_id == record.event_id {
                    if self.read_record(record.sequence)?.record == record {
                        receipt.duplicates.push(record.event_id);
                        continue;
                    }
                    Some("sequence_content_conflict")
                } else {
                    Some("sequence_conflict")
                }
            } else if let Some(index) = pending_sequences.get(&record.sequence) {
                if pending[*index].record == record {
                    receipt.duplicates.push(record.event_id);
                    continue;
                }
                Some("sequence_conflict")
            } else if self.events.contains_key(&record.event_id)
                || pending_events.contains_key(&record.event_id)
            {
                Some("event_sequence_conflict")
            } else if record.sequence > self.received_through.saturating_add(100_000) {
                Some("sequence_gap_too_large")
            } else {
                None
            };
            if let Some(reason) = reason {
                receipt.rejected.push(RecordRejection {
                    event_id: record.event_id,
                    reason: reason.into(),
                });
                continue;
            }
            pending_events.insert(record.event_id.clone(), record.sequence);
            pending_sequences.insert(record.sequence, pending.len());
            receipt.accepted.push(record.event_id.clone());
            pending.push(StoredRecord {
                record,
                received_at_unix,
            });
        }
        let validate_ms = started.elapsed().as_millis();
        let commit_started = Instant::now();
        if !pending.is_empty() {
            let path = self
                .dir
                .join("batches")
                .join(format!("{}.json", Uuid::new_v4()));
            let stored = StoredBatch::new(pending)?;
            atomic_write_new(&path, &serde_json::to_vec(&stored)?)?;
            #[cfg(test)]
            if self.fail_after_commit {
                bail!("injected failure after durable commit");
            }
            for (index, record) in stored.records.iter().enumerate() {
                self.index_record(
                    record,
                    RawLocation::Batch {
                        path: path.clone(),
                        index,
                    },
                )?;
            }
            self.cached_batch = Some((path, stored.records));
        }
        let commit_ms = commit_started.elapsed().as_millis();
        self.advance_received();
        let process_started = Instant::now();
        self.process_contiguous()?;
        receipt.received_through = self.received_through;
        receipt.processed_through = self.projection.processed_through;
        eprintln!(
            "server_ingest accepted={} duplicates={} rejected={} validate_ms={} commit_ms={} process_ms={} total_ms={}",
            receipt.accepted.len(),
            receipt.duplicates.len(),
            receipt.rejected.len(),
            validate_ms,
            commit_ms,
            process_started.elapsed().as_millis(),
            started.elapsed().as_millis()
        );
        Ok(receipt)
    }
    pub(crate) fn process_contiguous(&mut self) -> Result<()> {
        let mut dispositions = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("processing.jsonl"))?;
        let mut output = Vec::new();
        let before = self.projection.processed_through;
        while self.projection.processed_through < self.received_through {
            let sequence = self.projection.processed_through + 1;
            let stored = self.read_record(sequence)?;
            // Parse once. Unknown valid event fields remain available to the private
            // feed even when the current state reducer does not understand them.
            let parsed = serde_json::from_str::<Value>(&stored.record.raw_line).ok();
            self.construction.apply(parsed.as_ref(), &stored)?;
            let disposition = match parsed.as_ref() {
                Some(value) => self.projection.apply_parsed(value, &stored),
                None => self.projection.malformed_record(),
            };
            self.projection.processed_through = sequence;
            if let Some(value) = parsed.as_ref() {
                self.publish_processed(&stored, value);
            }
            writeln!(
                output,
                "{}",
                json!({"sequence": sequence, "event_id": stored.record.event_id, "parser_version": self.projection.parser_version, "disposition": disposition})
            )?;
            // Replay may span a full history: flush bounded derived output buffers.
            if output.len() >= MAX_BATCH_BYTES {
                dispositions.write_all(&output)?;
                output.clear();
            }
        }
        if !output.is_empty() {
            dispositions.write_all(&output)?;
        }
        if self.projection.processed_through != before {
            dispositions.sync_all()?;
        }
        Ok(())
    }
    pub(crate) fn has_gaps(&self) -> bool {
        self.sequences
            .last_key_value()
            .is_some_and(|(seq, _)| *seq > self.received_through)
    }

    pub(crate) fn highest_stored_sequence(&self) -> u64 {
        // Buffered records behind gaps are already pre-start raw data, too.
        self.sequences
            .last_key_value()
            .map_or(0, |(sequence, _)| *sequence)
    }

    pub(crate) fn attach_hub(&mut self, hub: Hub) {
        self.event_hub = Some(hub);
        self.publish_exploration_snapshot();
    }

    pub(crate) fn publish_exploration_snapshot(&self) {
        let Some(hub) = &self.event_hub else {
            return;
        };
        if !hub.snapshot(crate::event_presentation::snapshot(&self.projection, None)) {
            // Hub replaces oversized snapshots with an explicit empty/incomplete
            // state so an old eligibility set cannot survive a departure or DSS.
            eprintln!("event_feed snapshot_omitted=frame_size_limit");
        }
    }

    pub(crate) fn publish_processed(&self, stored: &StoredRecord, value: &Value) {
        let Some(hub) = &self.event_hub else {
            return;
        };
        let Some(kind) = value.get("event").and_then(Value::as_str) else {
            return;
        };
        // Old durable records may only become reducible after a new gap-filling
        // upload. They still are replay, not live event deliveries.
        if stored.record.sequence > self.event_startup_sequence && valid_event_type(kind) {
            for (index, event) in
                crate::event_presentation::events(&self.projection, stored, value, kind)
                    .into_iter()
                    .enumerate()
            {
                if !hub.publish(event) {
                    if index == 0 {
                        eprintln!("event_feed event_omitted=frame_size_limit");
                    } else {
                        eprintln!("event_feed derived_omitted=frame_size_limit");
                    }
                }
            }
        }
        if matches!(
            kind,
            "Location"
                | "FSDJump"
                | "CarrierJump"
                | "Scan"
                | "FSSBodySignals"
                | "SAASignalsFound"
                | "SAAScanComplete"
        ) {
            // State is coalesced separately from event queues and is unfiltered:
            // clients subscribed only to Bounty must still see departures/DSS.
            self.publish_exploration_snapshot();
        }
    }
}
