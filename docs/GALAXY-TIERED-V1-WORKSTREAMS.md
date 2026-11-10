# Historical bounded V1 implementation assignments

Consolidated into main on 2026-11-09. No assignments below are currently active;
continue work in the main checkout. Retained briefs explain existing code and
evidence, and do not authorize new workers or worktrees.

Owner: lead integrator. Contract/slice baseline:
`92a0a7862c92e3ae5c3b3c3fecc3df3074120cfc`, independently passed in round 7.
Original baseline: `1d813ca0268a27ebc2cb210daed9b5c6966cb622`; original contract
commit: `7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5`.

Each worker starts from the lead's dispatch commit containing these assignments
and verifies all three ancestors plus actual HEAD and clean tracked/untracked
status. Dirty parent edits are not inherited. The lead integrates focused commits
into tiered-galaxy-v1-integrate dependency-first; no worker merges to the original
checkout, activates applications, or changes source artifacts. At most three
implementation workers run alongside the lead.

Read the original handoff, accepted decisions, CONTRACT.md, SOURCE-MAPPINGS.md,
shared Rust types, SQL identities and common fixtures before editing. Reuse the
existing Rust parser/import foundations, canonical reducers/codec, SQLx boundaries
and owned PostgreSQL support. Tabs and cargo fmt --all are required.

Frozen decisions: dump-wide directory with region-18 details; one market store,
LRU and commodity resolver; approved market cap 1,073,741,824 bytes; overall cap
236,990,713,146 bytes. Commander/non-market file authorization remains. Old EDDN
scope, name-resolution projection and non-market writers stay active and unchanged.
Markets never enter detail payloads/extensions. Historical SQL is immutable.

Workers must not independently change identity, schema, units, provenance,
visibility, reconciliation, coverage, retention, locking or existing public APIs.
Propose any such change to the lead with consumers/tests first. SQL changes are
proposals, never independent migration registration. Lead records accepted changes
in contracts/fixtures and notifies affected workers before dependent work proceeds.

## S: spatial detail storage

Objective: expand the proven leaf writer into atomic octree subdivision and
complete chunk pack/unpack, retaining the same canonical semantics and snapshots.
Add the narrow index-only write operation below so import stages can commit index
coverage without requiring body canonicalization. Existing retained trees survive
an index-only update and move atomically if their retained directory position moves.
A new indexed-only system never acquires an invented empty detail tree.

Owned files: crates/edda-galaxy/src/tiered/storage.rs, codec.rs; new focused spatial
helper and tests under that directory. Propose root module wiring to the lead;
do not edit lib.rs, read.rs, adapter.rs, migrations or shared contracts. Existing
public ingest_details/set_packed signatures remain. The lead authorizes this
additional signature using already frozen directory types:

```rust,ignore
pub async fn ingest_index(
    db: &mut PgConnection,
    entry: &DirectoryEntry,
    evidence: &DirectoryEvidence,
) -> Result<()>;
```

Use the existing private guarded transaction, directory/root/chunk lock order,
external bounds and metadata, source-json-v1 codec, count/size/depth limits and
whole-system membership. Resolve leaf membership after root locking; split and
coordinate moves publish atomically. No merge or global generation machinery.
Preserve legitimate exceptional systems; unsplittable overflow remains explicit.

Required tests: shared semantic/adapter fixtures, unsigned/world boundaries,
indexed-only versus retained-detail moves, multi-level splits and external bounds,
read paused between lookup/retrieval, pack/unpack and split rollback/cancellation,
competing writers, exact membership and FK checks, logical/encoded size limits.
Do not replace the real small-slice proof with mocked SQL.

Dependencies: passed baseline only. Read façade consumes membership/leaf state;
propose any changed reader assumptions to the lead. Import integration consumes
ingest_index only after its focused commit is integrated and validated.

## P: bounded read-only preflight and narrow source projection

Objective: implement a standalone galaxy-preflight binary using the existing
strict streaming parser and pinned actual-coordinate classifier. It must inspect
an existing artifact without importer adoption/locks, SQL writes, checkpoint
mutation, source replacement, downloads, or a converted full copy. Worker tests
use synthetic files only; the lead coordinates the single full-source scan later.

Owned files: apps/edda-galaxy-sync/src/bin/galaxy-preflight.rs, focused preflight
helpers/tests, parser.rs and that application's Cargo.toml if required. Also owns
crates/edda-galaxy/src/tiered/adapter.rs only for the exact narrow projection below
and tests in a new focused file; do not alter proven full-adapter semantics without
lead agreement. Propose root module wiring to lead. Approved additive signature:

