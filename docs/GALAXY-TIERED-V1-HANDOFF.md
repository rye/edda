# Original tiered galaxy V1 handoff

Consolidation update, 2026-11-09: implementation code and evidence are in main.
Continue in the main checkout; the isolated-checkout workflow below is historical.
Source integration does not authorize database activation or a substantial load.

Historical requirements, preserved verbatim below. Later user decisions take precedence: dump-wide index with region-18 details; one market store/query/LRU pool with a 1 GiB budget; market facts are not split by private/public visibility. Commander context and non-market companion data remain authorized separately. See GALAXY-TIERED-V1.md and the contract package for accepted decisions and review responses.

Edda tiered galaxy storage — implementation handoff

Implement V1 using a lead integrator and bounded delegated workstreams.
The lead owns contracts, migration coordination, integration, and acceptance.
Inspect and reuse existing components before replacing them.

Use versioned contracts, shared fixtures, explicit decision ownership, and
a small end-to-end proof to prevent independent workstreams from making
incompatible assumptions.

1. Scope

V1 is dump-driven: canonicalization, a narrow system index, spatial chunks,
imports/recovery, packing/unpacking, and an application query façade.

Use Inner Orion Spur as the first regional detail dataset. Support eventual
galaxy-scale operation and report index coverage separately from detail
coverage. Never imply completeness from a partial import.

Before implementation, explicitly resolve whether the initial import builds:
- A dump-wide permanent index with region-18 details.
- A region-18 permanent index and details.

Do not infer this choice from “eventual galaxy-scale operation.” The lead
must present a recommendation and obtain the user's decision if existing
authorization does not resolve it.

Markets have a separate lifecycle and implementation stream.

V2 EDDN observation coalescing and staged-state maintenance are excluded.
This exclusion does not authorize silently disabling, replacing, or changing
the existing EDDN overlay. Define how its current writers and reads interact
with V1 before implementation.

2. Operational rules

Repository: /Users/kristofer/Development/github.com/rye/edda

Follow AGENTS.md: tabs; cargo fmt --all after Rust edits; do not start,
stop, or restart the user's Edda server or live PostgreSQL server without
explicit consent.

For this task, bounded disposable PostgreSQL fixtures are explicitly allowed
for tests. They must use isolated data directories, sockets/ports, databases,
and credentials; must not target live application data; and must clean up
only resources they own. This permission does not extend to launching a
replacement Edda application server.

Build and test without activating changes on the user's server. Report
required operator restarts and migration/cutover steps.

Preserve existing changes and untracked files. Use isolated implementation
checkouts with an explicit baseline; worktrees do not inherit dirty changes.
Record the baseline commit and inventory any relevant dirty or untracked
inputs. Do not silently omit them or commit unrelated work. Commit only
owned changes.

Implement and validate before requesting a substantial live PostgreSQL load.
Present the exact command, scope, measured estimates, disk ceiling, and
recovery procedure for approval. Approval of implementation is not approval
of the substantial live load.

Do not delete source data until conversion, integrity verification, and
explicit operational retirement are complete. Inspect hardlinks/manifests
before changing source artifacts. Recheck available disk space.

The existing documented overall ceiling is 236,990,713,146 bytes, twice the
pinned compressed full-source size. Retain that ceiling unless the user
explicitly revises it. Account for source artifacts, partials, database
heap/TOAST/index allocation, queues, overlays, staging, WAL, transient
replacement space, and operational margin. Count hardlinked storage once.

Do not treat periodic admission checks as an absolute filesystem quota.
Document the enforcement mechanism, in-flight growth allowance, stop
conditions, and residual risks.

The market byte budget remains unresolved and must fit within the overall
ceiling. Do not adopt 32 GB as an approved value.

3. Existing components and evidence

Inspect:
- apps/edda-galaxy-sync/{src/main.rs,src/parser.rs,src/chunks.rs}
- crates/edda-galaxy/src/chunks.rs
- crates/edda-galaxy/src/{lib.rs,migration.rs}
- crates/edda-galaxy/README.md
- docs/{GALAXY-SYNC,GALAXY-STATE-PLAN,GALAXY-QUERY,COMPANION-FILES}.md
- Existing galaxy migrations, query SQL, API/MCP entry points, companion
  market history, backup/restore behavior, and disposable PostgreSQL fixtures.

The importer is already Rust with bounded streaming, blocking parsing/
decompression, async SQLx ingestion, and commit-before-checkpoint behavior.
scripts/galaxy-bootstrap.py is a supervisor.

Existing storage uses gzip bytea chunks, membership mappings, generic JSONB
entities, an EDDN overlay, and a frozen ±500 ly retention box.
edda_catalog already has a 3-D cube GiST index; the newer galaxy store's
2-D point index is separate.

