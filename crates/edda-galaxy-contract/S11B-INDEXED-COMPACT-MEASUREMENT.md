# S11b: separately labelled compact read-compatibility experiment

Lead-owned bounded follow-up gate. The original S11 actual comparison FAILED its
entire 240-second deadline. Its unindexed Compact result remains unaccepted and
its evidence/source are preserved. It recorded no timeout stage, so no specific
cause is established for that actual failure. This is not permission to repeat
that proof, extend resources or quietly relabel another layout as pure Compact.
Independent exact-SHA review is required before releasing the existing S worker.

## Observed synthetic issue and compiled helper

A separate owned synthetic fixture writes the first 900 S10 observations, 897
identities, with shared writer/reconciliation and the unchanged directory decoder.
An EXPLAIN-only copy of the exact directory SQL is asserted present in storage.rs;
this creates no competing decoder. ANALYZE is applied equally before the before/
after plans. The unindexed views scanned both Compact tables, removing 896 rows
from each for the selected hit. After adding two address-expression B-trees,
the same query used both new indexes. Every identity round-tripped before and
after, runtime audit still refused the diagnostic schema, and full allocation
frames include both added indexes. This demonstrates one bounded synthetic lookup
problem and a supporting-index remedy, not the timeout phase or a capacity forecast.

The lead helper, compiled in physical_lookup_plan_tests.rs, is:

```rust,ignore
add_compact_read_compatibility_indexes(db: &mut PgConnection) -> Result<()>
```

It creates lookup_directory_address on edda_cost.system_index and
lookup_evidence_address on edda_cost.directory_evidence, each on the SAME projected
address expression as the unchanged Compact views:

```sql
(CASE WHEN address<0
 THEN address::numeric+18446744073709551616::numeric
 ELSE address::numeric END)::text::edda_galaxy_v1.game_id
```

Both are additional nonunique B-trees. Existing world/coded-address PKs, evidence
FK, name and cube indexes stay. World filtering and canonical-u64 decoding stay
unchanged. This is explicitly Compact WITH text-address read-compatibility indexes,
not an isolated key-width comparison. Include all index/empty/loaded allocation;
never subtract the compatibility cost or sum its savings with Fused. The helper
is test-only, vends no runtime schema and must not be called outside owned fixtures.

## Ownership and reuse

Use the same approved S checkout; preserve S1–S11 and timing-correction history.
Verify original1d813ca, canonical7a4c3c6, runtime92a0a78, R42/c887523,
3261fdd, S11/5d35720 and the exact new reviewed dispatch. Worker owns ONLY new
crates/edda-galaxy/src/tiered/physical_header_bridge_tests.rs and bounded new evidence.
Append only this test wiring to the existing physical_header_cost_tests.rs,
leave the patch uncommitted and return exact bytes/hash:

```rust,ignore
#[path = "physical_header_bridge_tests.rs"]
mod indexed_bridge;
```

As a descendant of S11 it can reuse prepare/Prepared, Counts, batches, probes,
no_details and active, plus the unchanged S10 Model/install/write/fold/check/
Recorder/logical/index/WAL/footprint ports. Call the sibling plan helper through
the ancestor physical_lookup_plan_tests module. Existing S10 functions and the
entire original S11 body remain byte-identical after stripping that trailing child
declaration. Use the reviewed current dispatch hash inventory: 54 earlier protected memberships
remain unchanged; index.rs has only the approved R43 mapped-child declaration,
whose removal reconstructs its earlier source. Do not confuse 55 memberships with
53 unique paths or reject that reviewed test-only exception.

No duplicate parser/validator/codec/reducer/writer/decoder, source
binding/grant/schema registration/Cargo/runtime change. New orchestration around
these existing helpers is permitted. Incompatible shared ports return to lead.

## New named experiment, same target and resource limits

Create separately named ignored generated_headers_compare_indexed_compact_layouts
and authenticated_headers_compare_indexed_compact_layouts under indexed_bridge.
Never execute the original S11 actual name again in this assignment. First run the
new generated proof using unchanged prepare(false)'s 100 records. Then ONE new
actual proof, and no retry if it fails. Required actual mode remains explicit
EDDA_S11_PREFLIGHT_REPORT; use unchanged prepare(true), which performs the exact
R42/R43 pinned hardlink/16MiB/no-follow/identity/SHA/headers-only admission. No
fallback, report copy, original-source/private history read or source-path follow.
Exactly 10,000 retained headers and <=16MiB typed stream; cumulative100/1000/10000,
complete distinct identity readback and original ordinal/radius probe sets.