```rust,ignore
pub fn spansh_directory(
    raw: &Value,
    world: World,
    artifact_sha256: Option<&str>,
) -> Result<(DirectoryEntry, DirectoryEvidence)>;
```

It shares actual identity/name/XYZ/provenance/time/precision rules with the full
adapter, without requiring valid/converted bodies. Use the exported transformation
constant. Parser APIs may gain record metadata (exact original object byte count,
ordinal and scoped digest) while preserving current callers and strict duplicate
key/framing/depth/size rules. Do not label reserialized bytes raw source bytes.

Required command arguments: explicit source, expected byte length/SHA-256,
report destination/bound and bounded identified sample policy. Version reports
bind classifier/parser/transformation/contract and artifact identity/stat evidence.
Hash compressed bytes while decoding; verify parser framing, gzip CRC/container
EOF, trailing data and final artifact identity. Counts distinguish scanned,
selected region-18, outside, invalid/unlocated, exceptions and measured bytes.
Preflight is not an import and must never publish database coverage. Uniqueness/
duplicates are explicitly unverified unless actually measured with bounded state.
Report exact definition of selected original source bytes and decompressed bytes.

Total reports plus samples: at most 16 MiB; maximum 128 identified samples, with
an explicit per-record parser cap and no hidden second converted copy. Refuse
existing report output rather than overwrite evidence. Synthetic tests cover
bad/truncated gzip, CRC/JSON EOF, trailing bytes, invalid/unknown coordinates,
classifier boundaries, original byte counts, bounded output and partial reports.
No full payload scan, live DB query, or source adoption is delegated.

Dependencies: independent of S's storage implementation. Expose measurement
commands/results, not an unmeasured regional capacity forecast. The lead owns
shared measurements and substantial-load approval.

## M: database market lifecycle and one commodity resolver

Objective: implement the shared SQL market lifecycle against the frozen tables
and reference reducers, independent of transport/file capture and application
activation. Handle commodity plus auxiliary inventory, context/position, dedupe,
receipt times, exact head selection, 30-day age, earlier LRU, gap markers and the
approved total cap. Accept already resolved world/system identities; never resolve
through the global directory in a way that widens old EDDN admission.

Owned files: new crates/edda-galaxy/src/tiered/markets.rs and market-focused helpers/
tests only. Root module/lib.rs/API/MCP/companion wiring, migration registration,
grants and old-writer cutover belong to lead. Do not edit contract SQL; propose
changes with tests. Do not create another source/visibility query branch or pool.

The worker may define backend-only report types and propose these internal
operations for lead integration: ingest a bounded slice of CommerceObservation;
maintain expiry/eviction; execute CommodityQuery through one semantic current view.
Existing external query signatures/response compatibility remain frozen. Use
MarketHead/MarketContext/MarketClock rules, not a new ranking implementation.
No names or transport identities in snapshot identity; no history fallback after
zero/empty/unknown/evicted current stock. Resolve heads before filtering/limiting
in any spatial/sparse optimization and preserve supported location timing.

Measure every owned market relation/TOAST/index allocation without double counting.
External latest/history/staging/backup allocations come from the lead's verified
filesystem ledger and must be charged too; never assume zero for unknown charges
or call a payload-only measurement a complete cap. Use the fixed 1 GiB allocation,
64 MiB in-flight reserve, 2 MiB snapshot and 8 MiB batch limits and bounded head
markers. Serialize mutation/eviction, recheck allocation after writes, stop/refuse
on stale accounting or reserve/head/overall-headroom exhaustion. Rollback/delete
cannot be treated as immediate filesystem reclamation. No absolute quota claim.

Required tests: shared October18/November1 fixture for market4374738435; positive,
zero, empty, unknown, replay and name variation; exact expiry and clock rollback;
eviction/no-resurrection including delayed source replay; gaps, context relocation,
world separation, payload dedupe/support caps, budget refusal/peak allocation and
bounded marker cleanup. Compare query results to an exhaustive oracle before
filter/LIMIT. Test restricted bookkeeping grants using only owned fixture roles;
final application role audits remain lead integration. No transport/private-file
payloads are read; all data synthetic. No live database or application activation.

