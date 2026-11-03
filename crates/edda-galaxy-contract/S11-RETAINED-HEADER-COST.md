# S11: authenticated retained-header layout measurement v1

Lead-owned implementation brief. R38 passed the independent synthetic S10 layouts;
R41 passed the prepaid arithmetic/wire seed only. Neither selected a layout or
proved population capacity. This exact helper/dependency/brief gate must pass
independent review before releasing the existing S worker. No new checkout.

## Ownership and compiled seams

Worker owns ONLY new `crates/edda-galaxy/src/tiered/physical_header_cost_tests.rs`
and sanitized aggregate evidence. Lead owns this brief, the shared authentication
helper, Cargo dev edges/lockfile and test wiring. Preserve S1–S10 commits. Verify
original 1d813ca, canonical 7a4c3c6, runtime 92a0a78, R38/ac295ac, R41/aae01b2 and the
reviewed dispatch as ancestors. Verify the known S10 pending wiring is present
in dispatch before removing that duplicate patch for merge. Resolve shared policy
conflicts only as specifically instructed by lead; never reset/rebase history.

Append only this validation patch to physical_cost_tests.rs, leaving it uncommitted
for lead integration and returning its exact bytes/hash:

```rust,ignore
#[path = "physical_header_cost_tests.rs"]
mod physical_header_cost_tests;
```

The child reuses S10's private Model/install/write/fold/check, Recorder/logical/
logical_columns/index_shapes/WAL/free helpers without editing their bodies. It uses
sibling physical_header_support::{report,report_auth} compiled by lead, including
unchanged Sync parser.rs/report.rs through their actual paths. Explicit Galaxy
dev-dependencies on existing edda-sources and libc and lockfile dependency edges
are lead-owned. No transitive-dependency use, copied parser version, magic no-follow
flags, duplicate validator or new production API/visibility is authorized.

The two optional shared parser/report includes have targeted test-only dead_code
annotations because full-value/stream ports are unused here. Their bodies and
all runtime lint policies remain unchanged. Strict all-target Clippy passes.
No worker lint suppression or artificial optional-port references are permitted.

## Authenticated input and evidence scope

The ignored exact test MUST require explicit EDDA_S11_PREFLIGHT_REPORT and pass its
Path to report_auth::authenticated_headers_timed. That port admits ONLY this existing
S9 hardlink; do not discover or copy another report:

```text
/Users/kristofer/.t3/worktrees/edda/tiered-galaxy-v1-integrate/.edda/tiered-v1/preflight-5e9bc46.json
```

Pinned exact-byte SHA256:
`a0f58abe2382834f083eea6147ea3df2f74b1049f9e4814e748273d281cfa0aa`.
There is no default, fallback, source-path following or original-source scan. The
shared opener retains S9's regular-file/no-follow, descriptor/path size/time/identity
checks, 16MiB+sentinel read bound and SHA BEFORE decoding. A private generated-file
hook tests in-read mutation; actual load supplies only the no-op hook. Unknown I/O,
unsafe input, wrong path/hash or changed bytes refuse. Hardlinks are intentional.

Unchanged validate_headers_only(bytes,10000) validates structural/statistical claims,
compatibility, raw sample hashes and directory projections while returning no whole
Values. Require exactly 10,000 headers, HashRanked policy, zero header size exclusions.
Do not independently reparse/extract rows or invoke detail/commerce adapters.
This authenticates retained measurements, NOT fresh source authority: full-record
header witnesses cannot be rehashed from the narrow header. Whole/header semantic
correspondence, population uniqueness and representativeness are not re-established.

For every retained header in original rank order use exactly:

```rust,ignore
spansh_directory_with_raw_digest(
	&header.raw,
	World::Live,
	Some(&samples.artifact_sha256),
	&header.digest,
)
```

Never use S10 pair(): it hashes a supplied synthetic object and omits the artifact.
Require the entire serialized typed stream <=16 MiB. No omission, success subset,
regenerated digest or synthetic fallback. Partition every write phase by BOTH
1,024 records and 8 MiB typed-pair serialization; refuse singleton/batch overflow.

## Independent comparison and assertions

Use ONE owned IsolatedPostgres, three independently fresh databases. Migrate/audit
each before installation. Compare Reference, Compact and Fused independently using
unchanged S10 definitions and read decoder; alternatives MUST fail normal audit
following diagnostic installation. No production schema or encoding is adopted.
Retain renamed empty originals and their allocation. All layouts consume identical
retained order and cumulative prefixes 100/1,000/10,000, adding only 100/900/9000.
Use real outer BEGIN, write and COMMIT for every bounded batch. Fold expectations
through shared reconciliation; keep repeats/conflicts and actual cardinalities.
Read EVERY distinct committed identity through check/unchanged joined decoder at
EVERY checkpoint, preserving canonical Facts, complete supports/clock spelling,
source-coordinate numeric tokens, artifact and complete-record witnesses. Assert
zero new detail/membership/chunk and market observations; do not invent membership.

