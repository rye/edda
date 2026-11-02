# S10: independent physical directory diagnostics v1

Lead-owned bounded assignment, not a production schema decision. Reuse the existing
S checkout and preserve its S1–S9 history/clean baseline. Verify dispatch plus
original1d813ca, canonical7a4c3c6, runtime92a0a78, R33 and integrated S9 ancestry.
No implementation until this exact brief/helper/fixture gate passes independent
review. Escalate incompatible interfaces rather than changing shared behavior.

## Scope, ownership and evidence

Compare the current representation with TWO independent diagnostic layouts:
compact physical keys with separate heaps; fused heap with current text keys.
Never combine the alternatives, narrow dump-wide scope, reduce precision/support,
truncate digests, intern assumed timestamps, or present a fit forecast. The fixed
236990713146-byte overall ceiling and single1GiB market allocation remain unchanged.
No production DDL/migration, runtime SQL/API/codec/admission/role/source-fingerprint,
backup or activation change is authorized. No source/report/private payload access,
original-source scan/copy/retirement, VACUUM, REINDEX or live SQL/server management.

Worker owns only new crates/edda-galaxy/src/tiered/physical_cost_tests.rs and bounded
sanitized aggregate evidence<=40KiB. Lead gate evidence is bounded separately at
24KiB, keeping the combined diagnostic package<=64KiB. Lead integrates its sole validation
wiring: append the following to the existing import_storage_tests.rs (already a
test-only child of storage), with no other edits to that file:

```rust,ignore
#[path = "physical_cost_tests.rs"]
mod physical_cost_tests;
```

This grandchild can reuse private DirectoryRecord::new, descriptor and directory
without touching runtime storage.rs or retained-conversion binding inputs. Worker
may leave exactly that inventoried patch uncommitted; report it losslessly. No
root module/Cargo/contract/helper changes, nested agents, reset/rebase or new checkout.
Required shared changes return to lead. Supply focused commits, commands/results,
resource/cleanup evidence, deviations and limits. Skipped tests are not passed.

Read-only S10 intake is accepted as diagnostic direction only. At10000 worker
identities, directory/evidence/descriptors total7331840 bytes, with directory
ordinary indexes3432448 and evidence heap2138112. Individual-index allocation was
not measured there; source descriptors are only49152 bytes. No column-level
physical attribution, timestamp-spelling cardinality or population forecast exists.

## Reuse and diagnostic read bridge

Reuse current typed baseline writer, DirectoryRecord::new evidence encoder,
descriptor interning, shared merge::directory/Fact::reconcile and the unchanged
directory reader. Do not duplicate evidence reconstruction or invent a winner rule.
Preserve full32-byte raw witnesses, original clock spelling, independent stamps,
all exceptions/support, and source_coordinates as its existing JSONB STRING holding
a complete numeric-preserving Fact<Value>. Ordinary numeric JSONB is not equivalent.

Avoid a runtime decoder extraction solely for these experiments. Each alternative
uses a separate OWNED disposable database migrated normally to41 and audited before
diagnostic DDL. Rename its EMPTY current system_index/directory_evidence tables;
their existing FK objects remain attached to those empty OIDs. Create private
edda_cost tables, then owner-only compatibility READ views at the two former names,
projecting the exact column names/types expected by storage::directory. Source
descriptors remain the actual existing table. This lets the existing joined decoder
read alternative rows without changing production code or source/binding hashes.

These views are ONLY a fixture adapter. The diagnostic database intentionally
fails audit_tiered afterward; assert refusal. It is not a registered schema,
migration, supported writable view contract or activation target. Do not call normal
production writers after view installation. Alternative writes target only edda_cost
and the existing descriptor helper, in real outer transactions. No app grants are
provisioned. Keep schema usage closed to PUBLIC. Missing original data must not be
invented or copied from another database outside this owned fixture.

If this unchanged-reader bridge cannot express an exact model, stop that model and
report the concrete issue; do not extract/replace a competing decoder independently.

## Exact independent layouts

Reference: current two tables and indexes, using ingest_index_batch_tx with real
outer commits. Keep current world/text game_id keys and all native evidence fields.

Compact keys: two edda_cost tables with the same non-key columns, checks, descriptor
FK and geometry/name indexes as current. Change ONLY world to checked smallint
(Live0,Legacy1,Unknown2) and address to bigint containing the bijective full-u64 bit
pattern. Reuse address_bits/address_from_bits for this TEST encoding. Its existing
production contract reserves it for Seen; this assignment grants no production
reinterpretation. A diagnostic view decodes negative bits by exact NUMERIC addition
of18446744073709551616, then canonical decimal text/game_id; nonnegative values
decode directly. No float/signed truncation or lexical aliases. The two physical
tables retain composite PK and evidence→directory FK on the coded columns. Invalid
world codes/NULL keys/collisions and short witnesses must refuse atomically.

Fused heap: one edda_cost table with current text world/game_id keys and exactly
world,address,name,x,y,z,base_source,base_record_sha256,base_observed_seconds,
base_observed_nanos,base_original_timestamp,exceptions,source_coordinates. Keep one
composite PK, descriptor FK, all original non-key checks, name B-tree and XYZ GiST.
Both read views select the appropriate column subsets from that same row. Required
directory/evidence presence must remain coupled. Do not also compact keys or add
an intern table. Wider-tuple update/TOAST/WAL effects must remain visible.

All layouts reuse the existing padded cube_enlarge(cube(ARRAY[x,y,z]),
0.0009765625,3) index expression and exact subsequent geometry predicates. Compare
name candidates under the same PostgreSQL lowercase/collation rules; do not replace
them with Rust casefolding. Compare public identities using canonical World/u64
ordering/sets, never leak signed physical ordering. No detail membership is created.

