# S9 bounded directory measurement

Lead-owned assignment against the existing reviewed index contracts, not a schema
redesign. Originalbaseline1d813ca0268a27ebc2cb210daed9b5c6966cb622,
canonical7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5,
runtime92a0a7862c92e3ae5c3b3c3fecc3df3074120cfc. Source/bulk APIs and preflight
contracts are already reviewed; consume integrated lead dispatch containing this
brief. Verify actual checkout, ancestors, dirty inputs and retained S1–S8 commits.
Reuse the existing S checkout; no new checkout or nested agents.

Objective: measure CURRENT-SCHEMA directory allocation at cumulative100/1000/10000
retained report header records. No details/market conversion, source rescan, live
SQL, schema/identity/unit/provenance/coverage/retention/locking/grant/API/sourceFP
changes. Dump-wide index decision and both byte ceilings remain fixed. Worker may
report observations only, no extrapolation/fit forecast or region-only substitution.

Worker-owned: new apps/edda-galaxy-sync/tests/tiered_directory_measurement.rs and
focused sanitized aggregate evidence<=64KiB total. Lead supplies the compiled
additive report helper in tests/tiered_measurement/report.rs plus its pure tests;
consume it unchanged, escalating any required correction before editing. No root-module or Cargo wiring is needed.
Leave any uncommitted validation wiring inventoried; remove only the exact old
patch if already present in merged lead after verifying equivalence. Preserve all
other dirty/untracked inputs. Lead integrates focused commits dependency-first.

## Frozen helper extension

The lead helper keeps report::validate(bytes) behavior unchanged: <=1000 headers plus whole-record
validation/returned values for existing P3 tests. It adds exactly:

```rust,ignore
pub fn validate_headers_only(bytes: &[u8], maximum: usize) -> Result<Samples>;
```

Accept1..=10000 as the requested maximum. It returns all admitted headers up to
that limit and an EMPTY whole vector. Reuse one shared structural/statistical/
version/fingerprint/accounting/ordinal/rank/slot/witness validator; no second
independent parse of the report. No whole-record Value construction or detail/
market adaptation in this mode. Unused whole sample strings still get original
length/hash/object-frame and report-statistics checks; do not parse their nested
system/body/station content. Cross-sample ordinal/digest/size agreement remains.
Whole-record/header semantic correspondence is NOT re-established in this mode,
even where ordinals overlap; say so in the summary. The pinned whole-report SHA,
not an unauthenticated header digest, authenticates this retained measurement.
P3's old mode keeps its stronger whole-value/correspondence checks unchanged.

New summary must identify headers-only mode, returned count, no decoded whole
values and its narrower validation scope. Header complete-record hashes cannot
be recomputed from headers. A caller cannot assert fresh artifact authority merely
because the report repeats EOF/hash claims. Preserve all old validator tests and
retain the lead exact pure case for mode bounds, shared witness disagreement and
malformed statistics, and the explicit empty-whole result. Code-path inspection
confirms unused inner raw strings are not decoded; no unsupported-body canonical
validation is claimed. No broad inherited suite.

## Authenticated input and actual fixture permission

Only explicit actual mode may read this one public preflight report hardlink:

/Users/kristofer/.t3/worktrees/edda/tiered-galaxy-v1-integrate/.edda/tiered-v1/preflight-5e9bc46.json

Exact-byte SHA256:
a0f58abe2382834f083eea6147ea3df2f74b1049f9e4814e748273d281cfa0aa

Bound regular-file read<=16MiB plus overflow sentinel. Refuse symlinks/nonregular
files, changed opened/path identity/size/time, wrong SHA or incompatible report.
The deliberate report hardlink is allowed; never require linkcount1. Never follow
source paths from report contents, reopen original source, copy the report, or
write a converted copy. Require exactly10000 retained headers, hash-rank whole-pass
policy and no header size exclusions; fail rather than silently reduce the test.
Source uniqueness/representativeness remain unverified. This is auth of a retained
report, not a new source hash/EOF verification pass.

