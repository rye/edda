# Domain boundary

Status: canonical ID/unit/material/missingness values and available-batch tree
validation implemented in `edda-domain`; broader observation use across all
private/read ports remains in progress. Package: `edda-domain`.

## Ownership

Own canonical IDs, units, validation, material keys, observation metadata, typed missingness, and versioned value objects used across component boundaries. No SQL, network clients, runtime orchestration, provider JSON shapes, or MCP SDK types belong here.

Internal `SystemId` and `BodyId` are distinct opaque identifiers. `SystemAddress` represents the game's unsigned 64-bit address; serialize it as a decimal string and persist without signed overflow. Provider keys are `(provider, entity_kind, external_key)`; names are aliases, not global identities. A game body ID is scoped to a system. Collector, commander, event, snapshot, import-run, and demand IDs are distinct types.

## Units and values

Use explicit `PositionLy { x, y, z }`, `RadiusLy`, `ArrivalDistanceLs`, `TemperatureK`, `MaterialPercent`, and `MaterialCount` types. Reject non-finite numbers, negative radius/count/temperature, and composition outside 0–100. Do not assume reported percentages sum to 100. Coordinates may be negative; unavailable coordinates are optional, never zero-filled. Surface coordinates are deferred with farming-site contracts.

Canonical engineering material keys are stable language-independent strings, including `polonium`; localized labels are display data. Materials have category and, where known, grade. Trading families/conversion behavior are deferred. Unknown materials are quarantined or retained as unresolved provider identifiers, never silently mapped to another material.

## Observation contract

`ObservationRef` includes provider, snapshot/artifact identity where available, provider entity key, optional `observed_at`, `imported_at`, and optional raw-record digest. Unknown source observation time stays unknown. Download time is not observation time. Reads and retries do not alter source time.

Presence has explicit `unknown`, `reported_present`, and `reported_absent` semantics. Null provider properties do not establish absence. Conflicting observations may coexist; canonical projection carries selected provenance and a conflict indicator. Farming confidence and confirmation statuses are outside initial scope.

## Versioning and acceptance

Domain changes must be evaluated against database, collector wire schema and MCP contracts separately; Rust type compatibility alone is insufficient. Serialize protocol versions explicitly. Validate unsigned-ID precision, unit boundaries, negative positions, optional timestamps and unknown-versus-absent behavior with fixtures. There are no dependency cycles through infrastructure crates.