Dependencies: passed canonical/SQL baseline. Sources/transport and directory
creation hooks are integrated by lead, not inferred by this worker. Complete
physical churn measurement is evidence for the load plan, never a fit forecast.

## Shared resource limits and delivery

All PostgreSQL fixtures must use IsolatedPostgres ownership controls: unique data,
socket/port, database and credentials; at most one cluster per worker, 256 MiB
periodic footprint cap, at most 180 seconds per focused test. No Edda server or
live PostgreSQL lifecycle action. No fixed live ports/credentials or reused app
databases. Clean up only owned resources. Cap new retained test reports at 2 MiB
per worker (P has its separate 16 MiB report/sample cap). Recheck filesystem space.
Periodic checks are admission, not absolute quotas; preserve in-flight allowances
and state residual risks. Cargo shared cache writes may need sandbox approval.

Deliver focused commits only, exact baseline/contract ancestors and validation
commands/results, limitations, deviations/proposals, and dependency/integration
notes. Skipped/unavailable tests are never passed. The lead alone merges accepted
work, reruns combined validation, updates requirement-to-test status and operator
commands, and requests substantial live-load approval with measured counts/space/
recovery. Source retirement and server restarts remain separate operator actions.

## Accepted follow-up decisions (lead)

M2 reuses the existing market checkout. Numeric market extensions use the same
source-json-v1 rule: wrap each source namespace Value as
`{"encoding":"source-json-v1","value":"<serialized original JSON>"}` in physical
JSONB; commodity names and typed stock/demand/price fields remain direct JSONB.
Encode commodity-root and per-commodity extensions; decode before canonical hashing,
head reconciliation, history or query responses. Auxiliary payloads use that wrapper
for their entire source-specific Value. Enforce logical and encoded snapshot/batch
caps and count encoding overhead. Never hash physical encoding or expose wrappers.

Auxiliary kinds use MarketClock::classify_observation and compare_observation_rank,
the same kernel used by commodity heads/facts. Bind world/market/kind before rank;
digest is semantic_hash((location, original canonical Value)). Missing/null auxiliary
payloads defer, never manufacture empty observations. Unknown-time/future/expired,
equivalent-support caps and evicted replay rules remain identical. Current/history
may expose all snapshot kinds, but the single commodity query filters commodity
heads only. Context names stay outside snapshot identity.

Add explicit optional receipt clocks keyed by source digest. Known original
captured/received clocks must be normalized and retained, never used for stock
freshness; absent capture remains unknown. Preserve earliest known receipt evidence
on equivalent replay rather than overwriting it with a later backend processing
clock. Return expiry/eviction keys needed for the lead's one-pool file cleanup;
do not delete original live files. Directory creation and old-writer hooks remain
lead-owned. Numeric-extension and auxiliary ordering decisions require no new budget
or visibility choice.

P2 reuses the existing preflight checkout. Before the single real scan, extend the
tool to sample across the whole traversal, avoiding dependence on a biased prefix:
hash-ranked bounded regional raw samples plus a separately bounded narrow-index
header sample. Retain the 16 MiB total report ceiling and 128 whole-record sample
cap; narrow index projections may retain up to 10,000 identified rows within their
own byte allowance inside that same total. Report size/byte exclusions explicitly;
this sampling never certifies representativeness or capacity. Keep first-selected
available only as an explicitly biased diagnostic option.

Coordinate counts are independent of projection validity: scanned equals regional
XYZ + other valid XYZ + invalid/unlocated XYZ. Valid coordinates outside the map
are other/unclassified, not invalid for the dump-wide index. Separately report
index-projection eligible/rejected counts and regional records eligible for detail
conversion (which remains unverified). No import coverage is published.

Reuse generic gzip-stream behavior: concatenated gzip members are allowed only
when their combined decoded bytes form the one strict JSON array; validate every
member CRC/EOF and reject trailing decoded/invalid compressed data. Add a deterministic
source-path replacement fixture. Record elapsed time and bounded progress metrics.

Avoid reserializing every complete system solely to obtain its directory witness.
The lead approves this additional source-specific signature using the strict parser's
complete original-record digest (not the digest of a projected header):

```rust,ignore
pub fn spansh_directory_with_raw_digest(
    raw: &Value,
    world: World,
    artifact_sha256: Option<&str>,
    raw_record_sha256: &str,
) -> Result<(DirectoryEntry, DirectoryEvidence)>;
```

