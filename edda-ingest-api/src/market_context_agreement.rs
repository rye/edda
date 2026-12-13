//! Ephemeral test-only composition; never a normalization capability.
//! Durable authenticated attempts, allocation admission and owner scheduling
//! remain separate gates. The fence is supplied by server authority, not wire.
use super::market_context_keys::LookupKey;
use super::{market_context_candidate as candidate, market_context_index as index};
use anyhow::{Context, Result, ensure};
use edda_commander::{OnlineArchive, ProcessedReadBudget, ProcessedReadFence, ProcessedReadLimit};
use edda_galaxy_contract::SystemKey;
use edda_journal_protocol::{
	CompanionSnapshot, JournalRecord, JournalReference, MarketContextAttachmentV2,
};
use sqlx::PgConnection;

// Pinned revision identifier. Change deliberately when semantics change.
// Includes the index, processed-read work and context work revisions.
const AGREEMENT_FINGERPRINT: &str =
	"1ca6d6db57d0a48737e460509a45cbb201fb33f1ca71f4b0b4fb217c78814e8f";

pub(super) fn fingerprint() -> &'static str {
	AGREEMENT_FINGERPRINT
}

/// Caller-supplied immutable server fence, not derived from `captured_through`.
/// Borrowing prevents mutation during this invocation; it proves no durable
/// first-attempt publication or cross-process receipt lifecycle.
pub(super) struct Attempt<'a> {
	snapshot: &'a CompanionSnapshot,
	attachment: &'a MarketContextAttachmentV2,
	fence: &'a ProcessedReadFence,
}
impl<'a> Attempt<'a> {
	pub(super) fn bind(
		snapshot: &'a CompanionSnapshot,
		attachment: &'a MarketContextAttachmentV2,
		fence: &'a ProcessedReadFence,
	) -> Result<Self> {
		// Cheap server-owned metadata comparisons precede raw identity parsing.
		ensure!(
			snapshot.collector_id == fence.profile().collector_id.as_str()
				&& attachment.stream_id == fence.profile().stream_id,
			"companion enrollment differs from server authority"
		);
		ensure!(
			attachment.captured_through == fence.processed_through(),
			"original fence differs"
		);
		ensure!(
			attachment.valid_for(snapshot),
			"invalid original companion binding"
		);
		Ok(Self {
			snapshot,
			attachment,
			fence,
		})
	}
}

pub(super) struct Limits {
	examined: usize,
	matches: usize,
	segment_records: usize,
	segment_bytes: usize,
}
impl Limits {
	pub(super) fn new(
		examined: usize,
		matches: usize,
		segment_records: usize,
		segment_bytes: usize,
	) -> Result<Self> {
		ensure!(
			(1..=16_384).contains(&examined)
				&& (1..=64).contains(&matches)
				&& (1..=16_384).contains(&segment_records)
				&& (1..=16 * 1024 * 1024).contains(&segment_bytes),
			"invalid finite context agreement limits"
		);
		Ok(Self {
			examined,
			matches,
			segment_records,
			segment_bytes,
		})
	}
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Deferred {
	UnsupportedMapping,
	OriginalInstant,
	Enumeration(index::Incomplete),
	NoCandidates,
	ReadWork,
	SegmentLimit,
	Semantic(candidate::Deferral),
	Disagreement,
	AuthorityUnavailable,
	AuthorityChanged,
}
/// No private references, clocks or collector identity; no serialization.
/// Even this unanimous ephemeral result MUST NOT authorize normalization.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Agreement {
	pub key: SystemKey,
	pub snapshot_sha256: String,
	pub candidates: usize,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
	Agreed(Agreement),
	Deferred(Deferred),
}
#[derive(Default)]
struct Consensus {
	key: Option<SystemKey>,
	count: usize,
	rejected: bool,
}
impl Consensus {
	fn observe(&mut self, value: &candidate::Candidate, digest: &str) -> bool {
		if self.rejected
			|| value.snapshot_sha256 != digest
			|| self.key.is_some_and(|key| key != value.key)
		{
			self.rejected = true;
			return false;
		}
		self.key = Some(value.key);
		self.count += 1;
		true
	}
	fn finish(self, digest: &str) -> Option<Agreement> {
		if self.rejected {
			return None;
		}
		self.key.map(|key| Agreement {
			key,
			snapshot_sha256: digest.into(),
			candidates: self.count,
		})
	}
}
fn reference_id(reference: &index::CandidateReference) -> String {
	use std::fmt::Write;
	let mut text = String::with_capacity(64);
	for byte in reference.event_id {
		write!(&mut text, "{byte:02x}").expect("String write");
	}
	text
}

pub(super) async fn resolve(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	index: &index::ContextIndex<'_>,
	attempt: &Attempt<'_>,
	limits: &Limits,
	work: &mut ProcessedReadBudget,
) -> Result<Decision> {
	resolve_controlled(archive, db, index, attempt, limits, work, || Ok(())).await
}

