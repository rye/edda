# P8 bounded retained-conversion lifecycle

Lead decision owner. Originalbaseline1d813ca0268a27ebc2cb210daed9b5c6966cb622,
canonicalcontract7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5,
runtimeslice92a0a7862c92e3ae5c3b3c3fecc3df3074120cfc, retained mapper
4757c1d629cd4fcd7e5d133e5cca0903b6ccbbb6/R28PASS, binding/schema
4046c586ba3fe5564df70822b6c57041d30a27b7/R29PASS. Dispatch is the lead commit
containing this assignment. Every implementation checkout must contain these before
editing. Reuse the approved existing P checkout; no new worktree or nested agents.

Objective: implement one whole-system dedicated-connection lifecycle consumer of
the reviewed non-commerce mapper, skip decision and retained writer. No operational
CLI, activation or real-data conversion is released in this assignment. New
consumer remains test-only pending review/lead wiring. Do not change schema,
identity, units, timestamps, provenance, visibility, commerce boundaries, retention,
locks, budgets, coverage, source/old writers, grants, or public APIs independently.

Owned files: new `crates/edda-galaxy/src/tiered/legacy_conversion_session.rs` and
`legacy_conversion_session_tests.rs`; optional focused sanitized evidence files.
Consume `legacy_conversion`, `legacy_adapter`, `chunks::retained`, storage's guarded
retained API, strict `load_market_ledger`, shared `markets::audit_allocation`, empty
`markets::ingest_tx`, existing migration audit and numeric codec. Propose exactly
one cfg(test) module wiring patch in tiered/mod.rs for lead integration; do not
commit that wiring or change other shared files. Escalate interface conflicts to
lead with affected tests before proceeding.

Freeze these crate-private interface shapes (none is a network wire):

```rust,ignore
#[derive(Clone, Default)]
pub(crate) struct Cancellation { /* owned sticky token implementation */ }
impl Cancellation { pub(crate) fn cancel(&self); }
pub(crate) enum ConversionReport {
	Converted { reference: Reference, binding: [u8; 32] },
	Skipped { reference: Reference, binding: [u8; 32] },
	DeferredCommerce { reference: Reference },
	NoSource { key: SystemKey },
}
pub(crate) async fn convert_one(
	db: PgConnection, // consumed, dedicated newly opened operator connection
	key: SystemKey,
	ledger: std::path::PathBuf,
	cancel: Cancellation,
) -> Result<ConversionReport>;
```

Implementation may choose private token/hooks/helpers. Token cancellation must be
sticky and wake SQL waits, not merely check between statements. The invocation owns
its supplied socket for its entire lifetime; never return it to a pool. No other
connection/backend/process may be cancelled or managed. Reject non-idle or already
advisory-locked input sessions before acquiring exclusions; only Live is supported.
Suppress payload SQL error/statement logging before payload reads/writes, refusing
insufficient rights as the source engine does. This grants no actual operator role.

1. While idle audit the supported schema41, load strict bounded ledger and perform
   the shared SELECT-only full allocation audit. Obtain the old session exclusion
   3671360037 by bounded try/refusal BEFORE BEGIN RR. Keep this exact acquisition
   through commit. Never acquire it inside an existing snapshot or after new locks.
2. In the fresh snapshot read current old reference, progress and target membership.
   Use the compiled current AcceptedBinding; do not deserialize caller acceptance.
   Use one consistent snapshot for skip. NoSource never deletes history or facts.
   Skip changes no canonical/progress/market clock. Legacy rows with NULL/different
   bindings require verified source decoding/mapping, not marker relabelling.
3. DeferredCommerce leaves previous canonical authority/progress/clock unchanged.
   On Ready, prepare empty MARKET admission with original clocks unchanged, then
   invoke guarded retained storage once. Its returned pending commerce must be
   empty under this policy. Recheck exact old chunk/ordinal under exclusion.