Existing baseline ingestion reconciles retained facts and provenance.
Rebuilding from a dump alone must not silently discard newer retained facts.

Existing companion market snapshots are private, use separate authorization,
and have their own retention/capacity behavior. Inventory those contracts
before changing storage or resolution.

Historical source evidence:
- .edda/sources/galaxy-20261030.json.gz.part, also hardlinked under artifacts
- 118,495,356,573 compressed bytes
- 620,172,171,272 decompressed bytes
- 203,339,502 scanned records; uniqueness unverified
- Previous box: 1,039,554 selected records

Treat these as historical evidence to verify against manifests and receipts,
not as proof that the current source has verified EOF or unique identities.

Inner Orion Spur count/storage remain unmeasured. Do not extrapolate from
the biased prefix sample or treat previous free-space estimates as current.

4. Contract gate and decision ownership

Delegate read-only audits first. The lead resolves conflicting findings.
Do not delegate implementation until the contract gate passes.

The lead must commit a compact contract package containing:
- Canonical Rust types and SQL identities, including unsigned-ID encoding,
  world scoping, relationships, units, timestamps, and provenance.
- Source-field mappings, extension placement, and conflict/deletion rules.
- Permanent-index and metadata boundaries.
- Spatial addressing, subdivision, membership, and locking rules.
- Packed/unpacked state transitions and reader consistency.
- Query signatures, response examples, coverage semantics, and the inventory
  of existing entry points to migrate.
- Migration registration, compatibility, cutover, and rollback design.
- Shared fixtures with explicit expected outcomes.
- A requirement-to-test checklist.

Use compilable interfaces and executable fixtures where practical.
Prose agreement alone does not establish a shared implementation contract.

Resolve before dependent implementation:
- Initial index coverage: dump-wide or region-only.
- Star-classification placement.
- Existing EDDN writer/read behavior during migration and after cutover.
- Private/public market visibility and authorized query behavior.
- Market byte budget and which stored structures it charges.
- Spatial thresholds, maximum depth, and exceptional-system behavior.
- Migration source, concurrent-writer handling, cutover, and rollback.
- Any remaining ambiguity that changes cross-workstream behavior.

The lead may choose internal technical details within the stated requirements.
For unresolved product or operational choices, present a recommendation and
ask the user. Do not invent budgets, change visibility, or authorize loads.

Label remaining assumptions, name their owner, and identify the work they
block. Continue independent work while decisions are pending.

An independent reviewer must check the contract package for contradictions,
missing acceptance cases, and incompatible assumptions. The lead records
the response and resolves each blocking finding.

Record the exact contract commit SHA. Every implementation worktree must
contain that commit before dependent work begins.

Workers must not independently change identity, schema, units, provenance,
visibility, reconciliation, coverage, retention, locking, or public APIs.
Propose such changes to the lead with affected consumers and tests.

The lead records accepted decisions, updates contracts and fixtures, and
notifies affected workers. A chat agreement alone does not change a contract.

5. Storage contracts

Permanent index: identity, name, XYZ only. Preserve unsigned game IDs
losslessly. Make world separation explicit in keys or namespace boundaries.
Put mutable attributes in separate system metadata; explicitly decide
star-classification placement.

Keep spatial indexing independent of system-to-chunk membership. Resolve
location and membership in one request using indexed joins if appropriate.

Chunks use deterministic Cartesian cells, fixed origin/ticks, power-of-two
octree subdivision, compact IDs, readable addresses, and external cube bounds.
Keep each system's bodies/stations together, subject to the separate market
storage contract.

Freeze:
- Coordinate precision and conversion rules.
- Negative-coordinate rounding and half-open boundary rules.
- Root-cell size, child numbering, compact IDs, and readable addresses.
- Size/count thresholds, maximum depth, and oversized-single-system behavior.
- Whether only cell addresses, or also the resulting subdivision tree, must
  be independent of import order.

Publish splits and membership changes atomically; location reads remain
available during splits.

Packed details: JSONB, LZ4 TOAST compression, STORAGE EXTENDED. Verify database
support. Do not claim compression or out-of-line storage is guaranteed.

Exactly one detail representation is authoritative in committed logical state:
- Packed: chunk payload.
- Unpacked: complete domain records in separate system-detail, body,
  station, and other appropriate tables.

Keep the permanent index in both states. Construct and validate replacement
details transactionally, then remove the previous representation atomically.

Transaction-local replacement data and old versions visible to existing
readers may temporarily coexist. Include their peak storage cost.

Use chunk locks and transactions; define lock ordering. Add revisions only
for demonstrated needs.

A query must observe a consistent membership and detail representation
throughout its request. Define the database snapshot or retry strategy;
multiple statements under default transaction behavior must not silently
produce mixed-state results.