S10 bounded()/layout_proof() freeze synthetic limits/cardinalities and MUST NOT be
used as this runner. Supply a separate bounded runner, without changing S10 caps.
Do not repeat Seen, churn or the full transition matrix already proved synthetically.
Generated development may use <=1,000 observations/2 MiB; exact actual mode always
requires 10,000 records. Refuse rather than reduce target or increase limits.

For native query equality, freeze zero-based probe ordinals 0/99/999/9999, using only
those available in each cumulative prefix. Derive name and XYZ centres in memory,
including their World, and compare canonical identity sets to Reference under the
same PostgreSQL lower() and unchanged padded cube/exact squared-distance predicates.
Use radii 0/1/1,024 Ly, preserving exact postfiltering and inclusive boundary semantics.
Compare meaningful input names as well as geometry; fixed synthetic names alone
could all miss. Emit only counts/semantic digests, never probes or individual rows.
Use no Rust casefold or signed-key ordering as a semantic substitute.

## Diagnostics, time and bounded evidence

At migrated-empty, layout-DDL and every prefix retain active layout+descriptor
allocation AND all scoped allocation, including empty originals/other fixture
relations. Use Recorder's dictionaries and unchanged scoped footprint helper.
Individual index/TOAST/main/FSM/VM/init partitions reconstruct grouped bytes; these
are the SAME storage, not added again. Preserve SQL relation lengths/index definitions/
validity and logical column sizes separately from allocated inode blocks.

Report records/distinct/repeat/replay/conflict counts, descriptor sharing, base
clock spelling cardinality/length/nulls, exceptions and source-coordinate counts/
encoded lengths. Base-column clocks do not describe every embedded exception Fact.
Record WAL LSN deltas separately from allocated WAL files, cluster logical/allocated
periodic peaks, monitor count, temporary counters and observed free space. No names,
coordinates, payloads, private references or individual errors in output.

The additive helper returns (Samples, authentication Duration, validation Duration);
the original samples-only helper remains compatible. Use these independent
measurements. Separate authentication, validation (includes directory projection checks, not just
JSON decode), adaptation, batch preparation, BEGIN, write, COMMIT, readback and
allocation times. Writes use differing Reference bulk versus experimental row SQL;
these are not throughput comparisons. Monitoring adds observer overhead. No cold
cache, sustained throughput, independent-savings sum, physical reclaim, fit or
population forecast follows. Historical S9 numbers are not replaced or relabelled.

ONE cluster at a time; <=268,435,456 logical/allocated bytes with 20 ms periodic monitor;
<=240 seconds for the ENTIRE exact comparison, including report work and all three
models. Blocking filesystem calls are not preemptible; disclose that bound limit.
Actual report<=16 MiB, typed stream<=16 MiB; generated development<=1,000/2 MiB. No
VACUUM/REINDEX, source rescan/copy, live SQL, Edda/server actions or new grants.
Stop/refuse on bounds, timeout or any failure and clean up ONLY owned resources.
Confirm owned cleanup and refresh df. Samples prove no absolute transient quota.

Gate aggregate evidence <=24 KiB; worker transcripts/diagnostics/provenance <=40 KiB;
combined S11 evidence <=64 KiB. Preserve raw logs losslessly or in raw_utf8/SHA wrappers;
retain preliminary failures separately from accepted results. Do not invent compiler
binding or red/green evidence. If full diagnostic output cannot fit, reduce repeated
metadata through lossless dictionaries, not row target or required measurements.

Exact ignored proof name:

```text
tiered::storage::import_storage_tests::physical_cost_tests::physical_header_cost_tests::authenticated_headers_compare_directory_layouts
```

Run only exact named proofs with isolated target AND build directories, sequentially;
strict galaxy all-target Clippy, cargo fmt --all and diff checks required. Report
commands, source/test/wiring/binary hashes, resources, cleanup and deviations. Shared
helper/role/schema/storage incompatibilities return to lead. No nested delegation.
Implementation results still require lead integration and independent review.
The single 1 GiB pool, overall 236,990,713,146 ceiling, dump-wide index/region 18 details,
visibility/EDDN behavior and live load/activation/retirement approval remain unchanged.