It preserves existing field/time/coordinate semantics and labels provenance
RawRecordBytes. Existing Value-only adapters keep CanonicalSourceJson. The caller
must supply the parser's complete record witness; projected index samples retain
that original record ordinal/digest alongside the minimal source header. Synthetic
tests must compare projection values/clocks and distinguish digest scopes.

## S2 bounded import composition

Owner S, same existing checkout. Lead retains importer/checkpoint implementation,
schema registration and shared exports. Consume the explicit typed transaction
and 1024-row/8 MiB batch contract in CONTRACT.md. Add `ingest_index_tx`,
`ingest_details_tx` and `ingest_index_batch_tx`, preserving idle-only connection
APIs. Own storage.rs and a focused import_storage_tests.rs only. No SQL/migration,
query, provenance, public contract or directory policy changes. Escalate any
required shared change to lead before implementation.

Prove an outer checkpoint marker and canonical index/details commit or roll back
together, including cancellation after nested writes. Test repeated/conflicting
IDs within/across batches, stale geometry, retained details, unsigned/world keys,
mixed source descriptors and input bound refusal. Compare fast/all-new and normal
reconciliation results. Add a bounded 100/1000-row diagnostic, report actual
commands/timings/allocation without capacity extrapolation. Owned disposable PG
only, 256 MiB/180 seconds; no real source or live connection. Return focused
commits, exact validation and any uncommitted root-export wiring separately.

### Lead market transaction composition

`markets::ingest_tx(&mut Transaction, inputs, now, charges, optional_receipts)` is
the compiled companion to the three typed storage APIs. It uses the same bounded
validation/reducers as connection-owned market ingestion and releases a nested
savepoint; only the caller's outer commit is durable. An importer must acquire
MARKET_ADVISORY_LOCK before directory/root locks and retain it through checkpoint
commit. The helper refuses an existing directory lock without the market lock
before waiting for another lock. On required SQL/storage/admission failure the
importer rolls back its whole batch, never checkpoints only a subset of operations.
Expired/future/unknown observation dispositions remain explicit market outcomes.
The existing connection API still requires idle and owns its complete transaction.

The owned composition fixture commits/rolls back index, selected details, markets
and checkpoint marker together, and cancels an actual task after market savepoint
release before the outer commit. Reverse lock ordering is explicitly refused.
This interface permits importer implementation after the source-deferral/recovery
contract is completed; it does not by itself claim importer/EOF acceptance.

## P3 bounded physical report measurement

P continues in its existing checkout at merged lead baseline 5e9bc46. Own a new
ignored integration measurement test under apps/edda-galaxy-sync/tests only.
Use explicit owned PostgreSQL (256 MiB/240 seconds), default synthetic 100/1000
headers, and optional bounded verified preflight-v2 report samples. Never open
source paths from reports. Validate report versions/integrity and sample raw
digest/length/ordinal witnesses. Reject partial/tampered/incompatible inputs.
Measure directory/evidence/descriptors, packed/unpacked domain tables, all market
relations, WAL and sampled allocated cluster peaks, with actual elapsed metrics.
Keep deferred conversion/admission and sample size exclusions explicit. No sample
representativeness or capacity claim. No real report run is delegated before the
lead's one full-source pass completes. Lead owns source measurement coordination.

## M3 source-specific market adapters

M continues in its existing checkout. Own new market_adapters.rs and focused tests
only; propose root exports as an exact uncommitted validation patch. Lead owns
transport/file cleanup, activation, grants, migration and shared API integration.
Consume canonical market types, shared rank/clock/codec and existing symbol/world
helpers; do not change them. Approved additive interfaces:

```rust,ignore
pub fn companion_market(raw: &Value, location: SystemKey, raw_sha256: &str)
    -> Result<Vec<CommerceObservation>>;
pub fn eddn_market(envelope: &Value, location: SystemKey, raw_sha256: &str)
    -> Result<Vec<CommerceObservation>>;
```

The caller supplies an already resolved system identity. Companion resolution
uses authorized original observation context, never today's commander position.
EDDN resolution/admission uses the existing old scoped resolver, never the new
dump-wide directory to widen old name admission. Explicit supplied SystemAddress
must agree. EDDN uses the existing header gameversion world classifier and must
match the supplied world. Unknown remains a separate world; no default to Live.
Unsupported/test schemas return no observations; malformed supported payloads
defer via error. No SQL, name lookup, ingestion, receipt-time freshness or current
location guessing occurs in these adapters.

