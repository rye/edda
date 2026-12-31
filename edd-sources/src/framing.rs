use crate::{
	AdapterKind, ArtifactContext, DigestScope, FailureReason, FailureStage, SourceFailure,
	SourceFailureCode, StreamFailure, SystemObservation,
};
use std::io::{self, Read};

/// The most that a caller can allow for one record: 256 MiB.
pub const MAX_RECORD_BYTES: usize = 256 * 1024 * 1024;
/// How many invalid records [`stream_spansh_quarantined`] may set aside.
///
/// One record more than either limit allows ends the reading with
/// [`FailureReason::DiagnosticLimit`]. So a dump that is mostly wrong isn't read to its
/// end.
#[derive(Debug, Clone, Copy)]
pub struct QuarantineLimits {
	/// The most invalid records, from 1 to 1,024.
	pub max_records: u32,
	/// The most bytes of all their [`SourceFailure`]s together, from 1 to 1,048,576. Each
	/// is counted as JSON with a line ending.
	pub max_diagnostic_bytes: u64,
}
/// What became of one record of a dump.
#[derive(Debug)]
pub enum SourceRecord {
	/// The record is valid, and this is the system.
	Accepted(SystemObservation),
	/// The record is a complete JSON object, but its content can't be right: a field has
	/// the wrong type or an impossible value, a name is missing, or a key is there twice.
	///
	/// This says which record it is. Its content is not kept.
	Quarantined(SourceFailure),
}
/// What [`stream_spansh_quarantined`] read. There is only a report if it reached the end
/// of the dump.
#[derive(Debug, Clone, Copy, Default)]
pub struct StreamReport {
	/// The records in the dump: `accepted` and `quarantined` together.
	pub seen: u64,
	/// The records that were valid.
	pub accepted: u64,
	/// The records that were set aside.
	pub quarantined: u64,
	/// The size of the failures of those that were set aside, counted as for
	/// [`QuarantineLimits::max_diagnostic_bytes`].
	pub diagnostic_bytes: u64,
}
struct Tracked<'a, R> {
	input: &'a mut R,
	offset: u64,
}
impl<R: Read> Tracked<'_, R> {
	fn classify_record(
		&self,
		context: &ArtifactContext,
		ordinal: u64,
		record: &[u8],
		quarantine: Option<QuarantineLimits>,
		report: &mut StreamReport,
	) -> Result<SourceRecord, SourceFailure> {
		let value = crate::raw_json::parse(record).map_err(|error| {
			self.failure(
				context,
				Some(ordinal),
				error.code,
				FailureStage::Record,
				error.reason,
			)
			.record(record, error.scope)
		});
		let system = value.and_then(|value| {
			crate::normalize_system(&value, "spansh", None).map_err(|_invalid| {
				self.failure(
					context,
					Some(ordinal),
					SourceFailureCode::InvalidRecord,
					FailureStage::Record,
					FailureReason::InvalidValues,
				)
				.record(record, DigestScope::CompleteRecord)
			})
		});
		Ok(match system {
			Ok(system) => {
				report.accepted += 1;
				SourceRecord::Accepted(system)
			}
			Err(error) => {
				let semantic = error.reason == FailureReason::InvalidValues
					|| (error.reason == FailureReason::DuplicateObjectKey
						&& serde_json::from_slice::<serde_json::Value>(record).is_ok());
				let Some(limits) = quarantine.filter(|_| {
					semantic
						&& error.code == SourceFailureCode::InvalidRecord
						&& error.record_digest_scope == Some(DigestScope::CompleteRecord)
				}) else {
					return Err(error);
				};
				let diagnostic_bytes =
					serde_json::to_vec(&error).map_or(u64::MAX, |v| v.len() as u64 + 1);
				if report.quarantined >= u64::from(limits.max_records)
					|| diagnostic_bytes
						> limits
							.max_diagnostic_bytes
							.saturating_sub(report.diagnostic_bytes)
				{
					return Err(self
						.failure(
							context,
							Some(ordinal),
							SourceFailureCode::OversizedRecord,
							FailureStage::Record,
							FailureReason::DiagnosticLimit,
						)
						.record(record, DigestScope::CompleteRecord));
				}
				report.quarantined += 1;
				report.diagnostic_bytes += diagnostic_bytes;
				SourceRecord::Quarantined(error)
			}
		})
	}

	fn begin_array(
		&mut self,
		context: &ArtifactContext,
		max_record_bytes: usize,
		quarantine: Option<QuarantineLimits>,
	) -> Result<(), SourceFailure> {
		if !(1..=MAX_RECORD_BYTES).contains(&max_record_bytes)
			|| quarantine.is_some_and(|limits| {
				!(1..=1024).contains(&limits.max_records)
					|| !(1..=1_048_576).contains(&limits.max_diagnostic_bytes)
			}) {
			return Err(self.failure(
				context,
				None,
				SourceFailureCode::UnsupportedSchema,
				FailureStage::Configuration,
				FailureReason::InvalidLimits,
			));
		}
		match self.nonspace(context, None)? {
			Some(b'[') => {}
			None => {
				return Err(self.failure(
					context,
					None,
					SourceFailureCode::TruncatedStream,
					FailureStage::Framing,
					FailureReason::UnexpectedEof,
				));
			}
			_ => {
				return Err(self.failure(
					context,
					None,
					SourceFailureCode::UnsupportedSchema,
					FailureStage::Framing,
					FailureReason::UnsupportedFraming,
				));
			}
		}
		Ok(())
	}

	fn record_bytes(
		&mut self,
		context: &ArtifactContext,
		ordinal: u64,
		max_record_bytes: usize,
	) -> Result<Vec<u8>, SourceFailure> {
		let mut record = vec![b'{'];
		let mut closers = vec![b'}'];
		let mut quoted = false;
		let mut escaped = false;
		while !closers.is_empty() {
			let next = self
				.byte(context, Some(ordinal))
				.map_err(|e| e.record(&record, DigestScope::ConsumedRecordPrefix))?;
			let Some(b) = next else {
				return Err(self
					.failure(
						context,
						Some(ordinal),
						SourceFailureCode::TruncatedStream,
						FailureStage::Record,
						FailureReason::UnexpectedEof,
					)
					.record(&record, DigestScope::ConsumedRecordPrefix));
			};
			if record.len() >= max_record_bytes {
				return Err(self
					.failure(
						context,
						Some(ordinal),
						SourceFailureCode::OversizedRecord,
						FailureStage::Record,
						FailureReason::RecordLimit,
					)
					.record(&record, DigestScope::ConsumedRecordPrefix));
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
							return Err(self
								.failure(
									context,
									Some(ordinal),
									SourceFailureCode::InvalidRecord,
									FailureStage::Record,
									FailureReason::ExcessiveNesting,
								)
								.record(&record, DigestScope::ConsumedRecordPrefix));
						}
					}
					b'}' | b']' if closers.pop() != Some(b) => {
						return Err(self
							.failure(
								context,
								Some(ordinal),
								SourceFailureCode::InvalidRecord,
								FailureStage::Record,
								FailureReason::MismatchedDelimiter,
							)
							.record(&record, DigestScope::ConsumedRecordPrefix));
					}
					_ => {}
				}
			}
		}
		Ok(record)
	}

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
				Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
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

