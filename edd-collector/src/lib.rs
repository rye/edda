//! The collector: the program on the gaming PC that sends the journal to the Eddington
//! server.
//!
//! Elite Dangerous writes what happens to a commander into files on the gaming PC. The
//! collector reads the new lines, keeps them on its own disk until the server has them,
//! and sends them. It does not look at what the lines mean. The crate
//! `edd-journal-protocol` defines the messages, and explains the terms *stream*,
//! *record*, *receipt* and *companion file*.
//!
//! The program is part of the `eddington` command:
//!
//! - `eddington collector` ([`run_cli`]) reads and sends until it is stopped.
//! - `eddington collector-admin` ([`run_admin`]) looks at a stopped collector, pauses it,
//!   or lets it go on after the server refused a record.
//!
//! These options are required, on the command line or in the table `[edd-collector]` of
//! `eddington.toml`:
//!
//! - `server`: the address of the API. That of the dashboard server, `eddington ui`, works
//!   too, since it passes the journal on. It must begin with `https`, unless
//!   `allow_insecure_http` is set.
//! - `collector_id`: a name for this collector, which you choose and never change.
//! - `journal_dir`: the folder where the game writes its journal.
//! - `state_dir`: a folder for the collector itself, described below.
//!
//! # Token file or pairing
//!
//! There are two ways to get in:
//!
//! - **With a token file**, the option `token_file`. The server's settings have the same
//!   token and the same `collector_id`. Everything goes to one commander there.
//!   **If several commanders play on this PC, their journals are mixed for good.**
//! - **By pairing**, if the server has accounts. Run `eddington collector --pair` once. It
//!   shows a code, and somebody with an account enters it in the dashboard. The collector
//!   then keeps the commanders apart, and somebody accepts each new one in the dashboard.
//!   Prefer this if more than one commander may ever play on the PC.
//!
//! A collector with a token file can be paired later. What was mixed before stays so.
//!
//! # The state directory
//!
//! The collector remembers everything in its *state directory*: its ID, how far it has
//! read each journal file, and the records that the server has not confirmed. These
//! records are the *spool*. A [`Store`] is one such directory. A lock makes sure that
//! only one program uses it at a time.
//!
//! Every change is written as a new file before the call returns, together with how far
//! the journal files were read. So after a crash no line is lost or numbered twice. The
//! server may get a record twice, which does no harm.
//!
//! If several commanders play on the PC and the collector is paired, [`run_cli`] keeps
//! one of them in the state directory itself. Each other one has a state directory in the
//! folder `commanders` inside it, named after their Frontier ID.
//!
//! Do not delete the directory or bring back an old copy of it. An old copy would give
//! numbers to new lines that the server already knows from others. A new directory begins
//! a new stream, which the server does not accept as a continuation of the old one. If
//! the directory is lost anyway:
//!
//! - A paired collector has lost its credential too. Pair it again, and accept the
//!   commander again on the server. The server then keeps the new stream as the journal
//!   of an additional commander.
//! - The server of an unpaired collector refuses the new stream. Its operator has to give
//!   it a new, empty archive folder for the stream.
//!
//! The journal files that are still on the PC are read again from the start. What was
//! sent before stays in the old archive.
//!
//! # Order of the calls
//!
//! 1. [`Store::open`] opens or creates the state directory, and [`Store::enroll`] sets
//!    the ID under which the server knows the collector.
//! 2. [`Store::capture`] reads new lines from the journal files into the spool. It takes
//!    the lines of everybody who plays. If that is more than one commander, their
//!    journals are mixed for good.
//! 3. [`Store::next_batch`] puts the oldest records of the spool into a message for the
//!    server.
//! 4. [`Store::acknowledge`] takes the server's receipt and drops the records that it
//!    confirms. Then repeat from step 2.
//!
//! The HTTP requests between steps 3 and 4 are not part of the public interface. Neither
//! are the *pairing*, by which a user of the server lets this collector in, the reading
//! of companion files, and the choice of lines if several commanders play on one PC.
//! [`run_cli`] does all of these.
//!
//! ```
//! use edd_collector::Store;
//! use edd_journal_protocol::{BatchReceipt, SCHEMA_VERSION};
//!
//! let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
//! let journals = folder.join("journals");
//! std::fs::create_dir_all(&journals)?;
//! let lines = "{\"event\":\"Fileheader\"}\r\n{\"event\":\"Music\"}\r\n{\"event\":\"unfini";
//! std::fs::write(journals.join("Journal.3311-02-03T040506.01.log"), lines)?;
//!
//! let mut store = Store::open(&folder.join("state"))?;
//! store.enroll("synthetic-collector")?;
//! // The game is still writing the last line, so it stays for the next time.
//! assert_eq!(store.capture(&journals, 2 * 1024 * 1024)?, 2);
//!
//! let batch = store.next_batch()?.expect("two records wait");
//! // Here the batch goes to the server, which answers with a receipt.
//! let receipt = BatchReceipt {
//!     schema_version: SCHEMA_VERSION,
//!     batch_id: batch.batch_id.clone(),
//!     accepted: batch.records.iter().map(|record| record.event_id.clone()).collect(),
//!     duplicates: vec![],
//!     rejected: vec![],
//!     received_through: 2,
//!     processed_through: 2,
//! };
//! store.acknowledge(&batch, &receipt)?;
//! assert!(store.next_batch()?.is_none());
//! # drop(store);
//! # std::fs::remove_dir_all(folder)?;
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! # Where a record is safe
//!
//! A record is on the disk of the gaming PC from `capture` until the receipt. The server
//! confirms it only after it has written it to its own disk, in the format of the crate
//! `edd-journal-archive`. The crates `edd-commander` and `edd-private-journal` work with
//! these files. They belong to the server's side, and the collector does not use them.
use anyhow::{Context, Result, bail, ensure};
use edd_journal_protocol::{
	BatchReceipt, JournalBatch, JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS,
	MAX_RECORD_BYTES, SCHEMA_VERSION, event_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	collections::{BTreeMap, HashSet},
	fs::{self, File, OpenOptions},
	io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
};
use uuid::Uuid;
mod companion;