Commodity/3 uses message marketId, timestamp, commodities, stationName/type/access;
companion uses MarketID, timestamp, Items, StationName/StationType. Stock/supply,
Stock, demand/Demand and buyPrice/BuyPrice/sellPrice/SellPrice are unsigned known
values, zero distinct from unknown. If two recognized stock aliases are supplied
and disagree, defer. Normalize commodity symbols with the existing helper and
reject duplicate normalized names. Missing/null lists emit no snapshot; explicit
empty lists are authoritative empty. Display metadata goes only to context.
Each snapshot location is its source observation system, with location context
stamped by the same actual observation time. Keep unsupported payload fields in
source-namespaced market extensions, including numeric values; known credentials,
collector/commander identifiers and unrelated envelope headers are excluded.
No market content enters regional detail extensions. Preserve original time,
schema/source/transformation/path and complete caller-supplied raw digest in
Support; no captured/received clocks are invented. Receipt clocks travel separately.

Required fixtures: market 4374738435 October18 versus November1 across Spansh,
EDDN and companion through the one authorized existing commodity entry point,
newer zero/empty/unknown stock and delayed replay, casing/symbol/u64/world/alias
conflicts, extension numeric exactness and no credential/context leakage. Use a
controlled relative clock and explicit owned PG fixture 256 MiB/180 seconds;
pure adapters must also test missing/null/empty and malformed inputs. Report any
missing source mapping to the lead before changing shared semantics. No actual
private files or live services are inputs. Return focused commits and validation.

## P4 measured external allocation ledger

Owner P, same checkout; lead owns registration, activation and wiring old/new
writers. Own new standalone `galaxy-ledger` binary, ledger helpers and tests only.
Read/reuse budget.rs and the P3 inode/fork accounting before proposing alternatives;
do not change the existing budget/import/queue modules or shared market types.
Consume the existing strict `VerifiedCharges` interface. No schema/grant/identity/
retention changes. Escalate missing shared capabilities to the lead.

The CLI requires an explicit database and declared overall/source roots plus
latest/history, staging and retained-market-backup roots. Empty categories must be
declared explicitly, never silently assumed zero. Require a source/artifact root
so hardlinked source storage is included. Discover the selected PostgreSQL data
directory, external WAL target and tablespaces from metadata, and account the
entire cluster conservatively. Unknown/inaccessible/missing declared costs fail
closed. Inspect symlinks; refuse unaccounted targets rather than omitting them.
Read metadata only, never source/companion payload bytes. No download or adoption.

Walk allocated inode blocks including directories; deduplicate `(device,inode)`
across every root/category. A hardlinked inode is charged once overall and once
to the market allocation if any alias belongs to a market category. Conflicting
market categories must have a deterministic recorded priority (backup, history,
staging) so aliases are not counted twice. No filesystem allocation is reclaimed.

Measure SQL market relation fork allocation using the existing backend function,
including heap/TOAST/indexes. Also measure their physical files/forks/segments via
PostgreSQL relation paths. For conservative accounting, the market charge is the
larger of SQL fork length and physical allocation. Charge any physical excess to
staging so the backend's existing SQL measurement is not understated. Charge
PostgreSQL query-temp files and shared PostgreSQL directory blocks conservatively
to market staging; include these same inodes only once overall. External market
files are charged by category. Never add the whole PG directory and its relation
sizes again to the overall total.

Let F be the deduplicated overall filesystem allocation, D the physical market
relation-file allocation, E the external market allocation including directory and
query-temp inodes (excluding the physical-minus-SQL delta). Publish
overall_other = F-D-E + explicit remaining-download reservation + 20 GiB margin.
The backend separately adds SQL market bytes, physical-minus-SQL delta if positive,
and E. Thus overall accounting is conservative even for sparse relation files.
Require explicit remaining-download reservation, including explicit zero. Keep
the fixed overall ceiling 236990713146 and one market cap 1073741824 unchanged;
the backend additionally reserves its existing 64 MiB in-flight allowance.

Bound traversal by entries/runtime and reports by bytes. Refuse publication if a
scan cannot produce fresh charges within an at-most-60-second window measured
from the actual database start clock. Use a producer-owned publication lock and
atomic fsync/rename. Provide one-shot operation and bounded interval operation
with cancellation; no process may be started automatically by the implementation.
Capture both before/after SQL allocation and filesystem free space conservatively.
Reports must state this is periodic admission, not a coherent filesystem snapshot
or absolute quota; concurrent/out-of-band growth, WAL and in-flight writes remain
risks. No producer may claim other processes participate in its publication lock.

