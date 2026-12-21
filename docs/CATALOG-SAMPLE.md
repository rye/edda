# Prove the nearby-material query in PostgreSQL

The dedicated `edda-dev` database lives in the existing PostgreSQL cluster on the development Mac. The name uses a hyphen by user preference. No separate PostgreSQL instance/data directory was initialized. The live journal server still uses its private filesystem archive; this database holds the public sample only.

## Local database settings

Copy `.env.example` to `.env` in the repository root and set the host, port,
user, and database. The catalog CLI reads it from its working directory
without sourcing a shell file. Exported values win over the file;
`--database` overrides `PGDATABASE`. With neither, the CLI uses `edda-dev`.

Keep passwords out of the sample and use a database-specific entry in
`~/.pgpass` (or set `PGPASSFILE`). For example, after creating your dedicated
database, run `cargo run -p edd-catalog-cli -- migrate` from the root.

## Commands

The CLI uses SQLx with libpq-style PGHOST/PGPORT/PGUSER/PGPASSFILE defaults. Keep passwords in local credential configuration, not arguments/chat. The proof uses the local Unix socket and existing role. Database/schema setup requires database-owner privileges. `configure-reader` provisions the restricted `edda_material_reader` public query role; this does not provision importer/controller service roles.

```sh
cargo build -p edd-catalog-cli
cargo run -p edd-catalog-cli -- --database edda-dev migrate
cargo run -p edd-catalog-cli -- --database edda-dev load \
  --extract-dir .eddington/extracts/edsm-center-150ly
cargo run -p edd-catalog-cli -- --database edda-dev search \
  --center-file .eddington/sources/edsm-center-system.json \
  --radius-ly 150 --material polonium --explain
```

`migrate` applies catalog-owned checksummed migrations, including 0042 for regional coverage, as well as the ingestion and
cache migrations. Migration 0002 belongs to the separate private journal
projection. Reapplying the same version is safe, while source drift fails. `load` verifies extract metadata,
line bounds, output SHA-256 and counts in one transaction. Repeated loads of
the same source/output are idempotent. Failed validation rolls back. The loader
is sample-scale, not a COPY/bulk-throughput implementation.

## Ownership and query semantics

`edd-catalog` owns migration/loading SQL. `edd-search` owns the typed read-only search. `edd-catalog-cli` composes them. Private commander data does not enter these catalog relations. The CLI accepts an explicit frozen center file, including a saved authenticated commander-context response if desired; it does not automatically poll live position.

Permanent system identities/unsigned addresses and narrow `system_positions` are separate from body identity and source-specific observations. `cube`/GiST indexes only the position expression. Composition and landability join to the same selected body observation. Whole-observation-v2 selects the active verified normalizer revision for each immutable source snapshot/system, then observed date, snapshot digest and artifact key. It preserves alternatives; full per-field source reconciliation remains unfinished.

The search uses indexed bounding-cube eligibility followed by exact Euclidean radius, requires landability explicitly true and material presence, orders distance then percentage then stable IDs, and caps results at 100. `has_more` reports a capped subset. Queries run in a repeatable-read, read-only transaction with a five-second statement timeout. The local MCP adapter exposes typed reads; no arbitrary SQL tool is exposed.

Unknown landability/materials do not become false/zero. IDs preserve unsigned
precision. Batch parent chains are checked for cycles, self-parenting and
duplicate IDs. Declared parent references use same-system SQL foreign keys;
omitted barycenters remain unresolved. Name aliases retain observed labels.
Public coordinate observations are retained and selected by versioned source
time/digest policy with an audit trail; operator overrides are explicit,
generation-checked and cannot introduce coordinates absent from public evidence.
Canonical raw material definitions are versioned;
unknown keys retain their percentages in unresolved source observations,
separate from canonical material facts. Trading behavior remains deferred.

