//! The file format of prepared sources: small, checked extracts of public galaxy data.
//!
//! A *prepared source* (or *extract*) is a directory with facts about star systems from one
//! public provider, Spansh or EDSM. `edd-importer` writes it, with one normalized record per
//! system. `edd-ingestion` registers it, and has its facts merged into the material catalog,
//! the database schema `edda_catalog`. This crate is what the two sides share. It reads, checks
//! and encodes the files, and needs no database.
//!
//! An extract for the queue of `edd-ingestion` has 1 to 64 systems, each with an address, and
//! [`PreparedSource::inspect`] refuses any other. `eddington import` can write extracts that do
//! not fit. Those can only be imported directly, for example with `eddington catalog load`.
//!
//! A prepared source has nothing to do with the schema `galaxy`, the other store of public
//! facts. The documentation of the program `eddington` explains both.
//!
//! # The files
//!
//! | File | Content |
//! | --- | --- |
//! | `manifest.json` | One JSON object about the extract, up to [`MAX_MANIFEST_BYTES`]: for example its provider, the SHA-256 of the provider's file and of `systems.jsonl`, and how many systems and bodies it has |
//! | `systems.jsonl` | One [`RegionalSystem`](edd_domain::RegionalSystem) as JSON per line, together up to [`MAX_PREPARED_BYTES`] |
//! | `quarantine.jsonl` | Only if the producer left out faulty records: one [`QuarantineRecord`] per line, which says where the record was, but not what it had |
//!
//! The `format_version` of the manifest is 1, 2 or 3. Formats 1 and 2 promise that every
//! record of the provider's file could be read (`source_scan_complete`). Format 3 is for a
//! Spansh dump with quarantined records.
//!
//! # Reading
//!
//! - [`PreparedSource::inspect`] reads and checks the whole directory. Its result says which
//!   systems and tiers of detail the source can supply. Start here.
//! - [`read_manifest`], [`normalizer_revision`], [`projection_families`] and
//!   [`manifest_quarantine`] answer single questions from the manifest alone.
//! - [`JsonlReader`] reads JSON lines with a limit on their size, and computes their
//!   checksum.
//!
//! The files are not locked, and nothing here copies them. A caller that uses them later has
//! to check them again, for example by inspecting the directory and comparing
//! [`PreparedSource::id`].
//!
//! Functions with a `check` parameter are for programs with a deadline or a way to cancel.
//! They call it around each read, and an error from it stops them. It can't interrupt a read
//! that hangs.
//!
//! # Writing
//!
//! Only `edd-importer` writes extracts, so the fields of the manifest are not described here.
//! [`encode_record`] and [`encode_manifest`] give it the exact bytes of a line and of the
//! manifest. It enforces the limits of the format itself.
//!
//! ```
//! use edd_prepared_source::{JsonlReader, encode_record, sha256_hex};
//! use serde_json::json;
//!
//! let mut file = encode_record(&json!({"name": "A"}))?;
//! file.extend(encode_record(&json!({"name": "B"}))?);
//!
//! // At most 1,000 bytes per line, and 4,000 for all of them.
//! let mut reader = JsonlReader::new(file.as_slice(), 1_000, Some(4_000))?;
//! let mut records = 0;
//! while let Some(_line) = reader.read_record()? {
//!     records += 1;
//! }
//! let digest = reader.finish()?;
//! assert_eq!(records, 2);
//! assert_eq!(digest.sha256, sha256_hex(&file));
//! # anyhow::Ok(())
//! ```
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
	fs::File,
	io::{BufRead, BufReader, Read},
	path::Path,
};
mod inspect;
pub use inspect::{PreparedSource, Scope};
mod manifest;
pub use manifest::{ProjectionFamily, normalizer_revision, projection_families};
mod quarantine;
pub use quarantine::{
	MAX_QUARANTINE_BYTES, MAX_QUARANTINE_RECORDS, QuarantineReason, QuarantineRecord,
	QuarantineSummary, manifest_quarantine, verify_quarantine,
};

/// The size limit of `manifest.json` in bytes: 1 MiB.
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// The size limit of one line in `systems.jsonl` in bytes, with its line feed: 32 MiB.
///
/// It is also the highest `record_limit` that a [`JsonlReader`] accepts.
pub const MAX_RECORD_BYTES: usize = 32 * 1024 * 1024;
/// The size limit of the whole `systems.jsonl` in bytes: 64 MiB.
pub const MAX_PREPARED_BYTES: u64 = 64 * 1024 * 1024;
/// Returns the SHA-256 of some bytes as 64 lowercase hexadecimal digits.
pub fn sha256_hex(bytes: impl AsRef<[u8]>) -> String {
	format!("{:x}", Sha256::digest(bytes))
}