4. Upsert world/address, verified old token and current32-byte binding in the SAME
   outer transaction as canonical details. Repeat fresh strict ledger loading and
   compiled admission before commit. No progress is committed for failure/deferral.
   Admission inherits the existing cooperative reserves/60-second contract; it is
   not a quota or a claim that exceptional-system/live capacity has been proven.
5. Check cancellation at commit/report boundaries. Race the owned SQL future with
   the actual token; on cancellation drop it and hard-close only the owned socket,
   with no cleanup SQL queued behind a blocked statement. A DB commit that wins
   remains authoritative even if cancellation makes the caller receive an error.
   Document that server cleanup/session lock release may await blocked statement
   unwind; release only owned fixture blockers before waiting for exclusion.
6. On ordinary completion release exactly the acquired old lock and close the owned
   connection. Failed cleanup prevents success; discard the owned socket. On task
   abortion/dropped future the owned connection must not escape still locked.
   Subsequent retries derive truth from DB progress/current reference, not a file.

Required independent expected fixtures and exact named proofs:

- NULL/other binding, missing membership and changed old reference require actual
  revalidation; current matching binding skips without writes. Malformed claiming
  current evidence refuses. Missing old reference preserves converted authority.
- Old writer exclusion before BEGIN sees its just-committed reference; retain the
  R29 true-wait stale-snapshot control as regression. Active old writer refuses
  promptly, with no canonical/progress changes or unowned lock release.
- Source→bridge→Ready→details+bound progress commit and rollback together. Observer
  sees none before commit. Actual token and task-abort cancellation after writes
  roll both back; blocked MARKET token returns promptly with prior state intact.
- Commit-before-report cancellation/retry uses the committed binding without a
  duplicated conversion. Newer V1/overlay facts survive old revalidation.
- Compaction-only chunk/ordinal changes force revalidation while preserving field
  witnesses/timestamps. No old source/chunk/overlay removal. Commerce deferral
  preserves an existing old/NULL marker and creates no marker for a new record.
- Unknown/stale/free0/marketcap/overallcap ledgers refuse before publication. Use
  exact strict loader/shared admission, no invented fixture budget or allowance.
- Only invocation-owned socket/locks are cleaned. Prior caller settings/outer
  transaction refused, no application grants/activation. Reacquiring old exclusion
  after a failed/cancelled call establishes eventual own-backend cleanup.

Resource limits: generated synthetic fixtures only, <=64 source records and <=2MiB
encoded/decoded per artifact, reports<=64KiB. One owned IsolatedPostgres at a time,
256MiB20ms inode-deduplicated periodic bound,240s timeout per named proof. Sampled
bounds are not absolute transient peaks. No live DB, real report/source/history,
spool or server lifecycle. Use isolated worker build outputs, check free disk and
keep artifacts bounded. Select only exact named tests; no inherited broad suite.
Run strict focused Clippy without new lint suppressions, cargo fmt --all and diff
checks. Retain exact commands/results, source/test hashes and sanitized transcripts;
no unretained red/green claim. Worker commits only owned files, clean remainder or
explicit pending wiring, deviations/escalations/limitations, integration notes.

Lead integrates dependency-first, applies wiring and validates combined commit,
then obtains independent cross-boundary review. Operator command, full commerce,
backup/restore, capacity/cutover remain later gates. No live-load approval inferred.

Lead clarification after dispatch: “Prior caller settings/outer transaction
refused” refers to the enumerated non-idle transaction and already-owned advisory-
lock context; it introduces no additional predicate for arbitrary layout,
search_path or default_transaction_read_only settings. The supplied dedicated
socket is consumed and closed, never returned for caller reuse. Use the existing
auditor's pinned lookups and safe owned-session settings needed for the operation;
do not silently disable read-only to make writes possible or invent a new setting-
based activation/grant policy. A read-only conversion attempt can safely fail at
its required write, preserving old state. All stated input/authority/locking rules
and exact atomicity/cancellation proofs remain required.