/// Reads a Spansh dump, and gives each system to `accept` before it reads the next one.
///
/// `input` is the decompressed JSON. It is read in small pieces, one byte at a time, so
/// wrap a file in a [`BufReader`](io::BufReader). Only one record is in memory at once,
/// and it may have up to `max_record_bytes`, from 1 to [`MAX_RECORD_BYTES`]. A usual
/// value is [`DEFAULT_MAX_RECORD_BYTES`](crate::DEFAULT_MAX_RECORD_BYTES). `context` is
/// copied into failures.
///
/// Returns the number of systems, once `input` was read to its end. An empty array is
/// valid and gives 0. Whether the file has all systems that it should have can't be told
/// from this: see [`SourceCapabilities`](crate::SourceCapabilities).
///
/// # Errors
///
/// Returns [`StreamFailure::Source`] at the first fault of the dump or of the limits, and
/// [`StreamFailure::Consumer`] if `accept` returns an error. Either way `accept` has
/// already got the systems before that, so discard them if you need all or nothing.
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
/// Reads a Spansh dump, and also tells `accept` about records whose content is wrong.
///
/// Like [`stream_spansh_checked`], except that such a record is set aside instead of
/// ending the reading. `accept` gets it as [`SourceRecord::Quarantined`], in its place
/// among the others. The caller decides where to keep that.
///
/// Every other fault still ends the reading, for example malformed JSON or a record that
/// is too long.
///
/// # Errors
///
/// Returns [`StreamFailure::Source`] if the dump is malformed, a limit is exceeded or out
/// of range, or more records are invalid than `limits` allow. Returns
/// [`StreamFailure::Consumer`] if `accept` returns an error. The records before that have
/// already been given to `accept`.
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
	read.begin_array(context, max_record_bytes, quarantine)?;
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
			let record = read.record_bytes(context, ordinal, max_record_bytes)?;
			let event = read.classify_record(context, ordinal, &record, quarantine, &mut report)?;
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