/// The manifest of an extract: its bytes, its JSON and its checksum.
///
/// [`read_manifest`] makes it. It has valid JSON, but nothing else about it is checked. Its
/// `Debug` output shows only the checksum.
pub struct ManifestDocument {
	bytes: Vec<u8>,
	value: Value,
	sha256: String,
}

impl std::fmt::Debug for ManifestDocument {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ManifestDocument")
			.field("sha256", &self.sha256)
			.finish_non_exhaustive()
	}
}

impl ManifestDocument {
	/// The bytes of `manifest.json` as they were read.
	#[must_use]
	pub fn bytes(&self) -> &[u8] {
		&self.bytes
	}
	/// The manifest as JSON.
	#[must_use]
	pub fn value(&self) -> &Value {
		&self.value
	}
	/// The SHA-256 of [`bytes`](Self::bytes) in lowercase hexadecimal.
	///
	/// Another layout of the same JSON has another checksum.
	#[must_use]
	pub fn sha256(&self) -> &str {
		&self.sha256
	}
	/// Takes the JSON and drops the bytes and the checksum.
	#[must_use]
	pub fn into_value(self) -> Value {
		self.value
	}
}
/// Reads `manifest.json` in the directory of an extract.
///
/// The JSON is parsed, but its fields aren't checked. [`PreparedSource::inspect`] does that.
///
/// # Errors
///
/// Returns an error if the manifest is unreadable, too large, or invalid JSON.
pub fn read_manifest(directory: &Path) -> Result<ManifestDocument> {
	read_manifest_with_check(directory, &|| Ok(()))
}
/// Like [`read_manifest`], with a check that can stop it.
///
/// # Errors
///
/// Returns an error if the manifest is unreadable, too large, or invalid JSON, or the check
/// callback fails.
pub fn read_manifest_with_check(
	directory: &Path,
	check: &impl Fn() -> Result<()>,
) -> Result<ManifestDocument> {
	check()?;
	let mut bytes = Vec::new();
	Checked {
		inner: File::open(directory.join("manifest.json"))?,
		check,
	}
	.take(MAX_MANIFEST_BYTES as u64 + 1)
	.read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= MAX_MANIFEST_BYTES,
		"prepared manifest exceeds byte limit"
	);
	let value = serde_json::from_slice(&bytes)?;
	let sha256 = sha256_hex(&bytes);
	check()?;
	Ok(ManifestDocument {
		bytes,
		value,
		sha256,
	})
}
struct Checked<R, F> {
	inner: R,
	check: F,
}
impl<R: Read, F: Fn() -> Result<()>> Read for Checked<R, F> {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		(self.check)().map_err(std::io::Error::other)?;
		let count = self.inner.read(buf)?;
		(self.check)().map_err(std::io::Error::other)?;
		Ok(count)
	}
}
#[expect(
	clippy::unnecessary_wraps,
	reason = "The no-op check shares the fallible callback type used by JsonlReader"
)]
fn ready() -> Result<()> {
	Ok(())
}
/// Reads JSON lines from an untrusted file with size limits, and computes their SHA-256.
///
/// It returns the lines as bytes and does not parse them. Call
/// [`read_record`](Self::read_record) until it returns `None`, and then
/// [`finish`](Self::finish) for the size and the checksum. Records that were returned before
/// an error are not covered by any checksum, so don't keep them without `finish`.
pub struct JsonlReader<R, F = fn() -> Result<()>> {
	reader: BufReader<Checked<R, F>>,
	record_limit: usize,
	total_limit: Option<u64>,
	bytes: u64,
	hash: Sha256,
	eof: bool,
	failed: bool,
}

impl<R, F> std::fmt::Debug for JsonlReader<R, F> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("JsonlReader")
			.field("bytes", &self.bytes)
			.field("eof", &self.eof)
			.field("failed", &self.failed)
			.finish_non_exhaustive()
	}
}