Use three independently fresh databases in ONE owned cluster. Reference and Fused
retain original physical layouts. The middle model is labelled everywhere
compact_with_text_address_indexes; call the helper immediately after Compact
install, BEFORE the model-empty snapshot. All extra empty and grown index costs
belong to active/scoped allocation and index-shape output. No renamed originals,
extra indexes, descriptors, WAL or migration overhead may disappear from accounting.
Every database audits before experimental installation; alternatives refuse normal
audit afterward. No operational adoption follows.

Use real outer transactions and BOTH 1024-record/8MiB limits. Apply shared source-
ordered reconciliation and read every distinct winner at every checkpoint through
the unchanged joined decoder. Include artifact/full-record witnesses unchanged.
Native name/cube/exact-distance probes and expected identity-set digests must equal
Reference. Keep directory-only membership/details/markets assertions. No churn,
Seen repetition, target reduction or partial successful subset.

After each prefix's committed writes, run ANALYZE on that model's physical directory
and evidence tables (one table for Fused), for ALL THREE models. This is an explicit
fixture planner-statistics control, not VACUUM/reindex/reclamation or a production
policy. Record statistics_ms separately; include it in the entire deadline and
capture generated-WAL diagnostics after it. Readback/query timing starts afterward.
PostgreSQL [replans prepared statements after planner-statistics updates](https://www.postgresql.org/docs/15/sql-prepare.html).
This refreshes small-table plans between growth phases; no claim is
made that such a cached plan caused the prior failure. Timings remain diagnostics,
not comparable bulk-versus-row throughput or cold-cache measurements.

Emit bounded progress markers BEFORE prepare/startup and each major model/prefix
stage (write, statistics, readback, queries, allocation, cleanup). At most64 markers,
<=256 encoded bytes each, using static phase/model labels, prefix<=10000 and elapsed
monotonic time. Never include probe names/XYZ/identities/source fields or SQL text.
A future timeout must identify its last reached stage. Markers and partial frames
are diagnostics only; a failed whole comparison is not accepted measurements.

Whole exact proof <=240s, one owned <=268435456-byte logical/allocated cluster,
20ms sampling. No extra cluster, forced reclamation, source rescan, live operation
or server management. Generated development remains <=1000/2MiB (normal prepared
fixture has100). All report/source/authentication/startup/setup/readback/statistics/
output work counts within the entire deadline. Blocking filesystem calls and
startup/transients are not fully preemptible/sampled; disclose those limits.
Stop/refuse on bounds and clean up only owned resources. Signal PG slot release.

## Evidence allowance and acceptance

Keep original S11 failure/gate evidence unchanged. Current combined package is
45,045 bytes: gate22,147 + first worker22,898. NEW lead plan/brief-gate aggregate
evidence <=8192 bytes; NEW worker evidence <=12288 bytes. Thus the total across
ALL S11 attempts remains <=65,525 bytes, below the ORIGINAL64KiB allowance.
Do not reset the allowance or discard old failures. Source/contract code is not
aggregate evidence. If output cannot fit, use lossless dictionary/gzip-base64 raw
log wrappers and reference existing hash inventories; do not omit required
measurements or reduce records. Prefer sanitized compact aggregate JSON (<=30KiB)
on stdout and one combined gzip-base64 wrapper for complete raw logs; avoid the
old nested gzip-hex stdout, whose duplicate encoding wastes this tighter allowance.
This changes diagnostic transport only, never a canonical/source codec.
Byte/hash verification must reconstruct original
logs/aggregates. Bound stdout decoded aggregate as before; no source rows are output.

Record independent authentication/validation durations from prepare, adaptation,
preparation, BEGIN/write/COMMIT/wall, statistics, readback, probes and accounting.
Retain per-object/fork, active/all-scoped/empty-original allocation, SQL lengths,
index shapes, base-clock diagnostics (not all exception clocks), counts/replays/
conflicts, WAL/free-space/sampled peaks. Reuse lossless dictionaries; physical
partitions are the SAME bytes, not additive. Include source/test/wiring/helper/
binary hashes, commands/exits, cleanup/deviations and exact evidence total.
Run only exact named proofs, then strict Galaxy all-target Clippy, cargo fmt --all
and diff checks. Two separate isolated Cargo target/build dirs are mandatory.
No nested delegation. Lead integration and independent result review remain due.

These are retained-report diagnostics only: no fresh source authority, whole/header
correspondence, population uniqueness, representativeness, fit/forecast or native
Compact production cost/adoption claim. The dump-wide index/region18 details,
single1GiB market cap and overall236990713146 ceiling remain fixed. Full physical
profile/owner/context lifecycle, backup/restore/capacity/cutover and live load/
activation/source-retirement acceptance remain OPEN.