Use EDDA_S9_PREFLIGHT_REPORT with this exact path for actual mode; no default,
implicit environment fallback, alternate discovered report or synthetic fallback.
Synthetic mode uses generated<=1000rows/2MiB only and never reads that variable.
The actual fixture expressly permits<=10000 public headers/16MiB report; this does
not extend another worker's64-record fixture limit or authorize a live import.

## Physical proof and outputs

One owned IsolatedPostgres at a time. Migrate current schema, suppress payload
logging, snapshot migrated-empty baseline. Adapt only headers with the existing
spansh_directory_with_raw_digest using report's original full-record witness and
artifact claims. Preserve sample rank order; add100,then900,then9000records.
Partition by BOTH current1024-record/8MiB typed batch limits, use one real outer
SQLx transaction per batch, ingest_index_batch_tx then commit. Any adaptation/write/
commit failure fails the proof; no omitted-success subset. Do not inspect raw
regional samples, call detail adapters or create market observations/membership/
chunks. No VACUUM, REINDEX or claimed physical reclamation remedy.

At each cumulative phase record bounded aggregate measures:

- Sample record count vs distinct world/address identities, repeated occurrences,
  exact input replays, differing repeated inputs, name/coordinate conflicts; actual
  directory/evidence/descriptor rows. Repeated winners use shared Fact::reconcile,
  no private clock/hash tie rule. Distinct/all-new batch counts describe eligibility,
  not instrumented internal fast-path execution.
- Absolute baseline/current and deltas: index/evidence/descriptor heap/forks, TOAST,
  TOAST-index and ordinary indexes, separately; other migrated relations visible.
  Reuse inode-deduplicated footprint helper and SQL size crosschecks. Logical typed
  bytes/name lengths/clock-null/exception/coordinate-evidence sizes and descriptor
  sharing are diagnostics, never allocated-byte substitutes.
- Whole-cluster logical/allocated and WAL-file sampled phase/run peaks, sample
  counts, observed filesystem availability, WAL LSN differences separately labelled
  generated-WAL diagnostics possibly including background work.
- Existing index definitions/methods/validity/readiness/logical sizes; aggregate XYZ
  ranges/quantiles, cell occupancy, name byte/character quantiles, duplicate names/
  identities. Emit NO individual names/coordinates/source rows or payload SQL.
- Read every distinct committed identity via actual tiered::read AFTER commit:
  exact key/name/XYZ/time/support and exceptional coordinate evidence where present;
  no details. Fail if readback cannot finish within the declared budget. No sampling
  fewer identities silently. Source record hashes remain caller report witnesses.

Separate timings: authentication/parsing, adaptation, typed batch preparation,
outer BEGIN, full bulk call including guards/savepoint/constraints, outer COMMIT,
transaction wall, readback, allocation/diagnostics. Incremental+cumulative write
phase totals exclude setup/migration/report read/adaptation/readback/measurement.
Keep periodic monitor observer overhead acknowledged; no cold-cache or sustained
throughput claim. Do not infer population unique count or regional storage from it.

## Resources and validation

Each EXACT named fixture: one owned cluster<=256MiB logical/allocated,20ms periodic
monitor and240s timeout. Stop/refuse on bounds; sampled peaks are not absolute
transient caps. Source/report remains untouched; clean only owned cluster/resources.
No application server, live database, private history or queue access. Use explicit
isolated CARGO_TARGET_DIR AND CARGO_BUILD_BUILD_DIR; recheck df and keep outputs
bounded. Shared source/private payload SQL logging suppressed as existing fixtures.

Named ignored fixtures:
- directory_measurement_synthetic_1000
- directory_measurement_report_10000

Run separately with --ignored --exact --nocapture --test-threads=1. Exact new pure
helper checks and existing three report validator tests may run individually by
name; do not run inherited preflight10050 or blanket ignored suites. Strict focused
Clippy without new lint suppressions, cargo fmt --all/check and diff checks. Retain
exact commands, exit codes, immutable code/test/helper/report/binary hashes and
sanitized bounded transcripts/provenance. Skipped/unavailable tests are not passed.
If total evidence or runtime would exceed limits, stop and report, never silently
truncate or authorize bigger resources. Known P3 approximations remain historical.
Escalate cross-boundary assumptions before changes. Lead owns combined validation,
independent review, any forecast/optimization/capacity decision and load approval.
