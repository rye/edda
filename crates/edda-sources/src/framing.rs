use crate::{
    AdapterKind, ArtifactContext, DigestScope, FailureReason, FailureStage, SourceFailure,
    SourceFailureCode, StreamFailure, SystemObservation,
};
use std::io::{self, Read};

pub const MAX_RECORD_BYTES: usize = 256 * 1024 * 1024;
#[derive(Debug, Clone, Copy)]
pub struct QuarantineLimits {
    pub max_records: u32,
    pub max_diagnostic_bytes: u64,
}
pub enum SourceRecord {
    Accepted(SystemObservation),
    Quarantined(SourceFailure),
}
#[derive(Debug, Clone, Copy, Default)]
pub struct StreamReport {
    pub seen: u64,
    pub accepted: u64,
    pub quarantined: u64,
    pub diagnostic_bytes: u64,
}
struct Tracked<'a, R> {
    input: &'a mut R,
    offset: u64,
}
impl<R: Read> Tracked<'_, R> {
    fn byte(
        &mut self,
        context: &ArtifactContext,
        ordinal: Option<u64>,
    ) -> Result<Option<u8>, SourceFailure> {
        let mut one = [0];
        loop {
            match self.input.read(&mut one) {
                Ok(0) => return Ok(None),
                Ok(_) => {
                    self.offset = self.offset.saturating_add(1);
                    return Ok(Some(one[0]));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(self
                        .failure(
                            context,
                            ordinal,
                            if e.kind() == io::ErrorKind::UnexpectedEof {
                                SourceFailureCode::TruncatedStream
                            } else {
                                SourceFailureCode::Io
                            },
                            FailureStage::Read,
                            if e.kind() == io::ErrorKind::UnexpectedEof {
                                FailureReason::UnexpectedEof
                            } else {
                                FailureReason::ReadFailed
                            },
                        )
                        .io(e.kind()));
                }
            }
        }
    }
    fn nonspace(
        &mut self,
        context: &ArtifactContext,
        ordinal: Option<u64>,
    ) -> Result<Option<u8>, SourceFailure> {
        loop {
            match self.byte(context, ordinal)? {
                Some(b' ' | b'\t' | b'\r' | b'\n') => {}
                next => return Ok(next),
            }
        }
    }
    fn failure(
        &self,
        context: &ArtifactContext,
        ordinal: Option<u64>,
        code: SourceFailureCode,
        stage: FailureStage,
        reason: FailureReason,
    ) -> SourceFailure {
        SourceFailure::new(
            AdapterKind::SpanshSystemArray,
            code,
            stage,
            reason,
            ordinal,
            Some(self.offset),
            context,
        )
    }
}

