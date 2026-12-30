//! SQL-free prepared extract format, finite IO and immutable inspection.
//! Admission, registration, public privacy, identity and tier projection stay
//! with their owning components. Callbacks are generic cooperative checks.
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

pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_RECORD_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PREPARED_BYTES: u64 = 64 * 1024 * 1024;
pub fn sha256_hex(bytes: impl AsRef<[u8]>) -> String {
	format!("{:x}", Sha256::digest(bytes))
}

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
	#[must_use]
	pub fn bytes(&self) -> &[u8] {
		&self.bytes
	}
	#[must_use]
	pub fn value(&self) -> &Value {
		&self.value
	}
	#[must_use]
	pub fn sha256(&self) -> &str {
		&self.sha256
	}
	#[must_use]
	pub fn into_value(self) -> Value {
		self.value
	}
}
/// Reads the manifest of a prepared source.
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

#[derive(Debug)]
pub struct StreamDigest {
	pub bytes: u64,
	pub sha256: String,
}
impl<R: Read> JsonlReader<R, fn() -> Result<()>> {
	/// Creates a reader with a limit for each record, and one for all if given.
	///
	/// # Errors
	///
	/// Returns an error if the record byte limit is invalid.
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
	/// # Errors
	///
	/// Returns an error if the record byte limit is invalid.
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
	/// Reads the next record, or `None` at the end.
	///
	/// # Errors
	///
	/// Returns an error if a record cannot be read, exceeds a byte budget, or is refused by the
	/// check callback.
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
	pub fn bytes(&self) -> u64 {
		self.bytes
	}
	/// Returns the size and the checksum of the stream, once it was read to its end.
	///
	/// # Errors
	///
	/// Returns an error if the stream was not read to its end, or an earlier read failed.
	pub fn finish(self) -> Result<StreamDigest> {
		ensure!(self.eof && !self.failed, "prepared stream EOF not verified");
		Ok(StreamDigest {
			bytes: self.bytes,
			sha256: format!("{:x}", self.hash.finalize()),
		})
	}
}
/// Exact existing producer encoding; each producer retains its own admission
/// and output limits before committing the returned bounded record.
///
/// # Errors
///
/// Returns an error if the value cannot be serialized.
pub fn encode_record(value: &impl Serialize) -> Result<Vec<u8>> {
	let mut bytes = serde_json::to_vec(value)?;
	bytes.push(b'\n');
	Ok(bytes)
}
/// Encodes a manifest as its file has it.
///
/// # Errors
///
/// Returns an error if the manifest cannot be serialized.
pub fn encode_manifest(value: &Value) -> Result<Vec<u8>> {
	let mut bytes = serde_json::to_vec_pretty(value)?;
	bytes.push(b'\n');
	Ok(bytes)
}
