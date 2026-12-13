//! Optional per-task write observer. Callers own collection and publication.
//! Entity upsert and lock, baseline system, and evidence ref calls count
//! batches. Their row totals count affected or locked rows.
use std::{
	cell::RefCell,
	future::Future,
	time::{Duration, Instant},
};

pub type Observer = Box<dyn FnMut(Option<(Phase, Duration, u64, bool)>) + Send>;

tokio::task_local! {
	static OBSERVER: RefCell<Observer>;
}

#[derive(Clone, Copy)]
pub enum Phase {
	Decode,
	Apply,
	ChunkWrite,
	Prepare,
	PrepareWait,
	PrepareChunks,
	PrepareLookup,
	PreparePayload,
	PrepareReconcile,
	PrepareHit,
	PrepareFallback,
	EntityUpsert,
	EntityLock,
	EvidenceInsert,
	EvidenceRefs,
	EvidencePrune,
	BaselineChunk,
	BaselineSystem,
	BaselineMaintenance,
	BaselineRebuildPartial,
	BaselineRebuildFull,
	Commit,
	Checkpoint,
	SpanshDigestLookup,
	SpanshParse,
	SpanshQueueWait,
}

impl Phase {
	pub const ALL: [Self; 26] = [
		Self::Decode,
		Self::Apply,
		Self::ChunkWrite,
		Self::Prepare,
		Self::PrepareWait,
		Self::PrepareChunks,
		Self::PrepareLookup,
		Self::PreparePayload,
		Self::PrepareReconcile,
		Self::PrepareHit,
		Self::PrepareFallback,
		Self::EntityUpsert,
		Self::EntityLock,
		Self::EvidenceInsert,
		Self::EvidenceRefs,
		Self::EvidencePrune,
		Self::BaselineChunk,
		Self::BaselineSystem,
		Self::BaselineMaintenance,
		Self::BaselineRebuildPartial,
		Self::BaselineRebuildFull,
		Self::Commit,
		Self::Checkpoint,
		Self::SpanshDigestLookup,
		Self::SpanshParse,
		Self::SpanshQueueWait,
	];

	#[must_use]
	pub const fn name(self) -> &'static str {
		match self {
			Self::Decode => "decode",
			Self::Apply => "apply",
			Self::ChunkWrite => "chunk_write",
			Self::Prepare => "prepare",
			Self::PrepareWait => "prepare_wait",
			Self::PrepareChunks => "prepare_chunks",
			Self::PrepareLookup => "prepare_lookup",
			Self::PreparePayload => "prepare_payload",
			Self::PrepareReconcile => "prepare_reconcile",
			Self::PrepareHit => "prepare_hit",
			Self::PrepareFallback => "prepare_fallback",
			Self::EntityUpsert => "entity_upsert",
			Self::EntityLock => "entity_lock",
			Self::EvidenceInsert => "evidence_insert",
			Self::EvidenceRefs => "evidence_refs",
			Self::EvidencePrune => "evidence_prune",
			Self::BaselineChunk => "baseline_chunk",
			Self::BaselineSystem => "baseline_system",
			Self::BaselineMaintenance => "baseline_maintenance",
			Self::BaselineRebuildPartial => "baseline_rebuild_partial",
			Self::BaselineRebuildFull => "baseline_rebuild_full",
			Self::Commit => "commit",
			Self::Checkpoint => "checkpoint",
			Self::SpanshDigestLookup => "spansh_digest_lookup",
			Self::SpanshParse => "spansh_parse",
			Self::SpanshQueueWait => "spansh_queue_wait",
		}
	}
}

pub async fn observe<F: Future>(observer: Observer, future: F) -> F::Output {
	OBSERVER.scope(RefCell::new(observer), future).await
}

/// The blocking import parser drives the database futures on this same thread.
pub fn observe_blocking<T>(observer: Observer, work: impl FnOnce() -> T) -> T {
	OBSERVER.sync_scope(RefCell::new(observer), work)
}

pub fn tick() {
	let _ = OBSERVER.try_with(|observer| observer.borrow_mut()(None));
}

pub fn record<T, E>(
	phase: Phase,
	start: Instant,
	result: &Result<T, E>,
	rows: impl FnOnce(&T) -> u64,
) {
	record_elapsed(
		phase,
		start.elapsed(),
		result.as_ref().map_or(0, rows),
		result.is_err(),
	);
}

pub fn record_elapsed(phase: Phase, elapsed: Duration, rows: u64, error: bool) {
	let _ = OBSERVER.try_with(|observer| {
		observer.borrow_mut()(Some((phase, elapsed, rows, error)));
	});
}

/// # Errors
/// Propagates the measured operation's error.
pub async fn measure<T, E>(
	phase: Phase,
	future: impl Future<Output = Result<T, E>>,
	rows: impl FnOnce(&T) -> u64,
) -> Result<T, E> {
	if OBSERVER.try_with(|_| ()).is_err() {
		return future.await;
	}
	let start = Instant::now();
	let result = future.await;
	record(phase, start, &result, rows);
	result
}
