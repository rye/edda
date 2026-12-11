# Public catalog boundary

Status: checksummed sample and integrity migrations/loader implemented in
`edda-catalog`, including canonical raw materials, unresolved source materials,
name aliases and batch parent integrity. Explicit source/system field coverage,
generations, guarded bounded retention ports, exact provider aliases, unresolved
source quarantine, audited coordinate selection and bounded public read ports
are implemented. Active normalizer revisions are selected per immutable
snapshot/system/projection family, including audited invalidation of corrected
coordinates. Cache retention now uses closed SQL functions with a verified
restricted login; importer public merge uses closed leased ports with actual
restricted-login proofs. [Strict body-tier equivalence](../../docs/BODY-RECONCILIATION.md)
preserves retained composition only between proven identical normalized
observations. See
[sample proof and limits](../../docs/CATALOG-SAMPLE.md).

## Ownership and exclusions

Own permanent `system_catalog`, `system_positions`, provider-identifier aliases, optional system details, body tree, body-material observations, canonical material definitions and geographic detail coverage. Own deterministic projection of public source observations. Private commander state, import leases, source downloads, cache scores and MCP schemas belong elsewhere. Initial migrations exclude stations, markets, Powerplay, farming sites and signal/correlation features.

## Persistence model

Keep coordinates in a narrow relation `(system_id, x_ly, y_ly, z_ly)` with a GiST expression index on `cube(ARRAY[x_ly,y_ly,z_ly])`. Names/aliases belong to identity tables; body fields never widen the position heap. A valid identity may lack a position. Permanent rows are protected against cache deletion; corrected coordinates preserve identity and provenance through a separate correction observation/audit record.

Body detail is evictable. `(system_id, game_body_id)` identifies a body where available; resolve provider-only aliases explicitly. Parent relationships must be same-system and acyclic. Unknown parent is not proof that a body is a root. Validate the complete available tree before publishing a system batch. Material rows reference canonical materials and retain source metadata.

Provisional identity policy: never merge two provider-only records on fuzzy name similarity. Ambiguous identities are unresolved/quarantined. Stable body identity beyond eviction remains an open storage choice: proposed compact body identity/alias stubs survive, while attributes/materials are deleted. These stubs do not imply hydration and keep external references stable.

## Ports and transactions

- `resolve_system(selector)` returns unique identity, ambiguous match set, or not found.
- `apply_public_observations(batch, import_ref)` resolves keys, validates units/trees and projects accepted public data idempotently.
- `read_system`, `read_body`, and spatial read ports expose typed results and provenance.
- `coverage_for(scope, tier)` returns source-relative hydration/freshness facts.
- `evict_details(plan_item, expected_generation)` performs only authorized tier deletion.

A system-detail merge commits its tree, material projection and hydration generation atomically. Partial batches cannot advertise complete coverage. Multiple public writers use deterministic reconciliation and concurrency control; newer ingestion time alone never wins.

For conflicting observations of one proven-identical body, `whole-observation-v3`
uses the active normalizer revision when recorded for that provider, snapshot,
system, and body projection family. It ranks eligible observations by descending
source observation time (nulls last), then descending source snapshot key, then
descending artifact key. Among observations proven equivalent to that baseline,
it prefers retained materials, breaking ties by descending artifact key.
Selection preserves competing evidence subject to retention. `read_body` exposes
the selected observation's evidence and a summary of conflicts in retained
observations. Unknown or evicted composition stays unknown without cross-source
fill. Per-field merging is out of scope.

Importer supplies immutable artifact references owned by ingestion. Coverage belongs here because retention changes it even after an import succeeds. Do not equate an import-run status with present queryability.

## Coverage contract

Record scope geometry or explicit system set, tier (`system_coordinates`, `body_details`, `body_materials`), provider, snapshot, selection policy, completion time and retained generation. Distinguish `unhydrated`, `partial`, `complete`, and `evicted`; describe freshness independently. `complete` means the declared fields from the declared source/scope were processed and retained, never that the procedural galaxy is known.

Coverage can be complete only after verified source completion and committed
required merges. Quarantined records or missing required fields downgrade the
affected scope and tier. Evicting a subset downgrades affected coverage in the
same transaction as detail deletion, while preserving immutable import history.

The operator library can prove coverage for one bounded sphere and one tier from
private evidence the owner loader records on the first import of a complete
Spansh sphere extract. The extract must have completed its scan, located every
system, included both projection families and quarantined no records. One
retained source sphere must conservatively contain the request. Every member of
that source must have complete coverage for the requested tier with the expected
selection policy and active projection revision. The source's own coordinates
at extraction time define its scope, and later catalog position corrections or
overrides leave the proof's membership intact.

The check bounds candidate and membership reads. Unions, explicit-system
imports and legacy imports without geometry cannot establish a regional proof.
The proof identifies the snapshot and catalog generation and keeps the source
geometry private.

## Verification

Verify ID precision and alias ambiguity, same-system/cycle-free parents, deterministic conflicting observations, eviction preserving coordinates/body identity stubs, and query/index expression agreement. Rebuild the spatial index without scanning wide detail tables. Prove coverage invalidation for partial deletion, failed import and overlapping regions.