The raw registry is checked against the primary
[EDCD/FDevIDs dataset](https://github.com/EDCD/FDevIDs/blob/master/material.csv).
The Rust isolated-database integrity check is:

```sh
cargo test -p edd-catalog --test integrity -- --ignored
```

It creates and cleans up its own disposable database. This checks migrations,
registry consistency, aliases, unresolved materials, parent links and failed
import rollback. It does not write to edda-dev.

For an existing system/game-body key, a missing body ID64 can be filled and a known ID64 is preserved when a later record omits it. Contradictory known body ID64 values reject the entire artifact transaction instead of attaching new observations to the wrong identity.

All sample artifacts report partial coverage. Query results describe cataloged planetary composition, not guaranteed harvesting yield or confirmed farming sites. The sample search reports point coverage. The operator library provides the separate regional proof.

## Exact identity and public read ports

Format 2 extracts preserve optional provider IDs and unknown game identities;
format 1 stays readable. Exact provider keys bind to established game identities.
Unresolved systems/bodies stay in a public source quarantine. Display-name
similarity never attaches observations. An explicit `reconcile-extract` can
reprocess quarantined records after matching public aliases become available.
Body keys are scoped to their system, including quarantine identities.

```sh
cargo run --quiet -p edd-catalog-cli -- --database edda-dev get-system \
  --name 'HIP 76875' --limit 20
cargo test -p edd-catalog --test identity -- --ignored
cargo test -p edd-catalog --test quarantine -- --ignored
```

Names can return multiple alternatives. Public IDs can resolve with unknown
coordinates. `get-body` reads retained attributes/materials or an identity stub,
with unknowns, source provenance and conflict indicators. Name and coordinate
provenance remain separate. Migration 0007 activates verified normalization per
source snapshot, system and system/body family before observation-time ordering.
The snapshot includes a paired public coordinate response's digest where used.
A corrected parser may remove an invalid coordinate, with a public correction
audit; an operator override cannot retain superseded parser evidence. Regional
reprocessing does not hide another system's older projection. Historical rows
remain physically retained and coverage separately reports active/legacy/
superseded projection status. Normalizer-only changes receive distinct artifact
identities even when their normalized bytes are unchanged. Full field-policy
refinement and service-role enforcement remain unfinished.

```sh
cargo test -p edd-catalog --test projection -- --ignored
```

## Retained source coverage and guarded eviction ports

Migration 0004 records each artifact's explicit system scope separately for
coordinates, body details and material composition. Rows name retained fields,
source-relative completeness, reasons, processing completion, catalog generation,
source observation bounds and unknown source times. `complete` means only the
declared fields from that source/system were processed and retained. It does not
establish complete regional or game coverage. Body scan time never substitutes
for coordinate observation time. Unknown input body lists are unhydrated;
missing attributes/parents/materials remain partial.

Migration 0042 gives the operator library a sphere proof for first-time owner
imports of fully scanned Spansh sphere extracts with both projection families,
no unlocated systems and no quarantine. The check requires one containing
source and complete active coverage for the requested tier across its full
selected membership. Overlapping sources cannot be combined, and eviction or
projection supersession can invalidate a proof. Older, scoped, leased and EDSM
pair imports provide no sphere evidence. The statement applies to the supplied
snapshot and tier at the returned catalog generation. Source geometry stays
operator-only.

```sh
cargo run --quiet -p edd-catalog-cli -- --database edda-dev coverage \
  --system-address 1419260217731
```

The catalog owns bounded dry-run plan and execution ports in `retention`.
Execution requires a persisted plan, unchanged catalog/protection revisions,
finite system/row/lease limits and a complete, unexpired cache protection
projection. Protected system IDs/reasons live in the private operational
`edda_retention` schema, outside public read grants. Missing/stale protection
refuses eviction. The cache controller must invalidate that projection in the
same transaction as pin, interest or active-lease changes. The controller and
restricted deployment mutation grants remain unfinished; live eviction is off.

Material eviction preserves body attributes but marks composition unavailable;
detail eviction preserves coordinates, system/body identities, name aliases and
immutable import history. Coverage downgrade and deletion share one transaction.
Row deletion provides reusable PostgreSQL space without promising filesystem
shrinkage. Replaying a retained extract restores evicted detail with the same
body IDs and source times. One source's replay leaves other evicted snapshots
explicitly evicted. Unchanged replay does not advance catalog generation.

```sh
cargo test -p edd-catalog --test retention -- --ignored
cargo run --quiet -p edd-catalog-cli -- --database edda-dev \
  prune-retention-plans --older-than-seconds 86400 --limit 100
```

The first command uses a disposable database. The second reports candidates
without deletion; `--execute` removes at most the specified number of old
completed/expired plans. Recent receipts and runnable plans remain. No catalog
facts/import history are removed by plan-history maintenance.

## Observed proof

At the saved reference center, the 31-body EDSM sample produces exactly:

| Body | Polonium composition | System distance |
|---|---:|---:|
| 12 G. Canis Minoris A 1 | 1.1% | 0 ly |
| 12 G. Canis Minoris ABC 3 c | 0.52% | 0 ly |

These are source observations around a frozen reference, not the commander's continually updated location. Result and `EXPLAIN (ANALYZE, BUFFERS)` output are saved locally in `.eddington/results/polonium-sample-query.json`. A tiny warm sample is not a performance SLA; full-catalog query plans and scaling still need representative measurement.

## Verification

```sh
cargo test -p edd-catalog-cli --test sample_proof -- --include-ignored
```

The Rust proof applies/repeats migration and loading only in generated disposable databases, compares every returned body/percentage/distance to an independent synthetic source and checks checksum-valid body-address conflict and checksum rejection without changing committed counts/results. Imported fixtures exercise positive/negative exact-radius boundaries, an outside point, bounding-cube false positives, false/unknown landability and unsigned ID64. A READ ONLY transaction rejects writes inside that disposable database. It neither loads nor seeds fixtures into `edda-dev`. [Rust verification parity](RUST-VERIFICATION.md) records the full former Python assertion/workflow mapping.

An explicit public read-only comparison against an already prepared sample is available separately:

```sh
cargo run --quiet -p edd-catalog-cli --example check_sample -- \
  --live-public --database edda-dev --reader-user edda_material_reader \
  --extract-dir .eddington/extracts/edsm-center-150ly \
  --center-file .eddington/sources/edsm-center-system.json --radius-ly 150
```

This requires an existing restricted reader and checksum-valid frozen public inputs. It performs no migrations, loading, fixture writes or source downloads. The comparison fits at most 100 matching bodies and retains honest partial coverage. Optional `--output NEW_PATH` saves the bounded full public query/EXPLAIN artifact, refusing to overwrite existing data. Without it, only a bounded candidate summary is printed. The example is never executed by `--include-ignored`; its shared workflow was tested on disposable fixtures, without rerunning the saved live public proof above.

Future deployment must provision separate migration/import/query roles and enforce read access through appropriate restricted views or ports before serving remote MCP clients. This local developer CLI is not that authorization layer.

## Public manifest privacy

Migration 0011 makes catalog manifests a whitelisted public projection rather
than a copy of the full operator manifest. Selection centers/radii, private
center-input hashes, arbitrary labels, local paths and free-form reasons are
excluded, including on legacy rows. A SQL CHECK prevents later reintroduction.
Source/output/paired-public digests, normalized counts/capabilities and validated
retrieval provenance remain. Original manifests stay in private ingestion
references/operator archives. Observation/artifact keys survive redaction;
catalog generation advances when public metadata changes. Search exposes source
facts and explicit system coverage without private selection geometry.

`cargo test -p edd-catalog --test manifest_privacy -- --ignored` verifies new
loads, direct-write rejection, legacy redaction, generation fencing and stable
source keys. The Python private-projection fixture was updated to assert source
digest provenance instead of the removed label; migrating that harness to Rust
remains in the implementation loop.
