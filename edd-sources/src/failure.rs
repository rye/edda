//! Failures that say what is wrong and where, without text from the source or a file
//! path.
use crate::AdapterKind;
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::{fmt, io, str::FromStr};

/// A SHA-256 digest, as 64 lowercase hexadecimal digits.
///
/// Parse one with [`str::parse`], which also accepts uppercase digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDigest(String);
impl SourceDigest {
	/// Computes the digest of some bytes.
	#[must_use]
	pub fn of(bytes: &[u8]) -> Self {
		Self(format!("{:x}", Sha256::digest(bytes)))
	}
	/// The digest as 64 lowercase hexadecimal digits.
	#[must_use]
	pub fn as_str(&self) -> &str {
		&self.0
	}
}
impl FromStr for SourceDigest {
	type Err = InvalidSourceDigest;
	fn from_str(value: &str) -> Result<Self, Self::Err> {
		if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
			return Err(InvalidSourceDigest);
		}
		Ok(Self(value.to_ascii_lowercase()))
	}
}
/// The text is not a SHA-256 digest. The error does not repeat it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSourceDigest;
impl fmt::Display for InvalidSourceDigest {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("source digest requires 64 hexadecimal characters")
	}
}
impl std::error::Error for InvalidSourceDigest {}
impl Serialize for SourceDigest {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.serialize_str(&self.0)
	}
}
/// The kind of a failure. [`FailureReason`] says it more exactly, and each reason belongs
/// to one code.
///
/// Written to JSON as a name in snake case, such as `invalid_record`. So are the other
/// values of a [`SourceFailure`].
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceFailureCode {
	/// The input is not of the kind that the adapter reads, or the limits of the caller
	/// are not allowed: [`UnsupportedFraming`](FailureReason::UnsupportedFraming) or
	/// [`InvalidLimits`](FailureReason::InvalidLimits).
	UnsupportedSchema,
	/// The JSON is malformed or has a value that cannot be right. It covers every
	/// [`FailureReason`] that the other codes don't name.
	InvalidRecord,
	/// A limit was exceeded: [`RecordLimit`](FailureReason::RecordLimit),
	/// [`ObjectKeyLimit`](FailureReason::ObjectKeyLimit) or
	/// [`DiagnosticLimit`](FailureReason::DiagnosticLimit).
	OversizedRecord,
	/// The input ended too early: [`UnexpectedEof`](FailureReason::UnexpectedEof).
	TruncatedStream,
	/// The reader of the caller returned an error, for example because a compressed file
	/// is damaged: [`ReadFailed`](FailureReason::ReadFailed).
	Io,
}
/// What the adapter was doing when it failed.
///
/// For EDSM, [`FailureStage::PublicSystem`] and [`FailureStage::BodyResponse`] tell which
/// response is at fault, whether it could not be read or has a wrong value.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
	/// Checking the limits, before anything was read.
	Configuration,
	/// Reading what is around the records of a Spansh dump: brackets and commas.
	Framing,
	/// Reading, parsing or normalizing a record of a Spansh dump.
	Record,
	/// Checking that two EDSM responses are about the same system.
	PairedIdentity,
	/// Getting data of a Spansh dump from the reader of the caller.
	Read,
	/// Handling the EDSM response about the system itself.
	PublicSystem,
	/// Handling the EDSM response with the bodies.
	BodyResponse,
}
/// What exactly is wrong.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
	/// A Spansh dump does not start with an array, or an EDSM response is not an object.
	UnsupportedFraming,
	/// The limit for a record is 0 or above
	/// [`MAX_RECORD_BYTES`](crate::MAX_RECORD_BYTES), or
	/// [`QuarantineLimits`](crate::QuarantineLimits) are out of range. The caller has to
	/// change them.
	InvalidLimits,
	/// The array has something that is not an object, or nothing after a comma.
	MissingObject,
	/// The record is not valid JSON.
	InvalidJson,
	/// A field has the wrong type or an impossible value, or a name is missing. For two
	/// EDSM responses it can also mean that they have no number in common.
	InvalidValues,
	/// An object has a key twice, so its value is ambiguous. This counts in ignored
	/// fields too.
	DuplicateObjectKey,
	/// There are more keys than [`MAX_KEYS_PER_OBJECT`](crate::MAX_KEYS_PER_OBJECT) or
	/// [`MAX_KEYS_PER_RECORD`](crate::MAX_KEYS_PER_RECORD) allow.
	ObjectKeyLimit,
	/// One more invalid record would exceed the
	/// [`QuarantineLimits`](crate::QuarantineLimits).
	DiagnosticLimit,
	/// Lists and objects are nested more than 128 deep.
	ExcessiveNesting,
	/// A list in a Spansh dump is closed with a brace, or an object with a bracket. For
	/// EDSM that is [`FailureReason::InvalidJson`].
	MismatchedDelimiter,
	/// A record of the array is followed by neither a comma nor the end of the array.
	MissingSeparator,
	/// Something other than whitespace follows the array.
	TrailingContent,
	/// The record is longer than the limit of the caller.
	RecordLimit,
	/// The input ended inside a record or before the end of the array, or the reader
	/// itself reported an unexpected end. A decompressor does that for a truncated file.
	UnexpectedEof,
	/// The reader failed for another reason. [`SourceFailure::io_kind`] says more.
	ReadFailed,
	/// Two EDSM responses have different names or numbers for the system. If they have no
	/// number in common, that is [`FailureReason::InvalidValues`].
	IdentityMismatch,
}
/// Which bytes [`SourceFailure::record_sha256`] covers.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DigestScope {
	/// The whole record, so the digest finds it again in the same dump.
	CompleteRecord,
	/// Only the beginning of the record, because it was not read to its end. The digest
	/// can't be compared with that of a whole record.
	ConsumedRecordPrefix,
}
/// The kind of an error of the reader, without its message.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SafeIoKind {
	/// The data ended too early, for example in a truncated gzip file.
	UnexpectedEof,
	/// The data is damaged, for example because a checksum is wrong.
	InvalidData,
	/// The program may not read the input.
	PermissionDenied,
	/// The input is not there.
	NotFound,
	/// Any other kind of [`std::io::ErrorKind`].
	Other,
}
impl From<io::ErrorKind> for SafeIoKind {
	fn from(value: io::ErrorKind) -> Self {
		match value {
			io::ErrorKind::UnexpectedEof => Self::UnexpectedEof,
			io::ErrorKind::InvalidData => Self::InvalidData,
			io::ErrorKind::PermissionDenied => Self::PermissionDenied,
			io::ErrorKind::NotFound => Self::NotFound,
			_ => Self::Other,
		}
	}
}