Required tests: aliases across roots/categories, directory allocation, symlink and
inaccessible/unknown-cost refusal, actual PostgreSQL relation/TOAST/index/fork
accounting, sparse files, no double-counted WAL/tablespaces, stale/oversized ledger
publication refusal, cancellation and fixed cap/margin/reservation arithmetic.
Only owned synthetic filesystem and PostgreSQL fixtures, 256 MiB/180 seconds.
No actual source/history/live database or server management. Return focused
commits, exact validation and limitations. Live refresh/loads are not authorized.

## S3 independent all-new directory fast path

Owner S, same checkout; own storage.rs and its focused import_storage_tests.rs.
Lead technical decision: after directory exclusion proves every batch key is new
and distinct, the index-only batch may insert directory/evidence/descriptors and
return before root/leaf/chunk lookups or locks. It cannot have retained membership
to move, and pack/unpack on other systems cannot make a new key exist while the
directory lock is held. Thus this branch changes no chunk authority or membership.
Retained/repeated batches keep the existing source-ordered reconciliation and
sorted root/cell locking. No other lock or public API changes are authorized.

Demonstrate a new index batch can commit while another connection holds an
existing detail root's lock; neither its packed authority nor membership changes.
A batch touching retained details must still wait/refuse/cancel safely under that
same exclusion. Run the full S1/S2 fixtures and scalar/bulk equivalence. Repeat the
bounded 100/1000-row timing diagnostic, excluding no phase silently and making no
capacity forecast. Only owned synthetic PostgreSQL, 256 MiB/180 seconds. No source,
live database/server, schema, queries, contracts or root exports need changes.
If any proof invalidates the stated decision, escalate rather than broadening it.


## S4 combined source-batch adversarial acceptance

Owner S; reuse the existing approved checkout, no new worktree. Dispatch baseline
is the lead commit containing this brief, with contract ancestors 7a4c3c6, 92a0a78,
79c3605, e188b1b and corrected composition 0259e5d. R17 independently passed the
corrected source boundary; full engine acceptance is still pending.

Own only a new source_batch_adversarial_tests.rs under crates/edda-galaxy/src/tiered
and focused evidence files. Propose the exact uncommitted cfg(test) module wiring
needed in import_batch.rs; do not commit root wiring or implementation changes.
No schema/API/identity/provenance/locking/retention changes. Escalate an actual
runtime defect to lead with a bounded failing reproduction before changing code.

Demonstrate the combined SourceWrite boundary through splits, stale coordinate
inputs, repeated identities and an already unpacked representation. Use generated
regional systems (vary Y to retain actual region18 X/Z) in bounded sub-batches,
with more than 1024 total leaf members to trigger a real count split. At least
selected witness systems have nested body/station details and extensions; verify
input-derived semantics, foreign keys, all membership/authority assertions and
exact first-read results after split. Do not construct an unbounded fixture or
exceed 1024/8 MiB per call. Preserve whole systems. Corrected market order is empty
market admission/lock, one source storage call, then actual commerce if present,
checkpoint and outer commit. If no markets, use explicit known-empty fixture
charges rather than fabricate unknown production charges.

A stale coordinate input must lose to newer directory evidence while retaining
old/non-omitted detail facts, including across source batch boundaries. An ID may
appear more than once with intermediate root positions; final membership must
match the reconciled position, no duplicate authority. Hold an actual repeatable-
read reader between membership lookup and detail retrieval while the combined
writer splits/moves/packs/unpacks; it must see its old committed snapshot or a
whole new snapshot, never mixed representations. Race an independent writer or
held root and exercise cancellation/rollback at a bounded deterministic barrier.
Keep prior reader availability and previous committed authority on failure.

Only explicit isolated synthetic PostgreSQL fixtures: 256 MiB periodic allocation
bound and 240-second timeout per proof, isolated data/socket/port/DB/credentials,
cleanup only owned resources. No real source/preflight/report/private payload,
live DB/server, process lifecycle outside fixture, grants, operator cutover or
nested delegation. Run named owned fixtures only, then focused Clippy/fmt/diff.
Return focused commits, exact commands/results, sampled allocation (not a peak or
capacity forecast), known limitations, contract deviations and integration notes.