/// The highest limit that [`Store::capture`] accepts for the size of the spool: 64 MiB.
///
/// The lowest is 2 MiB, and [`run_cli`] uses 16 MiB unless it is told otherwise.
pub const MAX_SPOOL_BYTES: usize = 64 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = MAX_SPOOL_BYTES + 64 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 100_000;
const MAX_SNAPSHOT_FILES: usize = 256;

/// The error of [`Store::acknowledge`] for a receipt that is valid but mentions none of
/// the records.
///
/// Nothing changed, so the same records can be sent again. Use [`anyhow::Error::is`] to
/// tell it from other errors.
#[derive(Debug)]
pub struct NoProgressReceipt;
impl std::fmt::Display for NoProgressReceipt {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("the server confirmed none of the journal lines. They stay on this PC")
	}
}
impl std::error::Error for NoProgressReceipt {}

struct LimitedWriter<W> {
	inner: W,
	remaining: usize,
	exceeded: bool,
}
impl<W: Write> Write for LimitedWriter<W> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		if buf.len() > self.remaining {
			self.exceeded = true;
			return Err(std::io::Error::other(
				"collector snapshot byte bound exceeded",
			));
		}
		let written = self.inner.write(buf)?;
		self.remaining -= written;
		Ok(written)
	}
	fn flush(&mut self) -> std::io::Result<()> {
		self.inner.flush()
	}
}
fn state_fits(state: &State, limit: usize) -> Result<bool> {
	let mut writer = LimitedWriter {
		inner: std::io::sink(),
		remaining: limit,
		exceeded: false,
	};
	let result = serde_json::to_writer(&mut writer, state);
	if writer.exceeded {
		Ok(false)
	} else {
		result?;
		Ok(true)
	}
}
fn read_snapshot(path: &Path, limit: usize) -> Result<State> {
	let metadata = fs::symlink_metadata(path)?;
	ensure!(
		metadata.is_file() && metadata.len() <= limit as u64,
		"collector snapshot exceeds bounded regular-file input; existing data preserved"
	);
	let mut input = File::open(path)?.take(limit as u64 + 1);
	let state = serde_json::from_reader(BufReader::new(&mut input))
		.context("cannot read latest collector snapshot")?;
	ensure!(
		input.limit() > 0,
		"collector snapshot grew beyond read bound; existing data preserved"
	);
	Ok(state)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "The persisted checkpoint has independent current and historical source and replacement flags"
)]
struct Checkpoint {
	file_id: String,
	first_line_digest: String,
	offset: u64,
	last_start: u64,
	last_digest: String,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	source_unavailable: bool,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	source_unavailability_observed: bool,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	replacement_pending: bool,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	replacement_observed: bool,
}

impl Checkpoint {
	fn observe_replacement(&mut self) {
		self.replacement_pending = true;
		self.replacement_observed = true;
	}
}

/// What a [`Store`] remembers. Get it with [`Store::state`].
///
/// It contains private journal lines, so do not write it to a log.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
	/// The ID under which the server knows the collector. It is a random UUID until
	/// [`Store::enroll`] sets it.
	pub collector_id: String,
	/// Identifies the stream that the records of this store belong to. It is a random
	/// UUID that is made up with the state directory and never changes.
	pub stream_id: String,
	/// The Frontier ID of the commander that this store is for. [`run_cli`] puts only
	/// their lines into it.
	///
	/// `None` if the collector was never paired, so that every line belongs here, or if
	/// no journal file has named a commander yet.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub commander: Option<String>,
	next_sequence: u64,
	files: BTreeMap<String, Checkpoint>,
	/// The spool: records that the server has not confirmed yet, in the order of their
	/// numbers.
	pub pending: Vec<JournalRecord>,
	/// Companion files that the server has not confirmed yet, by file name. There is at
	/// most one version of each. Only [`run_cli`] reads such files, so otherwise this
	/// stays empty.
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	pub companion_pending: BTreeMap<String, edd_journal_protocol::CompanionSnapshot>,
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	companion_hashes: BTreeMap<String, String>,
	#[serde(default)]
	rejection: Option<RejectionReport>,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	paused: bool,
}