/// What the caller knows about the file or response that is read.
///
/// It is only copied into a [`SourceFailure`], so that the failure can be traced to its
/// input. The default is to know nothing.
#[derive(Debug, Clone, Default)]
pub struct ArtifactContext {
	/// The digest of the file as it was downloaded, which can be compressed. The adapters
	/// don't check it. `None` if the caller doesn't know it.
	pub sha256: Option<SourceDigest>,
}
/// Why and where a source could not be read.
///
/// It has no text from the source, no file path and no message of another error, so it
/// can be logged or stored even if the input is private. Its [`Display`](fmt::Display) is
/// the same JSON that `serde` writes.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SourceFailure {
	/// The version of this JSON. It is always 1 so far.
	pub schema_version: u32,
	/// The kind of failure.
	pub code: SourceFailureCode,
	/// What the adapter was doing.
	pub stage: FailureStage,
	/// What exactly is wrong.
	pub reason: FailureReason,
	/// The adapter that failed.
	pub adapter: AdapterKind,
	/// The place of the record in the dump, from 1. It is always 1 for EDSM.
	///
	/// For a dump it is `None` if the failure is not about a record: the limits are
	/// wrong, the array doesn't start, or something follows it.
	pub record_ordinal: Option<u64>,
	/// How many bytes of decompressed input had been read when it failed. The fault
	/// itself can be earlier, because a record is read to its end before it is parsed.
	///
	/// `None` for EDSM responses that were valid JSON, or that were not read at all.
	pub decoded_byte_offset: Option<u64>,
	/// The digest from the [`ArtifactContext`], if the caller gave one.
	pub artifact_sha256: Option<SourceDigest>,
	/// The digest of the record at fault in decompressed form, as far as
	/// [`SourceFailure::record_digest_scope`] says. If two EDSM responses don't belong
	/// together, it is that of the response with the bodies.
	///
	/// `None` if the fault is not in the bytes of a record, and always from
	/// [`edsm_system_checked`](crate::edsm_system_checked), which doesn't see them.
	pub record_sha256: Option<SourceDigest>,
	/// Which part of the record the digest covers. It is there exactly when the digest
	/// is.
	pub record_digest_scope: Option<DigestScope>,
	/// The kind of error of the reader. `None` if the reader did not fail.
	pub io_kind: Option<SafeIoKind>,
}
impl SourceFailure {
	pub(crate) fn new(
		adapter: AdapterKind,
		code: SourceFailureCode,
		stage: FailureStage,
		reason: FailureReason,
		ordinal: Option<u64>,
		offset: Option<u64>,
		context: &ArtifactContext,
	) -> Self {
		Self {
			schema_version: 1,
			code,
			stage,
			reason,
			adapter,
			record_ordinal: ordinal,
			decoded_byte_offset: offset,
			artifact_sha256: context.sha256.clone(),
			record_sha256: None,
			record_digest_scope: None,
			io_kind: None,
		}
	}
	pub(crate) fn record(mut self, bytes: &[u8], scope: DigestScope) -> Self {
		self.record_sha256 = Some(SourceDigest::of(bytes));
		self.record_digest_scope = Some(scope);
		self
	}
	pub(crate) fn io(mut self, kind: io::ErrorKind) -> Self {
		self.io_kind = Some(kind.into());
		self
	}
}
impl fmt::Display for SourceFailure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let safe = serde_json::to_string(self).map_err(|_unserializable| fmt::Error)?;
		f.write_str(&safe)
	}
}
impl std::error::Error for SourceFailure {}