Test transitions between membership lookup and detail retrieval, concurrent
writers, rollback, and cancellation. A failed transition must preserve the
previous committed authoritative state.

6. Canonicalization and integrity

Implement source-specific Rust adapters. Preserve identities, relationships,
units/semantics, observation times, provenance, source/schema identity,
transformation version, and unknown source-namespaced extensions.

Use focused extensions JSONB columns; no generic entity replacement or dynamic
mapping framework.

Pack/unpack must preserve semantic data and referential integrity, including
extensions. Forward-only promotion into supported fields is allowed with
explicit conflict rules and preserved provenance/timestamps.

Define missing/null/empty and partial/complete snapshot semantics.
Omission alone never implies deletion. Keep incompatible game worlds separate.

Define field-level source mappings and deterministic conflict rules in the
shared contracts. Preserve uncertainty rather than inventing conversions,
timestamps, relationships, or completeness.

Never store market snapshots in regional chunks, including copies hidden in
unknown extensions. Extract recognized market snapshot content into the
market lifecycle while preserving source relationships and provenance.
Define how unrecognized market-like content is handled without silently
discarding it or bypassing the market contract.

Use common fixtures across adapter, storage, pack/unpack, and query tests.
Expected semantics must be specified independently of each implementation.

7. Region selection and import

Use actual XYZ coordinates, with X/Z classification for Inner Orion Spur
(region 18); storage remains 3-D.

Vendor the required MIT-licensed assets and provenance from:
https://github.com/klightspeed/EliteDangerousRegionMap
commit 6c1191a58e1e593966f44f16235ab39d1ad24d84

Preserve boundary regression cases and record classifier version in imports.
This community lookup is a practical classification, not official exactness.
Do not substitute unverified polar fits or infer region from an ID-derived
boxel when the contract calls for actual coordinates.

Research artifacts: /tmp/edda-orion-region/; preserve necessary files
deliberately because temporary files may disappear. Verify the pinned asset
provenance and distinguish upstream assets from local research output.

Begin operational work on the full source with a read-only count-and-size
preflight. It may write bounded reports but must not ingest into the live
database or create an unbounded converted copy.

Distinguish measured values from forecasts. Record artifact identity,
classifier version, parser version, EOF status, counts, selected source bytes,
and exceptional records. Avoid unnecessary repeated scans or canonical
conversion. Coordinate shared measurements through the lead.

Measure stored canonical/index overhead using bounded representative fixtures
or explicitly identified samples. Source byte counts alone do not establish
PostgreSQL storage requirements.

Import bounded whole-system batches; splitting afterward is acceptable.
Provide durable checkpoints, idempotent recovery, duplicate-ID policy,
parser/decompressor EOF verification, and selected-record accounting.

Define duplicate behavior both within and across batches, including conflicting
records. A completed checkpoint must bind the artifact, selection/classifier,
transformation version, and relevant import contract so incompatible runs
cannot silently resume one another.

Report scanned, selected, outside, invalid/unlocated, duplicate, committed,
and failed/deferred records as applicable. Define accounting relationships
without conflating record counts with unique systems.

Enforce the explicit disk ceiling including staging, canonical data, indexes,
WAL, and transient replacement space. UNLOGGED is allowed only for rebuildable
staging. Avoid unnecessary global-generation machinery.

Do not claim completion until parser/decompressor EOF and all required commits
are verified. Preserve honest partial coverage after failure or interruption.

8. Markets

Never store market snapshots in regional chunks. Use shared observation
infrastructure, stable market identity, historical snapshots, and a reconciled
current view.

Shared infrastructure does not grant shared access. Preserve existing private
companion authorization. Public queries must not expose private observations,
their provenance, or their existence without explicit authorization.

Unify reconciliation and authorized resolution across public search and
companion entry points. Define which observations each caller may use.
Do not make public-reader credentials a route to private companion history.

Preserve original observation time, provenance, snapshot boundaries, and
location at observation time. Deduplicate equivalent observations while
retaining supporting provenance. Distinguish observed zero from unknown.

Enforce a hard 30-day observation-age limit plus earlier LRU eviction under
an explicit byte budget. Reads cannot extend the age limit. The budget is
unresolved; 32 GB was illustrative. Resolve it before dependent implementation.

Specify what the budget includes: payloads, provenance, current projections,
ordering/coverage metadata, indexes, and other retained market structures.
Keep market allocation within the overall disk ceiling.

Reconcile before stock filtering and limiting. Eviction must not resurrect
older stock; define the necessary retained ordering/coverage information and
its lifecycle. Historical queries expose retention gaps.

Distinguish expired or evicted payloads from the minimal ordering information
needed to prevent stale resurrection. Bound that information explicitly and
preserve applicable privacy rules.