/// Cooperative owner checkpoints; a request never aborts the archive owner.
/// Existing resolve uses the unchanged unrestricted checkpoint policy.
pub(super) async fn resolve_controlled(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	index: &index::ContextIndex<'_>,
	attempt: &Attempt<'_>,
	limits: &Limits,
	work: &mut ProcessedReadBudget,
	mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<Decision> {
	checkpoint()?;
	if !attempt.attachment.mapping_supported() {
		return Ok(Decision::Deferred(Deferred::UnsupportedMapping));
	}
	let Ok(key) = LookupKey::new(
		attempt.attachment.market_id.parse()?,
		&attempt.attachment.original_timestamp,
	) else {
		return Ok(Decision::Deferred(Deferred::OriginalInstant));
	};
	let enumeration = match index
		.select(
			archive,
			db,
			attempt.fence,
			&key,
			limits.examined,
			limits.matches,
		)
		.await
	{
		Ok(value) => value,
		Err(reason) => return Ok(Decision::Deferred(Deferred::Enumeration(reason))),
	};
	checkpoint()?;
	ensure!(
		enumeration.fence() == attempt.fence,
		"enumeration fence differs"
	);
	if enumeration.candidates().next().is_none() {
		return Ok(Decision::Deferred(Deferred::NoCandidates));
	}
	ensure!(
		enumeration
			.candidates()
			.any(|r| r.sequence == attempt.attachment.market_event.sequence
				&& reference_id(&r) == attempt.attachment.market_event.event_id),
		"original observation reference is not enumerated"
	);
	let consensus = match prove_candidates(
		archive,
		db,
		attempt,
		limits,
		work,
		&mut checkpoint,
		enumeration.candidates(),
	)
	.await?
	{
		Ok(consensus) => consensus,
		Err(reason) => return Ok(Decision::Deferred(reason)),
	};
	checkpoint()?;
	let Ok(current) = archive.capture_processed_read_fence(db).await else {
		return Ok(Decision::Deferred(Deferred::AuthorityUnavailable));
	};
	checkpoint()?;
	if !attempt.fence.same_authority(&current)
		|| attempt.fence.processed_through() > current.processed_through()
	{
		return Ok(Decision::Deferred(Deferred::AuthorityChanged));
	}
	Ok(Decision::Agreed(
		consensus
			.finish(&attempt.snapshot.sha256)
			.context("no proved candidates")?,
	))
}

async fn prove_candidates(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	attempt: &Attempt<'_>,
	limits: &Limits,
	work: &mut ProcessedReadBudget,
	checkpoint: &mut impl FnMut() -> Result<()>,
	candidates: impl Iterator<Item = index::CandidateReference>,
) -> Result<std::result::Result<Consensus, Deferred>> {
	let mut consensus = Consensus::default();
	for reference in candidates {
		checkpoint()?;
		let mut records = Vec::<JournalRecord>::new();
		let mut cursor = reference
			.segment_start
			.checked_sub(1)
			.context("invalid segment start")?;
		let mut bytes = 0usize;
		while cursor < reference.sequence {
			checkpoint()?;
			let page = match archive
				.read_fenced_processed_page_with_budget(db, attempt.fence, cursor, work)
				.await
			{
				Ok(value) => value,
				Err(error) if error.downcast_ref::<ProcessedReadLimit>().is_some() => {
					return Ok(Err(Deferred::ReadWork));
				}
				Err(error) => return Err(error.context("private context raw proof unavailable")),
			};
			checkpoint()?;
			ensure!(!page.records().is_empty(), "candidate segment is missing");
			for stored in page
				.records()
				.iter()
				.take_while(|r| r.record.sequence <= reference.sequence)
			{
				let raw = &stored.record;
				ensure!(
					cursor.checked_add(1) == Some(raw.sequence),
					"candidate segment sequence differs"
				);
				bytes = bytes
					.checked_add(raw.raw_line.len())
					.context("candidate segment byte overflow")?;
				if records.len() >= limits.segment_records || bytes > limits.segment_bytes {
					return Ok(Err(Deferred::SegmentLimit));
				}
				records.try_reserve(1)?;
				records.push(raw.clone());
				cursor = raw.sequence;
			}
		}
		let first = records.first().context("empty candidate segment")?;
		let last = records.last().context("empty candidate segment")?;
		ensure!(
			last.sequence == reference.sequence && last.event_id == reference_id(&reference),
			"indexed observation differs from raw authority"
		);
		if reference.sequence == attempt.attachment.market_event.sequence {
			ensure!(
				attempt.attachment.fileheader.matches(first),
				"original header reference differs"
			);
		}
		if first.sequence >= last.sequence {
			return Ok(Err(Deferred::Semantic(
				candidate::Deferral::IncompleteSegment,
			)));
		}
		// Only private candidate references vary. Original snapshot, digest,
		// timestamp spelling, capture clock, revision and fence stay immutable.
		let mut evidence = attempt.attachment.clone();
		evidence.fileheader = JournalReference {
			sequence: first.sequence,
			event_id: first.event_id.clone(),
		};
		evidence.market_event = JournalReference {
			sequence: last.sequence,
			event_id: last.event_id.clone(),
		};
		checkpoint()?;
		let verdict = candidate::evaluate(attempt.snapshot, &evidence, &records)?;
		checkpoint()?;
		match verdict {
			candidate::Verdict::Deferred(reason) => return Ok(Err(Deferred::Semantic(reason))),
			candidate::Verdict::Candidate(value) => {
				if !consensus.observe(&value, &attempt.snapshot.sha256) {
					return Ok(Err(Deferred::Disagreement));
				}
			}
		}
	}
	Ok(Ok(consensus))
}

#[path = "market_context_agreement_tests.rs"]
mod tests;