## Shared synthetic inputs and transitions

Consume tests/fixtures/directory-physical-cost.json unchanged. Lead pure proof binds
complete generated raw strings/digests, all3world codes and four unsigned boundary
addresses; independently stamped precision/year1/null-clock and equivalent support
vectors are mandatory. Their raw digest scope is generated complete object bytes,
not an observed real artifact. Supply None for artifact SHA, never invent upstream
provenance. Fresh explicit year1 is a supported timestamp under the current source
contract; do not apply the retained legacy synthetic-sentinel rule to it. Null or
missing clocks remain unknown. Use all five vectors in each world first (15observations/12identities),
then885 deterministic distinct headers at addresses1000..1884, world cycling in
Live/Legacy/Unknown order. Total initial900 observations/897identities. Vary names
and finite negative/boundary XYZ deterministically; total original AND typed
encoded input across this run must each remain<=2MiB.

Then apply exactly100 updates/replays to existing keys, including shared-vector
identities. Freeze their deterministic order in the test and emit its fingerprint.
Include stale name/newer coordinate, newer name/stale coordinate, exact replay,
equal normalized clock/value with distinct witness support, conflicting ties,
precision-sensitive coordinate evidence and unknown/null clock cases. Use the SAME
1000-observation stream in every layout; never omit a failed record or successful
subset. Reuse shared reconciliation before alternative encoding. Preserve prior
facts on rejected/deferred writes; no timestamp borrowing or value-hash tie rule.

Use normal1024-record/8MiB batch bounds and real outer BEGIN/commit. Initial900 and
churn100 are separate measured phases, with cumulative100/900 and post-churn
readback. Alternative SQL and reference bulk paths differ: report timings with
clear boundaries, NOT a direct optimized-throughput comparison. Verify every
distinct expected identity at every checkpoint through the unchanged decoder and
canonical serialized facts, including source-coordinate numeric tokens, negative
zero, full raw hashes, independent clocks/original spellings and support unions.

Prove native name/cube candidate plus exact-distance set equality, all unsigned
boundaries/world separation, model FKs and no invented membership. Controlled
outer rollback/cancellation after both directory/evidence writes must expose no
partial committed model, followed by successful exact replay. Include an old/new
reader barrier; experimental results do not substitute for production chunk
transition/concurrency acceptance. Failed rollback/deletion is not physical space
reclamation; measure any remaining allocation and WAL.

## Seen staging control (not a third canonical proposal)

Within separate edda_cost controls, create identically shaped LOGGED and UNLOGGED
Seen/lease clones INCLUDING current0040 flags/checks/indexes. At most1000 generated
scratch identities per clone; <=2MiB total encoded control input. Measure heap,
index and init/FSM/VM/main fork allocation, persistence flags and WAL separately.
UNLOGGED is not zero disk; an empty measured table cannot predict populated cost.
This does not change the existing recovery rule: lost scratch rebuilds from source,
while logged run/witness authority remains required. No new source run is published.

## Accounting interface, output and resource bounds

Reuse lead footprint::Monitor and snapshot_scoped(db,&owned_pg,schemas). The latter
accepts only distinct nonempty subsets of edda_galaxy_v1/edda_market/edda_cost.
Its opt-in relation_file_allocated_blocks_bytes map attributes each real table,
index and TOAST object plus main/FSM/VM/init/other fork blocks; this is the SAME
storage as grouped totals, never an additional charge. Shared snapshot default
output/namespace scope stays unchanged. Logical pg_total_relation_size/column-size/
text lengths are crosschecks/diagnostics, not allocated-block substitutes.

Run one owned IsolatedPostgres at once, <=256MiB logical/allocated cluster with20ms
monitoring, <=240seconds per EXACT named proof. Multiple generated databases in
that one cluster are allowed; no live defaults/DSNs or another app server. Start
monitoring after fixture startup and label the unobserved startup/transients.
Assert owned cleanup and recheck free space. Bound worker aggregate evidence
(all diagnostics/transcripts/provenance combined)<=40KiB; including the lead gate,
the entire diagnostic package remains<=64KiB. No row names/coordinates/
source contents in output; aggregate only. Generated inputs are not representative.

Measure migrated-empty, model-DDL baseline, initial and churn allocation separately:
focus heap/index/TOAST/individual-index/forks, descriptor costs and other fixture
relations visible. Record row/input/distinct/repeated counts, source/exception/
coordinate/clock-null counts, timestamp-spelling cardinality and byte lengths,
aggregate pg_column_size/row sizes and name lengths. Those do NOT decompose exact
physical bytes per field. Report generated WAL LSN deltas (may include background),
allocated WAL files, whole-cluster sampled peaks, monitor counts, free space and
unchanged index definitions/validity. Retain original tables/empty overhead in
accounting; a diagnostic view adapter must not silently subtract it from cluster
cost. No forecast, sum-of-independent-savings, fit or physical-reclaim claim.

Suggested exact names, each ignored and run separately with isolated build paths:

```text
tiered::storage::import_storage_tests::physical_cost_tests::directory_layouts_preserve_facts_and_measure_cost
tiered::storage::import_storage_tests::physical_cost_tests::seen_persistence_control_measures_all_forks
```

Strict galaxy all-target Clippy, fmt and diff checks are required. No blanket PG
or inherited unit invocation. Promotion requires lead integration and independent
review, then a separate production decision covering ALL referencing FKs, storage/
read/query role boundaries, shape/migration/coverage/backup/source-binding version,
consistent catch-up and old/new/WAL/rollback coexistence. This experiment permits
none of those production changes or substantial load/activation/retirement.