/// Why reading a dump stopped: the dump is at fault, or the caller's own function failed.
///
/// `E` is the error type of that function. Neither [`Display`](fmt::Display) nor
/// [`Debug`] shows its error, because it could quote the source. Match on the variant to
/// get it.
pub enum StreamFailure<E> {
	/// The dump could not be read.
	Source(SourceFailure),
	/// The function that takes the records returned an error. Nothing after that record
	/// was read.
	Consumer {
		/// The place in the dump of the record that the function was given, from 1.
		record_ordinal: u64,
		/// Where that record ends, in bytes of decompressed input.
		decoded_byte_offset: u64,
		/// What the function returned.
		error: E,
	},
}
impl<E> fmt::Display for StreamFailure<E> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Source(error) => write!(f, "{error}"),
			Self::Consumer {
				record_ordinal,
				decoded_byte_offset,
				..
			} => write!(
				f,
				"consumer_rejected at record {record_ordinal} byte {decoded_byte_offset}"
			),
		}
	}
}
impl<E> fmt::Debug for StreamFailure<E> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Source(error) => f.debug_tuple("Source").field(error).finish(),
			Self::Consumer {
				record_ordinal,
				decoded_byte_offset,
				..
			} => f
				.debug_struct("Consumer")
				.field("record_ordinal", record_ordinal)
				.field("decoded_byte_offset", decoded_byte_offset)
				.field("error", &"withheld")
				.finish(),
		}
	}
}
impl<E> std::error::Error for StreamFailure<E> {}
impl<E> From<SourceFailure> for StreamFailure<E> {
	fn from(value: SourceFailure) -> Self {
		Self::Source(value)
	}
}