Include the regression where market 4374738435 returned an October 18 snapshot
despite a newer November 1 Market.json observation. Use deterministic fixtures
and a controlled clock; prove behavior through the affected authorized entry
points, including newer zero-stock or empty snapshots.

Define migration from existing companion history and current market
projections, including capacity behavior, backup/restore, and retention gaps.

9. Migration, cutover, and compatibility

One owner coordinates migration registration. Preserve historical migration
checksums and existing schema-audit behavior. Workers propose schema changes
through the lead rather than independently registering migrations.

Inventory existing retained baseline data, newer overlays, source artifacts,
private companion history, readers, writers, grants, and backup formats.

The cutover contract must specify:
- Which existing data is migrated, retained separately, or excluded, and why.
- How newer retained facts survive conversion.
- How concurrent old writers are handled.
- When existing API/MCP entry points switch.
- Required grants, schema audits, operator commands, and restarts.
- How compatibility and query equivalence are verified.
- Whether rollback remains possible after new writes, and its limits.
- Backup/restore behavior for the resulting authoritative state.

Do not silently pause existing writers or manage the user's server.
If cutover requires quiescence or a restart, prepare the exact operator
procedure and report it.

Migration registration, data conversion, application activation, and source
retirement are distinct steps. Do not infer authorization for one from another.

10. Delegation and integration

Keep at most three implementation workers active alongside the lead.
Parallelize only work whose shared contracts have passed the contract gate.
The lead owns cross-cutting integration and shared migration registration.

Each delegated task must include:
- Objective and explicit non-goals.
- Baseline and contract commit SHAs.
- Owned files/modules and interfaces it may consume.
- Required fixtures, acceptance tests, and resource limits.
- Dependencies, integration target, and escalation conditions.

Use isolated implementation checkouts. Verify each worker's actual baseline;
uncommitted parent changes are not inherited.

Each workstream supplies focused commits, meaningful tests, exact validation
commands/results, known limitations, contract deviations, and integration notes.
Do not report skipped or unavailable tests as passed.

Sequence:
A. Audit existing behavior; settle contracts, schema, coverage, and cutover.
B. Implement one small end-to-end slice:
   adapter → permanent index → packed details → unpacked details →
   existing query entry point.
C. Validate that slice against shared fixtures and concurrency requirements.
D. Expand directory/schema, adapters/imports, detail storage, and query work
   in bounded parallel streams against the demonstrated contracts.
E. Implement markets separately after identity, provenance, visibility, and
   retention contracts settle. It may overlap other work once dependencies
   are satisfied.
F. Integrate operator commands and prepare a bounded regional acceptance load.

Integrate dependency-first and validate on the combined commit.
Resolve conflicts according to the contracts; do not silently choose one
worker's competing behavior.

Use an independent reviewer for cross-boundary correctness and adversarial
tests, especially concurrent transitions, replay, coverage, cutover, and
market reconciliation. Give reviewers the original requirements, accepted
decisions, prior findings, responses, and unresolved objections.

The lead maintains a requirement-to-test checklist showing demonstrated,
unverified, blocked, and deferred acceptance items.

11. Delivery and acceptance

Acceptance must demonstrate:
- Semantic round trips, extension preservation, promotion, and foreign keys.
- Atomic split/pack/unpack with concurrent reads, concurrent writers,
  cancellation, and rollback.
- Consistent query results when transitions occur between lookup and retrieval.
- Import recovery without lost or duplicated canonical state.
- Deterministic duplicate/conflict handling across batch boundaries.
- EOF/accounting evidence and honest index/detail coverage.
- Region classification boundary regressions using the pinned assets.
- Query correctness across packed/unpacked states and existing entry points.
- Preservation of newer retained facts and the agreed EDDN behavior.
- Market reconciliation, expiry, zero-stock, empty snapshots, retention gaps,
  no-resurrection behavior, and authorization boundaries.
- Migration/grant audits and backup/restore compatibility.
- Measured storage evidence and a concrete live-load plan.

Build/test without managing the user's server. Report required operator
restarts. Request approval before executing the substantial live load.

The approval package must include:
- Exact integrated commit and validation results.
- Exact command, source identity, index scope, and detail selection.
- Measured counts/storage/throughput, separately labeled forecasts, and
  uncertainty.
- Current free space on affected filesystems, the disk ceiling, peak-space
  estimate, margin, and stop conditions.
- Checkpoint/recovery commands and behavior after interruption.
- Cutover, rollback limits, and required operator actions.
- Explicit confirmation that source retirement is a separate approval step.

Distinguish implementation completion from live-load acceptance.
If load approval is pending, deliver the tested implementation and concrete
load plan without claiming regional acceptance has passed.

