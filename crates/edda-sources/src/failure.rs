//! Safe, finite diagnostics. No provider text, filesystem path or exception body.
use crate::AdapterKind;
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::{fmt, io};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDigest(String);
impl SourceDigest {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("source digest requires 64 hexadecimal characters");
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
    pub fn of(bytes: &[u8]) -> Self {
        Self(format!("{:x}", Sha256::digest(bytes)))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl Serialize for SourceDigest {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceFailureCode {
    UnsupportedSchema,
    InvalidRecord,
    OversizedRecord,
    TruncatedStream,
    Io,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
    Configuration,
    Framing,
    Record,
    PairedIdentity,
    Read,
    PublicSystem,
    BodyResponse,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    UnsupportedFraming,
    InvalidLimits,
    MissingObject,
    InvalidJson,
    InvalidValues,
    DuplicateObjectKey,
    ObjectKeyLimit,
    DiagnosticLimit,
    ExcessiveNesting,
    MismatchedDelimiter,
    MissingSeparator,
    TrailingContent,
    RecordLimit,
    UnexpectedEof,
    ReadFailed,
    IdentityMismatch,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DigestScope {
    CompleteRecord,
    ConsumedRecordPrefix,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SafeIoKind {
    UnexpectedEof,
    InvalidData,
    PermissionDenied,
    NotFound,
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

#[derive(Debug, Clone, Default)]
/// Caller-declared immutable artifact identity. Compression verification belongs
/// to that caller; record digests describe the decoded bytes seen by the adapter.
pub struct ArtifactContext {
    pub sha256: Option<SourceDigest>,
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SourceFailure {
    pub schema_version: u32,
    pub code: SourceFailureCode,
    pub stage: FailureStage,
    pub reason: FailureReason,
    pub adapter: AdapterKind,
    pub record_ordinal: Option<u64>,
    pub decoded_byte_offset: Option<u64>,
    pub artifact_sha256: Option<SourceDigest>,
    pub record_sha256: Option<SourceDigest>,
    pub record_digest_scope: Option<DigestScope>,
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
        let safe = serde_json::to_string(self).map_err(|_| fmt::Error)?;
        f.write_str(&safe)
    }
}
impl std::error::Error for SourceFailure {}

/// Consumer errors retain their original value without becoming source faults.
pub enum StreamFailure<E> {
    Source(SourceFailure),
    Consumer {
        record_ordinal: u64,
        decoded_byte_offset: u64,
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