/// One bounded blocked receipt; raw lines remain only in the existing spool.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct RejectionReport {
	id: Uuid,
	received_through: u64,
	processed_through: u64,
	records: Vec<RejectedRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RejectedRecord {
	sequence: u64,
	event_id: String,
	reason: RejectionReason,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RejectionReason {
	SequenceMustStartAtOne,
	InvalidFileId,
	RecordTooLarge,
	IncompleteLine,
	MultipleLines,
	OffsetOverflow,
	DigestMismatch,
	SequenceContentConflict,
	SequenceConflict,
	EventSequenceConflict,
	SequenceGapTooLarge,
	UnrecognizedServerReason,
}
impl RejectionReason {
	fn safe(value: &str) -> Self {
		match value {
			"sequence_must_start_at_one" => Self::SequenceMustStartAtOne,
			"invalid_file_id" => Self::InvalidFileId,
			"record_too_large" => Self::RecordTooLarge,
			"incomplete_line" => Self::IncompleteLine,
			"multiple_lines" => Self::MultipleLines,
			"offset_overflow" => Self::OffsetOverflow,
			"digest_mismatch" => Self::DigestMismatch,
			"sequence_content_conflict" => Self::SequenceContentConflict,
			"sequence_conflict" => Self::SequenceConflict,
			"event_sequence_conflict" => Self::EventSequenceConflict,
			"sequence_gap_too_large" => Self::SequenceGapTooLarge,
			_ => Self::UnrecognizedServerReason,
		}
	}
}

impl Default for State {
	fn default() -> Self {
		Self {
			collector_id: Uuid::new_v4().to_string(),
			stream_id: Uuid::new_v4().to_string(),
			commander: None,
			next_sequence: 1,
			files: BTreeMap::new(),
			pending: Vec::new(),
			companion_pending: BTreeMap::new(),
			companion_hashes: BTreeMap::new(),
			rejection: None,
			paused: false,
		}
	}
}

/// An open state directory of a collector. See the [crate documentation](crate) for how
/// to use it.
///
/// No other `Store` can open the directory until this one is dropped.
///
/// A store can be *paused*, by [`set_paused`](Self::set_paused), or *blocked*, after the
/// server refused a record. In both cases capturing, making a batch and acknowledging a
/// receipt return an error.
pub struct Store {
	directory: PathBuf,
	generation: u64,
	// Diagnostic deduplication only; never a persisted source-progress marker.
	last_unavailable_count: Option<usize>,
	// Advisory lock is released by the OS even after a crash.
	_lock: File,
	state: State,
}

impl std::fmt::Debug for Store {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Store")
			.field("directory", &self.directory)
			.field("generation", &self.generation)
			.finish_non_exhaustive()
	}
}

/// A number with its noun, such as "1 journal line" or "3 journal lines".
fn count(number: usize, noun: &str) -> String {
	let plural = if number == 1 { "" } else { "s" };
	format!("{number} {noun}{plural}")
}

fn digest(bytes: &[u8]) -> String {
	format!("{:x}", Sha256::digest(bytes))
}

fn sync_directory(path: &Path) -> Result<()> {
	#[cfg(unix)]
	File::open(path)?.sync_all()?;
	#[cfg(not(unix))]
	let _ = path;
	Ok(())
}

mod capture;
mod credential;
pub use credential::read_credential_file;
mod delivery;
mod pairing;
mod persistence;
mod recovery;
mod sending;
mod survey;
#[cfg(test)]
use persistence::snapshots;
#[cfg(test)]
mod tests {
	use super::*;

