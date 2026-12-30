//! The records that a producer left out of an extract, and why.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
	fs::{File, Metadata, OpenOptions},
	io::{Cursor, Read},
	path::Path,
};
/// The most records that one extract may leave out: 1,024.
pub const MAX_QUARANTINE_RECORDS: u64 = 1024;
/// The size limit of `quarantine.jsonl` in bytes: 1 MiB.
pub const MAX_QUARANTINE_BYTES: u64 = 1_048_576;
pub(crate) const MAX_QUARANTINE_RECORD_BYTES: usize = 2048;
/// Why a source record was left out.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuarantineReason {
	/// The record is JSON, but a value has the wrong type or is not allowed.
	InvalidValues,
	/// An object in the record has the same key twice, so it is unclear which value counts.
	DuplicateObjectKey,
}
/// A line of `quarantine.jsonl`: where a record was that the producer left out.
///
/// It says nothing of what the record contained. It has a checksum, with which somebody who
/// has the source can find the record again.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuarantineRecord {
	schema_version: u32,
	reason: QuarantineReason,
	record_ordinal: u64,
	decoded_byte_offset: u64,
	record_sha256: String,
}
fn hex(s: &str) -> bool {
	s.len() == 64
		&& s.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl QuarantineRecord {
	/// Describes a record that is left out.
	///
	/// `record_ordinal` is the position of the record in the source, from 1.
	/// `decoded_byte_offset` is how many bytes of the decompressed source had been read at
	/// its end. `record_sha256` is the checksum of its decompressed bytes, in lowercase
	/// hexadecimal.
	///
	/// # Errors
	///
	/// Returns an error if one of the numbers is 0, or the checksum is not 64 lowercase
	/// hexadecimal digits.
	pub fn new(
		reason: QuarantineReason,
		record_ordinal: u64,
		decoded_byte_offset: u64,
		record_sha256: String,
	) -> Result<Self> {
		let record = Self {
			schema_version: 1,
			reason,
			record_ordinal,
			decoded_byte_offset,
			record_sha256,
		};
		record.validate()?;
		Ok(record)
	}
	fn validate(&self) -> Result<()> {
		ensure!(
			self.schema_version == 1
				&& self.record_ordinal > 0
				&& self.decoded_byte_offset > 0
				&& hex(&self.record_sha256),
			"invalid bounded quarantine diagnostic"
		);
		Ok(())
	}
}
/// What a manifest says about its `quarantine.jsonl`.
#[derive(Debug, Clone)]
pub struct QuarantineSummary {
	/// How many records were left out: 1 to [`MAX_QUARANTINE_RECORDS`].
	pub records: u64,
	/// The size of `quarantine.jsonl` in bytes: 1 to [`MAX_QUARANTINE_BYTES`].
	pub bytes: u64,
	/// The SHA-256 of `quarantine.jsonl` in lowercase hexadecimal.
	pub sha256: String,
	/// How many records the source has, with those that were left out.
	pub seen: u64,
}
fn same_file(before: &Metadata, after: &Metadata) -> bool {
	if !before.is_file() || !after.is_file() || before.len() != after.len() {
		return false;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		before.nlink() == 1
			&& after.nlink() == 1
			&& before.dev() == after.dev()
			&& before.ino() == after.ino()
			&& before.mtime() == after.mtime()
			&& before.mtime_nsec() == after.mtime_nsec()
			&& before.ctime() == after.ctime()
			&& before.ctime_nsec() == after.ctime_nsec()
	}
	#[cfg(not(unix))]
	{
		before.modified().ok() == after.modified().ok()
	}
}
/// Returns what the manifest says about records that were left out, or `None` for formats 1
/// and 2.
///
/// Formats 1 and 2 leave nothing out, and must say that the source was read completely.
/// Format 3 is only for Spansh, has at least one such record, and its normalizer has at least
/// revision 4. The function reads no file. [`verify_quarantine`] compares the summary with
/// `quarantine.jsonl`.
///
/// # Errors
///
/// Returns an error if the format is unknown, or what the manifest says is incomplete or
/// contradicts itself.
pub fn manifest_quarantine(manifest: &Value) -> Result<Option<QuarantineSummary>> {
	if manifest["format_version"] == 1 || manifest["format_version"] == 2 {
		ensure!(
			manifest["source_scan_complete"] == true,
			"source is not a verified normalized extract"
		);
		return Ok(None);
	}
	ensure!(
		manifest["format_version"].as_u64() == Some(3)
			&& manifest["source"] == "spansh"
			&& manifest["source_scan_complete"] == false
			&& manifest["source_eof_verified"] == true
			&& manifest["normalization_complete"] == false,
		"unsupported partial prepared-source disposition"
	);
	let records = manifest["quarantined_records"]
		.as_u64()
		.context("quarantine count missing")?;
	let seen = manifest["systems_scanned"]
		.as_u64()
		.context("source record count missing")?;
	let accepted = manifest["systems_accepted"]
		.as_u64()
		.context("accepted source count missing")?;
	let q = &manifest["quarantine"];
	ensure!(
		q.as_object().is_some_and(|object| object.len() == 3
			&& object
				.keys()
				.all(|key| matches!(key.as_str(), "version" | "bytes" | "sha256"))),
		"invalid closed quarantine summary"
	);
	let bytes = q["bytes"].as_u64().context("quarantine bytes missing")?;
	let sha256 = q["sha256"].as_str().context("quarantine digest missing")?;
	ensure!(
		(1..=MAX_QUARANTINE_RECORDS).contains(&records)
			&& (1..=MAX_QUARANTINE_BYTES).contains(&bytes)
			&& q["version"].as_u64() == Some(1)
			&& hex(sha256)
			&& accepted.checked_add(records) == Some(seen)
			&& manifest["systems_selected"]
				.as_u64()
				.is_some_and(|v| v <= accepted)
			&& manifest["normalizer_revision"]
				.as_u64()
				.is_some_and(|v| (4..=65535).contains(&v)),
		"invalid bounded quarantine disposition"
	);
	Ok(Some(QuarantineSummary {
		records,
		bytes,
		sha256: sha256.into(),
		seen,
	}))
}
/// Checks that `quarantine.jsonl` in `directory` is the file that the manifest describes.
///
/// It has to be a regular file of the size and with the checksum of `summary`, and on Unix
/// without a second hard link. Its records have to be in the order of the source, and as many
/// as `summary` says.
///
/// # Errors
///
/// Returns an error if the file does not match, is not valid, or changes while it is read, or
/// if `check` fails.
pub fn verify_quarantine(
	directory: &Path,
	summary: &QuarantineSummary,
	check: &impl Fn() -> Result<()>,
) -> Result<()> {
	ensure!(
		(1..=MAX_QUARANTINE_RECORDS).contains(&summary.records)
			&& (1..=MAX_QUARANTINE_BYTES).contains(&summary.bytes)
			&& summary.seen >= summary.records
			&& hex(&summary.sha256),
		"invalid bounded quarantine summary"
	);
	check()?;
	let path = directory.join("quarantine.jsonl");
	let entry = path.symlink_metadata()?;
	ensure!(
		entry.is_file() && entry.len() == summary.bytes,
		"quarantine diagnostics must be a regular file of the declared size"
	);
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
	}
	let mut file: File = options.open(&path)?;
	let opened = file.metadata()?;
	ensure!(
		same_file(&entry, &opened),
		"quarantine diagnostic file identity changed"
	);
	let mut bytes = vec![];
	crate::Checked {
		inner: &mut file,
		check,
	}
	.take(summary.bytes + 1)
	.read_to_end(&mut bytes)?;
	ensure!(
		same_file(&opened, &file.metadata()?) && same_file(&opened, &path.symlink_metadata()?),
		"quarantine diagnostic file changed during inspection"
	);
	ensure!(
		bytes.len() as u64 == summary.bytes && crate::sha256_hex(&bytes) == summary.sha256,
		"quarantine diagnostics changed or exceed declared bound"
	);
	let mut reader = crate::JsonlReader::new(
		Cursor::new(bytes),
		MAX_QUARANTINE_RECORD_BYTES,
		Some(summary.bytes),
	)?;
	let (mut count, mut ordinal, mut offset) = (0, 0, 0);
	while let Some(line) = reader.read_record()? {
		check()?;
		let record: QuarantineRecord = serde_json::from_slice(&line)
			.map_err(|_withheld| anyhow::anyhow!("invalid redacted quarantine diagnostic"))?;
		record.validate()?;
		count += 1;
		ensure!(
			count <= summary.records
				&& record.record_ordinal > ordinal
				&& record.record_ordinal <= summary.seen
				&& record.decoded_byte_offset > offset,
			"invalid quarantine diagnostic order/count"
		);
		ordinal = record.record_ordinal;
		offset = record.decoded_byte_offset;
	}
	reader.finish()?;
	ensure!(
		count == summary.records,
		"quarantine diagnostic count mismatch"
	);
	check()?;
	Ok(())
}