/// One bounded object at a time, with explicit callback backpressure. A consumer
/// failure is never mislabeled as corrupt source data and no suffix is consumed.
pub fn stream_spansh_checked<E>(
    input: &mut impl Read,
    max_record_bytes: usize,
    context: &ArtifactContext,
    mut accept: impl FnMut(SystemObservation) -> Result<(), E>,
) -> Result<u64, StreamFailure<E>> {
    stream(
        input,
        max_record_bytes,
        context,
        None,
        |record| match record {
            SourceRecord::Accepted(system) => accept(system),
            SourceRecord::Quarantined(_) => unreachable!("strict mode does not quarantine"),
        },
    )
    .map(|report| report.accepted)
}
/// Continue only past complete grammar-valid objects with semantic failures.
/// Framing, JSON syntax, byte/depth/key bounds and decoder faults remain fatal.
/// The consumer owns durable disposition storage and publication; its errors
/// retain their original type and never become source faults.
pub fn stream_spansh_quarantined<E>(
    input: &mut impl Read,
    max_record_bytes: usize,
    context: &ArtifactContext,
    limits: QuarantineLimits,
    accept: impl FnMut(SourceRecord) -> Result<(), E>,
) -> Result<StreamReport, StreamFailure<E>> {
    stream(input, max_record_bytes, context, Some(limits), accept)
}
fn stream<E>(
    input: &mut impl Read,
    max_record_bytes: usize,
    context: &ArtifactContext,
    quarantine: Option<QuarantineLimits>,
    mut accept: impl FnMut(SourceRecord) -> Result<(), E>,
) -> Result<StreamReport, StreamFailure<E>> {
    let mut read = Tracked { input, offset: 0 };
    if !(1..=MAX_RECORD_BYTES).contains(&max_record_bytes)
        || quarantine.is_some_and(|limits| {
            !(1..=1024).contains(&limits.max_records)
                || !(1..=1048576).contains(&limits.max_diagnostic_bytes)
        })
    {
        return Err(read
            .failure(
                context,
                None,
                SourceFailureCode::UnsupportedSchema,
                FailureStage::Configuration,
                FailureReason::InvalidLimits,
            )
            .into());
    }
    match read.nonspace(context, None)? {
        Some(b'[') => {}
        None => {
            return Err(read
                .failure(
                    context,
                    None,
                    SourceFailureCode::TruncatedStream,
                    FailureStage::Framing,
                    FailureReason::UnexpectedEof,
                )
                .into());
        }
        _ => {
            return Err(read
                .failure(
                    context,
                    None,
                    SourceFailureCode::UnsupportedSchema,
                    FailureStage::Framing,
                    FailureReason::UnsupportedFraming,
                )
                .into());
        }
    }
    let mut count = 0u64;
    let mut report = StreamReport::default();
    let mut next = read.nonspace(context, Some(1))?;
    if next != Some(b']') {
        loop {
            let ordinal = count + 1;
            if next != Some(b'{') {
                return Err(read
                    .failure(
                        context,
                        Some(ordinal),
                        if next.is_none() {
                            SourceFailureCode::TruncatedStream
                        } else {
                            SourceFailureCode::InvalidRecord
                        },
                        FailureStage::Framing,
                        if next.is_none() {
                            FailureReason::UnexpectedEof
                        } else {
                            FailureReason::MissingObject
                        },
                    )
                    .into());
            }
            let mut record = vec![b'{'];
            let mut closers = vec![b'}'];
            let mut quoted = false;
            let mut escaped = false;
            while !closers.is_empty() {
                let next = read
                    .byte(context, Some(ordinal))
                    .map_err(|e| e.record(&record, DigestScope::ConsumedRecordPrefix))?;
                let Some(b) = next else {
                    return Err(read
                        .failure(
                            context,
                            Some(ordinal),
                            SourceFailureCode::TruncatedStream,
                            FailureStage::Record,
                            FailureReason::UnexpectedEof,
                        )
                        .record(&record, DigestScope::ConsumedRecordPrefix)
                        .into());
                };
                if record.len() >= max_record_bytes {
                    return Err(read
                        .failure(
                            context,
                            Some(ordinal),
                            SourceFailureCode::OversizedRecord,
                            FailureStage::Record,
                            FailureReason::RecordLimit,
                        )
                        .record(&record, DigestScope::ConsumedRecordPrefix)
                        .into());
                }
                record.push(b);
                if quoted {
                    if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        quoted = false;
                    }
                } else {
                    match b {
                        b'"' => quoted = true,
                        b'{' | b'[' => {
                            closers.push(if b == b'{' { b'}' } else { b']' });
                            if closers.len() > 128 {
                                return Err(read
                                    .failure(
                                        context,
                                        Some(ordinal),
                                        SourceFailureCode::InvalidRecord,
                                        FailureStage::Record,
                                        FailureReason::ExcessiveNesting,
                                    )
                                    .record(&record, DigestScope::ConsumedRecordPrefix)
                                    .into());
                            }
                        }
                        b'}' | b']' if closers.pop() != Some(b) => {
                            return Err(read
                                .failure(
                                    context,
                                    Some(ordinal),
                                    SourceFailureCode::InvalidRecord,
                                    FailureStage::Record,
                                    FailureReason::MismatchedDelimiter,
                                )
                                .record(&record, DigestScope::ConsumedRecordPrefix)
                                .into());
                        }
                        _ => {}
                    }
                }
            }
            let value = crate::raw_json::parse(&record).map_err(|error| {
                read.failure(
                    context,
                    Some(ordinal),
                    error.code,
                    FailureStage::Record,
                    error.reason,
                )
                .record(&record, error.scope)
            });
            let system = value.and_then(|value| {
                crate::normalize_system(&value, "spansh", None).map_err(|_| {
                    read.failure(
                        context,
                        Some(ordinal),
                        SourceFailureCode::InvalidRecord,
                        FailureStage::Record,
                        FailureReason::InvalidValues,
                    )
                    .record(&record, DigestScope::CompleteRecord)
                })
            });
            let event = match system {
                Ok(system) => {
                    report.accepted += 1;
                    SourceRecord::Accepted(system)
                }
                Err(error) => {
                    let semantic = error.reason == FailureReason::InvalidValues
                        || (error.reason == FailureReason::DuplicateObjectKey
                            && serde_json::from_slice::<serde_json::Value>(&record).is_ok());
                    let Some(limits) = quarantine.filter(|_| {
                        semantic
                            && error.code == SourceFailureCode::InvalidRecord
                            && error.record_digest_scope == Some(DigestScope::CompleteRecord)
                    }) else {
                        return Err(error.into());
                    };
                    let diagnostic_bytes =
                        serde_json::to_vec(&error).map_or(u64::MAX, |v| v.len() as u64 + 1);
                    if report.quarantined >= u64::from(limits.max_records)
                        || diagnostic_bytes
                            > limits
                                .max_diagnostic_bytes
                                .saturating_sub(report.diagnostic_bytes)
                    {
                        return Err(read
                            .failure(
                                context,
                                Some(ordinal),
                                SourceFailureCode::OversizedRecord,
                                FailureStage::Record,
                                FailureReason::DiagnosticLimit,
                            )
                            .record(&record, DigestScope::CompleteRecord)
                            .into());
                    }
                    report.quarantined += 1;
                    report.diagnostic_bytes += diagnostic_bytes;
                    SourceRecord::Quarantined(error)
                }
            };
            if let Err(error) = accept(event) {
                return Err(StreamFailure::Consumer {
                    record_ordinal: ordinal,
                    decoded_byte_offset: read.offset,
                    error,
                });
            }
            count += 1;
            match read.nonspace(context, Some(ordinal))? {
                Some(b',') => next = read.nonspace(context, Some(count + 1))?,
                Some(b']') => break,
                None => {
                    return Err(read
                        .failure(
                            context,
                            Some(ordinal),
                            SourceFailureCode::TruncatedStream,
                            FailureStage::Framing,
                            FailureReason::UnexpectedEof,
                        )
                        .into());
                }
                _ => {
                    return Err(read
                        .failure(
                            context,
                            Some(ordinal),
                            SourceFailureCode::InvalidRecord,
                            FailureStage::Framing,
                            FailureReason::MissingSeparator,
                        )
                        .into());
                }
            }
        }
    }
    if read.nonspace(context, None)?.is_some() {
        return Err(read
            .failure(
                context,
                None,
                SourceFailureCode::InvalidRecord,
                FailureStage::Framing,
                FailureReason::TrailingContent,
            )
            .into());
    }
    report.seen = count;
    Ok(report)
}
