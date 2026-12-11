# Prove single-system residency on a throwaway database

`galaxy-residency` operates on opt-in tiered V1 data in `edda_galaxy_v1`.
The legacy `edda_galaxy` store that `edda-galaxy-sync` backfills has its own
baseline chunks. Loading or changing residency in V1 leaves that store alone.
Run this proof against an empty, disposable database owned by the operator.

## Provision and audit

Use an existing PostgreSQL 14+ server built with LZ4, with the `cube` extension
available. Configure libpq credentials and a `DATABASE_URL` for the same server
and the new database. The example uses `edda_residency_fixture` as the database
name. Choose a fresh name if it exists.

```sh
createdb edda_residency_fixture

export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_BUILD_DIR="$PWD/target/build-dir" CARGO_BUILD_JOBS=4
cargo build --locked --offline -p edda-galaxy-sync --bin galaxy-schema --bin galaxy-residency
target/debug/galaxy-schema install
target/debug/galaxy-schema audit
```

From the workspace root, these commands read the operator connection from
`DATABASE_URL`. `install` registers the legacy schema first, including
`edda_galaxy.entity`, installs `cube` in `public`, and registers tiered
migrations 0039, 0040, 0041, and 0043. It also upgrades an audited 0041
installation directly to 0043. Migration 0042 belongs to the separate catalog
registry. Use a fresh database if a disposable preview fixture registered
system residency under 0042.

0043 is recorded in `edda_galaxy_v1.migration`. A database can already have
legacy migrations 0044–0048 recorded in `edda_galaxy.migration`. Use
`galaxy-schema install` to apply 0043 and `galaxy-schema audit` to check both
registries. Runtime audit requires tiered 0043. The `migrate-online` command continues to manage legacy indexes
independently.

Registration creates schema objects and the empty market control record.
It performs no data load or conversion and leaves application layout selection
to the operator. A 0043 deployment needs updated tiered readers and writers and
refreshed grants for existing restricted roles before creating per-system
envelopes. Do not run pre-0043 binaries against a database containing
system-packed members. Readers that bypass the audit can treat such members
as missing unpacked detail. The schema-41 binary's `audit_tiered` refuses
registered 0043 as “unknown/untracked tiered migration history” because the
ledger has four rows and it accepts at most three. The legacy-only reader
layout remains available on a compatible binary.

## Load and verify a fixture

```sh
target/debug/galaxy-residency load-spansh --world live --file fixtures/galaxy-residency-spansh.json
residency() {
	operation=$1
	address=$2
	shift 2
	target/debug/galaxy-residency "$operation" --world live --address "$address" "$@"
}
target_system=18446744073709550001
neighbor_system=18446744073709550002
scratch=$(mktemp -d)

residency status "$target_system"
residency status "$neighbor_system"
residency show "$target_system" > "$scratch/before.json"
residency show "$neighbor_system" > "$scratch/neighbor-before.json"

residency unpack "$target_system"
residency status "$target_system"

residency pack "$target_system" --dry-run
residency status "$target_system"
residency pack "$target_system"
residency show "$target_system" > "$scratch/packed.json"
diff -u "$scratch/before.json" "$scratch/packed.json"

residency unpack "$target_system"
residency show "$target_system" > "$scratch/unpacked.json"
diff -u "$scratch/before.json" "$scratch/unpacked.json"

residency pack "$target_system"
residency show "$target_system" > "$scratch/repacked.json"
residency show "$neighbor_system" > "$scratch/neighbor-after.json"
diff -u "$scratch/before.json" "$scratch/repacked.json"
diff -u "$scratch/neighbor-before.json" "$scratch/neighbor-after.json"
residency status "$target_system"
residency status "$neighbor_system"
```

The fixture has three synthetic systems with bodies, including a station on the
target. They enter as `system-packed` in region 18 in the same cell. The dry
run should report `"committed":false` and leave the target `unpacked`. A
successful replacement reports `"committed":true` and `"equivalent":true`.
Requesting the current residency is a successful no-op with `"committed":false`.
Each `diff` should exit zero. Both systems remain in the directory even when
neither has unpacked rows.

