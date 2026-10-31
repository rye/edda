# Search and read-model boundary

Status: typed material search, retained source-tier counts and consistent catalog
generation implemented in `edda-search`. Explicit source/system coverage is also
available through catalog read ports/CLI, alongside system/body lookups. A bounded
typed hydration suggestion is returned for material queries; MCP can submit it
independently of the synchronous result. Bounded composition/landability/
temperature/arrival filters and generation-fenced keyset pagination are implemented
and verified through SQL and MCP. Region completeness geometry and scale plan
benchmarks remain in progress. See [query behavior](../../docs/MATERIAL-QUERY.md) and
[sample proof](../../docs/CATALOG-SAMPLE.md).

## Ownership

Own typed query semantics, system/body selectors, spatial filtering, deterministic result ordering, coverage assembly and explanations. Consume catalog/private read ports with authorized scope. Do not import upstream artifacts, mutate catalog, enqueue work directly or authenticate HTTP credentials. Return a bounded `HydrationSuggestion` that the MCP application may submit to demand admission.

## Initial operations

- `get_system`: identity/position and optional body summary, with per-tier coverage.
- `get_body`: retained attributes/materials, provenance, unavailable/evicted detail state.
- `search_bodies`: center, radius, material, minimum percentage, landability, optional temperature/arrival-distance bounds and capped page size.
- `get_commander_context` and `get_material_inventory`: scoped private projections.
- `get_cache_coverage`: retained source-relative detail and source-wait status summaries.

Farming-site, station, market, trade, correlations and arbitrary analytical SQL operations are excluded initially. Developer SQL remains available through restricted views.

## Spatial and center semantics

Explicit address/system/position overrides commander context. Ambiguous names return alternatives; no arbitrary first match. An implicit center uses the latest confirmed private position. Missing position returns `center_unavailable`; use the most recent confirmed location even after the collector/session stops, reporting its timestamp, age and stale status without requiring acceptance. Never substitute Sol, a planned target or a newer unrelated timestamp.

The sample CLI now supports an authenticated `--commander-server` center source as an alternative to `--center-file`; see [current-position queries](../../docs/CURRENT-POSITION-QUERY.md). It reports source and receipt ages separately and preserves the existing saved-center path. The query snapshot is explicit at invocation, not a continuously moving center.

Filter systems through the narrow cube-expression GiST bounding cube, then apply exact spherical radius and body/material predicates. Boundary points are included. Body arrival distance in light-seconds stays separate. Reject nonfinite or out-of-policy radius/limits. Benchmark plans against dense and sparse distributions; index use is verified rather than assumed.

Initial ranking is deterministic: distance ascending, requested material percent descending when present, canonical system/body identity as tie-breaker. It expresses proximity/composition, not harvesting yield, travel time or biological likelihood. Expose actual sort keys and provenance.

## Result and pagination contract

Envelope includes query/center resolution, center event age, applied state revision, results, per-tier coverage, source age/missing timestamps, partial reasons, cursor and optional bounded hydration suggestion. Empty results explicitly distinguish no retained match in covered source scope from incomplete/evicted/unhydrated data. A body stub can resolve identity while reporting unavailable details.

The implemented bounded keyset cursor binds normalized filters, resolved center,
page size, exact sort keys and catalog generation. Changing the query or center
returns `cursor_query_mismatch`; any catalog generation change returns
`cursor_stale`. This conservatively rejects unrelated changes too. Page size is
capped at 100; extensive exports are separate operator workflows. Coverage and
detail are read in a consistent transaction/snapshot so concurrent eviction
cannot produce falsely complete results. Hydration fingerprint stays constant
across pages of the same query.

The response additionally reports retained systems/body-observation coverage in
the exact query sphere, public provenance/completion metadata and explicit
reasons for empty retained results. Private selection centers, labels and source
paths stay out of public provenance. All remain partial; these counts are not a
geographic completeness certificate or proof of material absence.

## Verification

Verify exact radius, negative coordinates, bounding-cube false positives, alias ambiguity, stable tie-breakers, generation changes, stale/missing center, eviction during query and unknown material values. Public explicit-center queries work when collector/controller are offline. Queries never contact a source provider or wait for hydration. Background hydration lag of minutes and partial results are explicitly acceptable; return current coverage and pending demand/source state without implying completion time is guaranteed.