	struct Fixture {
		root: PathBuf,
	}
	impl Fixture {
		fn new() -> Self {
			let root = std::env::temp_dir().join(format!("edd-collector-test-{}", Uuid::new_v4()));
			fs::create_dir_all(root.join("journals")).unwrap();
			Self { root }
		}
		fn journal(&self) -> PathBuf {
			self.root.join("journals/Journal.20260101.01.log")
		}
		fn store(&self) -> Store {
			Store::open(&self.root.join("state")).unwrap()
		}
	}
	impl Drop for Fixture {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.root);
		}
	}
	const CAP: usize = 4 * 1024 * 1024;

	#[test]
	fn credential_regular_file_preserves_byte_limit_and_visible_ascii_validation() {
		let f = Fixture::new();
		let path = f.root.join("credential");
		let maximum = "a".repeat(4096);
		fs::write(&path, &maximum).unwrap();
		assert_eq!(read_credential_file(&path).unwrap(), maximum);
		fs::write(&path, format!(" {}\r\n", "b".repeat(24))).unwrap();
		assert_eq!(read_credential_file(&path).unwrap(), "b".repeat(24));
		for value in [
			String::new(),
			"short".into(),
			"a".repeat(4097),
			format!("{}\u{7f}", "a".repeat(24)),
			format!("{} space", "a".repeat(24)),
		] {
			fs::write(&path, value).unwrap();
			read_credential_file(&path).unwrap_err();
		}
	}

	#[test]
	fn pause_survives_restart_and_preserves_exact_capture_delivery_state() {
		let f = Fixture::new();
		let empty = f.root.join("empty");
		fs::create_dir(&empty).unwrap();
		assert!(Store::open_if_initialized(&empty).unwrap().is_none());
		assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
		let mut empty_store = Store::open(&empty).unwrap();
		let identity = empty_store.state.collector_id.clone();
		empty_store.set_paused(true).unwrap();
		assert!(empty_store.enroll("different-collector").is_err());
		assert_eq!(empty_store.state.collector_id, identity);
		fs::write(f.journal(), b"private\r\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let before = serde_json::to_value(&store.state).unwrap();
		let original = store.next_batch().unwrap().unwrap();
		let report = store.set_paused(true).unwrap();
		assert_eq!(report["records_removed"], 0);
		let generation = store.generation;
		assert_eq!(store.set_paused(true).unwrap()["changed"], false);
		assert_eq!(store.generation, generation);
		store.capture(&f.root.join("missing"), CAP).unwrap_err();
		store.next_batch().unwrap_err();
		assert!(store.enroll("different-collector").is_err());
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: original.batch_id.clone(),
			accepted: original
				.records
				.iter()
				.map(|r| r.event_id.clone())
				.collect(),
			duplicates: vec![],
			rejected: vec![],
			received_through: 1,
			processed_through: 1,
		};
		assert!(store.acknowledge(&original, &receipt).is_err());
		drop(store);
		let mut store = f.store();
		assert!(store.is_paused());
		let mut paused = serde_json::to_value(&store.state).unwrap();
		paused.as_object_mut().unwrap().remove("paused");
		assert_eq!(paused, before);
		store.set_paused(false).unwrap();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
		assert_eq!(
			store.next_batch().unwrap().unwrap().records,
			original.records
		);
		assert_eq!(
			store.next_batch().unwrap().unwrap().stream_id,
			original.stream_id
		);
		// Old snapshots omit the optional flag and retain their serialization.
		let legacy: State = serde_json::from_value(before.clone()).unwrap();
		assert!(!legacy.paused);
		assert_eq!(serde_json::to_value(legacy).unwrap(), before);
	}

	#[test]
	fn last_snapshot_generation_retains_current_and_previous() {
		let fixture = Fixture::new();
		let mut store = fixture.store();
		let previous = store
			.directory
			.join(format!("snapshot-{:020}.json", u64::MAX - 1));
		let current = store
			.directory
			.join(format!("snapshot-{:020}.json", u64::MAX));
		store.generation = u64::MAX - 2;
		store.persist().unwrap();
		store.persist().unwrap();

		assert!(previous.is_file());
		assert!(current.is_file());
		assert_eq!(
			store.persist().unwrap_err().to_string(),
			"snapshot generation exhausted"
		);
	}

	#[cfg(unix)]
	#[test]
	fn failed_pause_publication_rolls_back_memory_and_resume_keeps_rejections() {
		let f = Fixture::new();
		fs::write(f.journal(), b"private\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let before = serde_json::to_value(&store.state).unwrap();
		let collision = store
			.directory
			.join(format!("snapshot-{:020}.json", store.generation + 1));
		fs::write(&collision, b"owned collision").unwrap();
		store.set_paused(true).unwrap_err();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
		assert_eq!(fs::read(&collision).unwrap(), b"owned collision");
		fs::remove_file(collision).unwrap();
		let batch = store.next_batch().unwrap().unwrap();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: vec![],
			duplicates: vec![],
			rejected: vec![edd_journal_protocol::RecordRejection {
				event_id: batch.records[0].event_id.clone(),
				reason: "sequence_conflict".into(),
			}],
			received_through: 0,
			processed_through: 0,
		};
		assert!(store.acknowledge(&batch, &receipt).is_err());
		let rejection = store.status()["rejection"].clone();
		store.set_paused(true).unwrap();
		drop(store);
		let mut store = f.store();
		store.set_paused(false).unwrap();
		assert_eq!(store.status()["rejection"], rejection);
		store.next_batch().unwrap_err();
		store.set_paused(true).unwrap();
		let id = rejection["id"].as_str().unwrap().parse().unwrap();
		store.retry_rejections(id).unwrap();
		assert!(store.is_paused());
		store.next_batch().unwrap_err();
	}

	#[test]
	fn failed_enrollment_keeps_the_previous_collector_id() {
		let f = Fixture::new();
		let mut store = f.store();
		let before = store.state.collector_id.clone();
		let generation = std::mem::replace(&mut store.generation, u64::MAX);
		assert!(store.enroll("fixture").is_err());
		assert_eq!(store.state.collector_id, before);
		// Another try has to fail as well while nothing can be stored.
		assert!(store.enroll("fixture").is_err());
		store.generation = generation;
		store.enroll("fixture").unwrap();
		drop(store);
		assert_eq!(f.store().state.collector_id, "fixture");
	}

	#[test]
	fn source_absence_is_durable_without_capture_and_reappearance_keeps_history_caveat() {
		let f = Fixture::new();
		fs::write(f.journal(), b"first\nsecond\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let original = serde_json::to_value(&store.state.pending).unwrap();
		fs::remove_file(f.journal()).unwrap();
		let generation = store.generation;
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		assert_eq!(store.generation, generation + 1);
		let health = store.status()["source_health"].clone();
		assert_eq!(health["unavailable_checkpoint_files"], 1);
		assert_eq!(health["checkpoint_files_with_unavailability_observed"], 1);
		// Repeated observations do not write new snapshots.
		store.capture(&f.root.join("journals"), CAP).unwrap();
		assert_eq!(store.generation, generation + 1);
		drop(store);
		let mut store = f.store();
		assert_eq!(store.status()["source_health"], health);
		assert_eq!(
			serde_json::to_value(&store.state.pending).unwrap(),
			original
		);
		// Captured input is still deliverable while its source is absent.
		let batch = store.next_batch().unwrap().unwrap();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: batch.records.iter().map(|r| r.event_id.clone()).collect(),
			duplicates: vec![],
			rejected: vec![],
			received_through: 2,
			processed_through: 2,
		};
		store.acknowledge(&batch, &receipt).unwrap();
		fs::write(f.journal(), b"first\nsecond\n").unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		assert_eq!(store.state.pending, [] as [JournalRecord; 0]);
		assert_eq!(store.state.next_sequence, 3);
		drop(store);
		let mut store = f.store();
		assert_eq!(
			store.status()["source_health"]["unavailable_checkpoint_files"],
			0
		);
		assert_eq!(
			store.status()["source_health"]["checkpoint_files_with_unavailability_observed"],
			1
		);
		// Replacement cannot erase the earlier observation.
		fs::write(f.journal(), b"replacement\n").unwrap();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		assert_eq!(
			store.status()["source_health"]["checkpoint_files_with_unavailability_observed"],
			1
		);
	}

	#[test]
	fn legacy_checkpoint_decodes_with_unknown_source_history_and_no_new_fields() {
		let legacy = serde_json::json!({
			"file_id":"legacy", "first_line_digest":"first", "offset":10,
			"last_start":0, "last_digest":"last"
		});
		let checkpoint: Checkpoint = serde_json::from_value(legacy.clone()).unwrap();
		assert!(!checkpoint.source_unavailable);
		assert!(!checkpoint.source_unavailability_observed);
		assert_eq!(serde_json::to_value(checkpoint).unwrap(), legacy);
	}

	#[test]
	fn source_observation_rolls_back_when_snapshot_cannot_commit() {
		let f = Fixture::new();
		fs::write(f.journal(), b"first\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let before = serde_json::to_value(&store.state).unwrap();
		fs::remove_file(f.journal()).unwrap();
		store.generation = u64::MAX;
		store.capture(&f.root.join("journals"), CAP).unwrap_err();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
		drop(store);
		let store = f.store();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
	}

	#[test]
	fn observed_empty_rewrite_survives_restart_and_regrowth_with_same_boundary_lines() {
		let f = Fixture::new();
		fs::write(f.journal(), b"header\nold\nlast\n").unwrap();
		let mut store = f.store();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 3);
		let original = store.state.pending.clone();
		let checkpoint = store.state.files.values().next().unwrap().clone();
		fs::write(f.journal(), b"").unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		assert_eq!(
			store.status()["source_health"]["replacement_pending_checkpoint_files"],
			1
		);
		assert_eq!(
			store.state.files.values().next().unwrap().file_id,
			checkpoint.file_id
		);
		assert_eq!(
			store.state.files.values().next().unwrap().offset,
			checkpoint.offset
		);
		drop(store);
		// Both boundary lines and length are unchanged after regrowth. Only the
		// durably observed truncation distinguishes this generation.
		fs::write(f.journal(), b"header\nnew\nlast\n").unwrap();
		let mut store = f.store();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 3);
		assert_eq!(&store.state.pending[..3], original.as_slice());
		let replacement = &store.state.pending[3..];
		assert!(replacement.iter().all(|r| r.file_id != checkpoint.file_id));
		assert_eq!(replacement[0].byte_offset, 0);
		assert_eq!(replacement[0].sequence, 4);
		assert_eq!(replacement[1].raw_line, "new\n");
		assert_eq!(
			store.status()["source_health"]["replacement_pending_checkpoint_files"],
			0
		);
		assert_eq!(
			store.status()["source_health"]["checkpoint_files_with_replacement_observed"],
			1
		);
		drop(store);
		let mut store = f.store();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		assert_eq!(store.state.pending.len(), 6);
	}

	#[test]
	fn partial_rewrite_waits_for_complete_first_line_without_forgetting_truncation() {
		let f = Fixture::new();
		fs::write(f.journal(), b"header\nold\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let original = store.state.pending.clone();
		fs::write(f.journal(), b"head").unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		drop(store);
		let mut store = f.store();
		assert_eq!(
			store.status()["source_health"]["replacement_pending_checkpoint_files"],
			1
		);
		assert_eq!(store.state.pending, original);
		fs::write(f.journal(), b"header\nnew\n").unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 2);
		assert_ne!(store.state.pending[2].file_id, original[0].file_id);
		assert_eq!(store.state.pending[3].sequence, 4);
	}

	#[test]
	fn full_spool_preserves_old_cursor_and_pending_replacement_until_capture_can_commit() {
		let f = Fixture::new();
		let line = format!("{}\n", "x".repeat(700 * 1024));
		fs::write(f.journal(), line.repeat(3)).unwrap();
		let mut store = f.store();
		let cap = 2 * 1024 * 1024;
		assert_eq!(store.capture(&f.root.join("journals"), cap).unwrap(), 2);
		let original = store.state.pending.clone();
		let old_cp = store.state.files.values().next().unwrap().clone();
		fs::write(f.journal(), b"").unwrap();
		store.capture(&f.root.join("journals"), cap).unwrap();
		fs::write(f.journal(), &line).unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), cap).unwrap(), 0);
		assert_eq!(store.state.pending, original);
		let cp = store.state.files.values().next().unwrap();
		assert_eq!(cp.offset, old_cp.offset);
		assert_eq!(cp.file_id, old_cp.file_id);
		assert!(cp.replacement_pending);
		drop(store);
		let mut store = f.store();
		let batch = store.next_batch().unwrap().unwrap();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: batch.records.iter().map(|r| r.event_id.clone()).collect(),
			duplicates: vec![],
			rejected: vec![],
			received_through: 2,
			processed_through: 2,
		};
		store.acknowledge(&batch, &receipt).unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), cap).unwrap(), 1);
		assert_eq!(store.state.pending[0].sequence, 3);
		assert_eq!(store.state.pending[0].byte_offset, 0);
		assert_ne!(store.state.pending[0].file_id, old_cp.file_id);
		assert!(
			!store
				.state
				.files
				.values()
				.next()
				.unwrap()
				.replacement_pending
		);
	}

	#[test]
	fn nonregular_journal_refusal_preserves_preceding_captured_records_across_restart() {
		let f = Fixture::new();
		fs::write(f.journal(), b"opaque\r\n").unwrap();
		fs::create_dir(f.root.join("journals/Journal.z.log")).unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap_err();
		assert_eq!(store.state.pending.len(), 1);
		assert_eq!(store.state.pending[0].raw_line, "opaque\r\n");
		assert_eq!(store.state.next_sequence, 2);
		let before = serde_json::to_value(&store.state).unwrap();
		drop(store);
		let mut store = f.store();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
		store.capture(&f.root.join("journals"), CAP).unwrap_err();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
	}

	#[cfg(unix)]
	#[test]
	fn symlink_and_fifo_journal_sources_are_refused_without_reading_or_blocking() {
		use std::{
			ffi::CString,
			os::unix::{ffi::OsStrExt, fs::symlink},
			sync::mpsc,
			time::Duration,
		};
		let f = Fixture::new();
		let target = f.root.join("private.txt");
		fs::write(&target, b"private content\n").unwrap();
		symlink(&target, f.journal()).unwrap();
		let mut store = f.store();
		let before = serde_json::to_value(&store.state).unwrap();
		store.capture(&f.root.join("journals"), CAP).unwrap_err();
		assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
		fs::remove_file(f.journal()).unwrap();
		let name = CString::new(f.journal().as_os_str().as_bytes()).unwrap();
		// SAFETY: name is a live NUL-terminated path inside the owned fixture.
		assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
		let directory = f.root.join("journals");
		let (sender, receiver) = mpsc::channel();
		let worker = std::thread::spawn(move || {
			let result = store.capture(&directory, CAP);
			sender
				.send((result.is_err(), serde_json::to_value(&store.state).unwrap()))
				.unwrap();
		});
		let (refused, after) = receiver
			.recv_timeout(Duration::from_secs(2))
			.expect("collector blocked opening a FIFO journal");
		worker.join().unwrap();
		assert!(refused);
		assert_eq!(after, before);
		assert_eq!(fs::read(target).unwrap(), b"private content\n");
	}

	#[test]
	fn backfill_yields_to_delivery_and_resumes_without_recapturing() {
		let f = Fixture::new();
		let lines = "{}\n".repeat(MAX_BATCH_RECORDS + 3);
		fs::write(f.journal(), lines).unwrap();
		let mut store = f.store();
		store.enroll("test").unwrap();
		let generation_before = store.generation;
		assert_eq!(
			store.capture(&f.root.join("journals"), CAP).unwrap(),
			MAX_BATCH_RECORDS
		);
		assert_eq!(
			store.generation,
			generation_before + 1,
			"one durable snapshot per burst"
		);
		let batch = store.next_batch().unwrap().unwrap();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: batch.records.iter().map(|r| r.event_id.clone()).collect(),
			duplicates: vec![],
			rejected: vec![],
			received_through: MAX_BATCH_RECORDS as u64,
			processed_through: MAX_BATCH_RECORDS as u64,
		};
		store.acknowledge(&batch, &receipt).unwrap();
		drop(store);
		let mut store = f.store();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 3);
		assert_eq!(
			store.state.pending[0].sequence,
			MAX_BATCH_RECORDS as u64 + 1
		);
		assert_eq!(
			store.state.pending[0].byte_offset,
			(MAX_BATCH_RECORDS * 3) as u64
		);
	}

	#[test]
	fn partial_lines_unknown_events_and_crlf_are_preserved_across_restart() {
		let f = Fixture::new();
		let first = "{\"event\":\"FutureEvent\",\"id\":18446744073709551615}\r\n";
		fs::write(f.journal(), format!("{first}{{\"unfinished\":")).unwrap();
		let mut store = f.store();
		store.enroll("test").unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 1);
		assert_eq!(store.state.pending[0].raw_line, first);
		let stream = store.state.stream_id.clone();
		drop(store);
		let mut store = f.store();
		assert_eq!(store.state.stream_id, stream);
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		OpenOptions::new()
			.append(true)
			.open(f.journal())
			.unwrap()
			.write_all(b"true}\n")
			.unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 1);
		assert_eq!(store.state.pending[1].sequence, 2);
		assert_eq!(store.state.pending[1].raw_line, "{\"unfinished\":true}\n");
	}

	#[test]
	fn only_acknowledged_ids_leave_the_durable_spool() {
		let f = Fixture::new();
		fs::write(f.journal(), "first\nsecond\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let batch = store.next_batch().unwrap().unwrap();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: vec![batch.records[0].event_id.clone()],
			duplicates: vec![],
			rejected: vec![],
			received_through: 1,
			processed_through: 1,
		};
		store.acknowledge(&batch, &receipt).unwrap();
		drop(store);
		let mut store = f.store();
		assert_eq!(store.state.pending.len(), 1);
		assert_eq!(store.state.pending[0].raw_line, "second\n");
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 0);
		let batch = store.next_batch().unwrap().unwrap();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: vec![],
			duplicates: vec![batch.records[0].event_id.clone()],
			rejected: vec![],
			received_through: 2,
			processed_through: 2,
		};
		store.acknowledge(&batch, &receipt).unwrap();
		assert_eq!(store.state.pending, [] as [JournalRecord; 0]);
	}

	#[test]
	fn replacement_keeps_unacknowledged_records_and_changes_file_generation() {
		let f = Fixture::new();
		fs::write(f.journal(), "header\nold\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let id = store.state.pending[0].file_id.clone();
		fs::write(f.journal(), "header\nnew\n").unwrap();
		assert_eq!(store.capture(&f.root.join("journals"), CAP).unwrap(), 2);
		assert_eq!(store.state.pending.len(), 4);
		assert_ne!(store.state.pending[2].file_id, id);
		assert_eq!(store.state.pending[3].sequence, 4);
	}

	#[test]
	fn batch_wire_limit_counts_json_escaping_and_unknown_receipts_do_not_delete() {
		let f = Fixture::new();
		let mut store = f.store();
		for sequence in 1..=8 {
			let raw_line = "\"".repeat(500_000) + "\n";
			store.state.pending.push(JournalRecord {
				sequence,
				file_id: "file".into(),
				byte_offset: sequence,
				event_id: event_id("file", sequence, &raw_line),
				raw_line,
			});
		}
		let batch = store.next_batch().unwrap().unwrap();
		assert!(batch.records.len() < 8);
		assert!(serde_json::to_vec(&batch).unwrap().len() <= MAX_BATCH_BYTES);
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: vec!["not-sent".into()],
			duplicates: vec![],
			rejected: vec![],
			received_through: 100,
			processed_through: 100,
		};
		assert!(store.acknowledge(&batch, &receipt).is_err());
		assert_eq!(store.state.pending.len(), 8);
	}

	#[test]
	fn oversized_lines_fail_without_advancing_or_losing_pending_records() {
		let f = Fixture::new();
		let mut bytes = b"header\n".to_vec();
		bytes.extend(vec![b'x'; MAX_RECORD_BYTES + 1]);
		bytes.push(b'\n');
		fs::write(f.journal(), bytes).unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap_err();
		assert_eq!(store.state.pending.len(), 1);
		assert_eq!(store.state.pending[0].raw_line, "header\n");
		drop(store);
		let store = f.store();
		assert_eq!(store.state.pending.len(), 1);
		assert_eq!(store.state.next_sequence, 2);
	}

	#[test]
	fn simultaneous_collectors_cannot_share_state() {
		let f = Fixture::new();
		let _store = f.store();
		Store::open(&f.root.join("state")).unwrap_err();
	}

	#[cfg(unix)]
	#[test]
	fn immutable_snapshot_publication_preserves_an_existing_target() {
		let f = Fixture::new();
		let mut store = f.store();
		let before = store.generation;
		let target = f
			.root
			.join("state")
			.join(format!("snapshot-{:020}.json", before + 1));
		fs::write(&target, b"existing target must survive").unwrap();
		assert!(store.persist().is_err());
		assert_eq!(fs::read(target).unwrap(), b"existing target must survive");
		assert_eq!(store.generation, before);
	}

	#[test]
	fn all_rejected_receipt_is_durable_bounded_redacted_and_requires_exact_retry() {
		let f = Fixture::new();
		let raw = "PRIVATE_RAW_LINE\n";
		fs::write(f.journal(), raw).unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let batch = store.next_batch().unwrap().unwrap();
		let original = store.state.pending.clone();
		let receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: vec![],
			duplicates: vec![],
			rejected: vec![edd_journal_protocol::RecordRejection {
				event_id: batch.records[0].event_id.clone(),
				reason: "SECRET_SERVER_BODY\n\u{1b}[2J".into(),
			}],
			received_through: 0,
			processed_through: 0,
		};
		assert!(store.acknowledge(&batch, &receipt).is_err());
		let status = store.status();
		assert_eq!(status["blocked"], true);
		assert_eq!(
			status["rejection"]["records"][0]["reason"],
			"unrecognized_server_reason"
		);
		let text = status.to_string();
		assert!(!text.contains("PRIVATE_RAW_LINE"));
		assert!(!text.contains("SECRET_SERVER_BODY"));
		let id: Uuid = status["rejection"]["id"].as_str().unwrap().parse().unwrap();
		store.next_batch().unwrap_err();
		store.capture(&f.root.join("journals"), CAP).unwrap_err();
		store.retry_rejections(Uuid::new_v4()).unwrap_err();
		drop(store);
		let mut store = f.store();
		assert_eq!(store.state.pending, original);
		assert_eq!(store.status()["rejection"]["id"], id.to_string());
		store.retry_rejections(id).unwrap();
		assert_eq!(store.state.pending, original);
		assert_eq!(store.next_batch().unwrap().unwrap().records, original);
		drop(store);
		assert_eq!(f.store().status()["blocked"], false);
	}

	#[test]
	fn malformed_rejection_does_not_acknowledge_or_rewrite_retained_state() {
		let f = Fixture::new();
		fs::write(f.journal(), "one\ntwo\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let batch = store.next_batch().unwrap().unwrap();
		let generation = store.generation;
		let original = store.state.pending.clone();
		let rejected = edd_journal_protocol::RecordRejection {
			event_id: batch.records[1].event_id.clone(),
			reason: "sequence_conflict".into(),
		};
		let mut receipt = BatchReceipt {
			schema_version: SCHEMA_VERSION,
			batch_id: batch.batch_id.clone(),
			accepted: vec![batch.records[0].event_id.clone()],
			duplicates: vec![],
			rejected: vec![rejected.clone(), rejected],
			received_through: 1,
			processed_through: 1,
		};
		assert!(store.acknowledge(&batch, &receipt).is_err());
		assert_eq!(store.generation, generation);
		assert_eq!(store.state.pending, original);
		receipt.rejected.pop();
		receipt.rejected[0].event_id = "not-sent".into();
		assert!(store.acknowledge(&batch, &receipt).is_err());
		assert_eq!(store.generation, generation);
		assert_eq!(store.state.pending, original);
		assert_eq!(store.status()["blocked"], false);
	}

	#[test]
	fn owned_snapshot_cleanup_preserves_unrelated_files_and_new_state_is_private() {
		let f = Fixture::new();
		Store::open_existing(&f.root.join("missing")).unwrap_err();
		assert!(!f.root.join("missing").exists());
		let mut store = f.store();
		let state = f.root.join("state");
		fs::write(state.join("user-notes.tmp"), "keep").unwrap();
		let abandoned = state.join(format!("snapshot-{:020}-{}.tmp", 999, Uuid::new_v4()));
		fs::write(&abandoned, "partial").unwrap();
		store.persist().unwrap();
		assert_eq!(
			fs::read_to_string(state.join("user-notes.tmp")).unwrap(),
			"keep"
		);
		assert!(!abandoned.exists());
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			assert_eq!(
				fs::metadata(&state).unwrap().permissions().mode() & 0o077,
				0
			);
			assert_eq!(
				fs::metadata(state.join("collector.lock"))
					.unwrap()
					.permissions()
					.mode()
					& 0o077,
				0
			);
			for (_, path) in snapshots(&state).unwrap() {
				assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
			}
		}
	}

	#[test]
	fn oversized_latest_snapshot_refuses_before_decode_without_falling_back() {
		let f = Fixture::new();
		let store = f.store();
		let path = f
			.root
			.join("state")
			.join(format!("snapshot-{:020}.json", store.generation + 1));
		let file = OpenOptions::new()
			.create_new(true)
			.write(true)
			.open(&path)
			.unwrap();
		// A sparse owned file tests the real production bound without allocating
		// or writing a huge payload. Older valid state must not be substituted.
		file.set_len(MAX_SNAPSHOT_BYTES as u64 + 1).unwrap();
		drop(file);
		drop(store);
		let Err(error) = Store::open(&f.root.join("state")) else {
			panic!("oversized latest snapshot accepted");
		};
		assert!(
			error
				.to_string()
				.contains("exceeds bounded regular-file input")
		);
		assert_eq!(
			fs::metadata(path).unwrap().len(),
			MAX_SNAPSHOT_BYTES as u64 + 1
		);
	}

	#[test]
	fn snapshot_size_checks_count_escaping_and_stop_encoded_output_at_the_bound() {
		let f = Fixture::new();
		fs::write(f.journal(), "\"".repeat(4096) + "\n").unwrap();
		let mut store = f.store();
		store.capture(&f.root.join("journals"), CAP).unwrap();
		let encoded = serde_json::to_vec(&store.state).unwrap();
		assert!(state_fits(&store.state, encoded.len()).unwrap());
		assert!(!state_fits(&store.state, encoded.len() - 1).unwrap());
		let mut bytes = Vec::new();
		let mut writer = LimitedWriter {
			inner: &mut bytes,
			remaining: 128,
			exceeded: false,
		};
		assert!(serde_json::to_writer(&mut writer, &store.state).is_err());
		assert!(writer.exceeded);
		assert!(bytes.len() <= 128);
		assert_eq!(store.state.pending[0].raw_line, "\"".repeat(4096) + "\n");
		store
			.capture(&f.root.join("journals"), MAX_SPOOL_BYTES + 1)
			.unwrap_err();
	}
}

mod cli;
pub use cli::run_cli;

mod admin;
pub use admin::run_admin;