The loader accepts a regular file containing a JSON array or one object per
line, up to 1,000 records and 4 MiB. The fixture writes use the normal directory
and region-18 detail admission rules, one transaction per record. Retry after
a database error may encounter records that already committed. The loader
writes no import-run or coverage receipts, so an empty fixture database reports
Unknown coverage. It also writes no market observations. Use
`galaxy-import-v1` for production imports and their durable receipts.

## Existing data and other operations

Ingest now creates new leaves with one packed envelope per system. Before
0043 it created one packed envelope per cell. Existing chunk envelopes remain
readable. The `tiered_measurement` capacity evidence measured chunk envelopes.
Re-measuring the per-system layout is tracked in [#22](https://github.com/rye/edda/issues/22).

Status uses the baseline directory position for region. A retained coordinate
correction outside all named regions yields JSON `null` and uses bucket `0`
in the packed-region index. The directory itself continues to store XYZ and
supports region classification without loading detail payloads.

A `chunk-packed` member shares a legacy envelope. The single-system commands
refuse such a target because extracting it requires a cell-wide replacement.
The existing library `tiered::set_packed` can explicitly unpack the whole
cell to rows or pack the whole cell into one envelope. Migration 0043 leaves
existing chunk envelopes in place. Index-only systems have residency `none`
and no detail authority to transition.

The retained-baseline adapter and conversion harness in
`edda-galaxy/src/tiered/legacy_conversion*.rs` are test-only. They exercise
bounded, bound-progress conversion of retained non-commerce records and rollback.
A released operator conversion command, representative end-to-end validation,
allocation measurements, and separate operational approval are still needed
before using retained legacy data for this workflow. The existing backup
prototype's frozen schema-41 inventory also needs a compatibility proof before
it can capture a database with the 0043 relation. The fixture proof does
not activate a service or replace the legacy baseline.

## Proposal for durable pending system updates

A pending update carries sparse canonical system metadata, bodies and stations.
It uses the legacy overlay projections at the input boundary and the same
detail reducer for coalescing and applying deltas. A sparse legacy body or
station row can carry its identity only in the lookup key. In that case, the
pending projection records that key as the identity witness using the row's
stamped provenance. Directory and market updates follow their existing paths.

The marker is the source position in one bound capture stream, such as the
sequence in an EDDN queue. A retry reuses the position and typed observations.
Coalescing keeps the greatest included position, even when its observations
lose on source time. A system delta can cover nonconsecutive positions, so its
position alone cannot advance the capture ACK or reject a lower-position
observation. Bind a durable marker to its capture stream and let the worker
advance its contiguous ACK only over committed outcomes.

Order and grouping equivalence apply to canonical inputs below the reducer
and encoded size caps. A coalesce that exceeds a cap returns an error and
leaves both inputs intact. The pending value uses the per-system encoded
ceiling, including its progress marker.

For the durable step in #21, key a pending table by world and system address
and give each pending value a revision that changes on every write. Reuse
the existing capture admission rules. Under the same system serialization as
residency changes, apply unpacked observations directly through the reducer.
For packed systems, stage or coalesce the typed delta while leaving the
envelope packed. On a cap error, retain the pending value and defer the
incoming source record. Report pending counts, bytes, oldest pending
position and deferrals. Enforce a total pending storage budget in addition
to the per-system ceiling.

Read packed details, metadata and pending work in one snapshot and reconcile
them for the response. Promotion should use the same merge and publish the
new detail authority and its consumed source marker and pending revision in
one transaction. Serialize a racing writer with promotion so its delta
either enters that transaction's input revision or applies to the newly
published authority. A retry sees the committed revision and its progress
marker together. Compaction may free only a revision covered by durable
publication. It must compare the revision before reclaiming the pending
value, since a concurrent update can add evidence without raising its
highest source position.