/// What a [`JsonlReader`] measured over a file that it read to its end.
#[derive(Debug)]
pub struct StreamDigest {
	/// The size of all lines in bytes, with their line feeds.
	pub bytes: u64,
	/// The SHA-256 of the same bytes in lowercase hexadecimal.
	pub sha256: String,
}
impl<R: Read> JsonlReader<R, fn() -> Result<()>> {
	/// Creates a reader that limits the size of the lines.
	///
	/// `record_limit` is the most bytes of one line with its line feed, and `total_limit` the
	/// most of all lines together. Without a `total_limit` the size of the file is not
	/// limited.
	///
	/// # Errors
	///
	/// Returns an error if `record_limit` is 0 or more than [`MAX_RECORD_BYTES`], or
	/// `total_limit` is 0.
	pub fn new(input: R, record_limit: usize, total_limit: Option<u64>) -> Result<Self> {
		Self::with_check(
			input,
			record_limit,
			total_limit,
			ready as fn() -> Result<()>,
		)
	}
}
impl<R: Read, F: Fn() -> Result<()>> JsonlReader<R, F> {
	/// Like [`new`](JsonlReader::new), with a check that can stop the reader.
	///
	/// The reader calls `check` before each record, and before and after each read from
	/// `input`.
	///
	/// # Errors
	///
	/// Returns an error for the same limits as [`new`](JsonlReader::new).
	pub fn with_check(
		input: R,
		record_limit: usize,
		total_limit: Option<u64>,
		check: F,
	) -> Result<Self> {
		ensure!(
			record_limit > 0 && record_limit <= MAX_RECORD_BYTES && total_limit != Some(0),
			"finite prepared record limits required"
		);
		Ok(Self {
			reader: BufReader::new(Checked {
				inner: input,
				check,
			}),
			record_limit,
			total_limit,
			bytes: 0,
			hash: Sha256::new(),
			eof: false,
			failed: false,
		})
	}
	/// Reads the next line with its line feed, or returns `None` at the end of the file.
	///
	/// # Errors
	///
	/// Returns an error if the line or the file is over its limit, the last line has no line
	/// feed, `input` can't be read, or the check fails. After an error the reader can't go
	/// on, and each further call fails too.
	pub fn read_record(&mut self) -> Result<Option<Vec<u8>>> {
		ensure!(!self.failed, "prepared stream previously failed");
		self.eof = false;
		let result = self.read_one();
		if result.is_err() {
			self.failed = true;
		}
		result
	}
	fn read_one(&mut self) -> Result<Option<Vec<u8>>> {
		(self.reader.get_ref().check)()?;
		let mut line = Vec::new();
		(&mut self.reader)
			.take(self.record_limit as u64 + 1)
			.read_until(b'\n', &mut line)?;
		if line.is_empty() {
			self.eof = true;
			return Ok(None);
		}
		self.bytes = self
			.bytes
			.checked_add(line.len() as u64)
			.context("prepared byte count overflow")?;
		ensure!(
			line.len() <= self.record_limit
				&& line.ends_with(b"\n")
				&& self.total_limit.is_none_or(|limit| self.bytes <= limit),
			"prepared stream exceeds byte/record bound or is truncated"
		);
		self.hash.update(&line);
		Ok(Some(line))
	}
	/// How many bytes the reader has taken in so far, as whole lines with their line feeds.
	pub fn bytes(&self) -> u64 {
		self.bytes
	}
	/// Returns the size and the checksum of the file, once it was read to its end.
	///
	/// # Errors
	///
	/// Returns an error unless the last call of [`read_record`](Self::read_record) returned
	/// `None`.
	pub fn finish(self) -> Result<StreamDigest> {
		ensure!(self.eof && !self.failed, "prepared stream EOF not verified");
		Ok(StreamDigest {
			bytes: self.bytes,
			sha256: format!("{:x}", self.hash.finalize()),
		})
	}
}
/// Encodes one line of a JSON-lines file: compact JSON and a line feed.
///
/// It checks no limits.
///
/// # Errors
///
/// Returns an error if the value cannot be serialized.
pub fn encode_record(value: &impl Serialize) -> Result<Vec<u8>> {
	let mut bytes = serde_json::to_vec(value)?;
	bytes.push(b'\n');
	Ok(bytes)
}
/// Encodes a manifest as `manifest.json` has it: indented JSON and a line feed.
///
/// It checks neither the fields nor the size.
///
/// # Errors
///
/// Returns an error if the manifest cannot be serialized.
pub fn encode_manifest(value: &Value) -> Result<Vec<u8>> {
	let mut bytes = serde_json::to_vec_pretty(value)?;
	bytes.push(b'\n');
	Ok(bytes)
}
