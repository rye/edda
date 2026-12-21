# Bounded material filters and continuation

`edd-search::MaterialQuery` implements read-only material queries. The existing
`search_material` function remains a compatibility wrapper with default filters.
MCP `search_bodies` exposes the same filters without source adapters, catalog
writes or direct job admission.

| Argument | Meaning |
|---|---|
| `min_material_percent` | Inclusive minimum reported composition, 0–100 percent |
| `landable` | Defaults to `true`; `false` requires a known false observation; explicit `null` includes unknown landability |
| `min_temperature_k`, `max_temperature_k` | Inclusive nonnegative temperature bounds in kelvin |
| `min_arrival_distance_ls`, `max_arrival_distance_ls` | Inclusive nonnegative body arrival-distance bounds in light-seconds |
| `cursor` | Previous `next_cursor`; same normalized query and page size required |

## Explicit public centers

MCP accepts at most one explicit center selector:

| Argument | Resolution |
|---|---|
| `center_ly` | Validated `{x,y,z}` Cartesian coordinates supplied by the caller |
| `center_system_address` | Unsigned decimal string, at most 20 bytes, resolved to retained public coordinates |
| `center_system_name` | Exact case-insensitive public name/alias, at most 512 bytes; names may be ambiguous |

With all three omitted, the most recent confirmed private commander position
continues to apply, with original source and receipt ages kept separate. Every
explicit selector overrides that private context; public address/name requests
do not call the commander API and work when it is offline. They use catalog-owned
identity resolution with the existing restricted reader and require known public
coordinates. They never substitute a private position for an unlocated public
identity, or invent zero coordinates.

```json
{"material":"polonium","center_system_address":"1419260217731","radius_ly":150}
```

An ambiguous name returns `status: center_ambiguous` and up to 20 public address,
name and coordinate alternatives, with `has_more` when truncated. Missing,
unresolved or unlocated identities return `center_unavailable` with a specific
`center_resolution.reason`. In these responses `query_executed=false` and
`results=null`: no material query, absence conclusion or hydration request was
made. MCP reports the hydration reason `center_unresolved`. Choose an explicit
address or supplied coordinates to resolve the choice.

Successful public resolution records `center_context.kind=public_system`, the
chosen selector/address/name and catalog generation. It does not invent private
event/receipt freshness. The material transaction must use that resolution's
generation; a change in the lookup-to-query interval returns
`center_resolution_stale` and requires a fresh search. No new row grants,
credentials or source-provider calls are introduced.

All numeric bounds must be finite. Inverted ranges are rejected. Unknown
temperature/arrival values cannot satisfy a numeric bound; missing composition
never becomes zero percent. System radius remains a distinct exact sphere in
light-years, capped at 1000 ly. Page size is 1–100. Default landability and the
existing four real Polonium candidates are unchanged.

Results expose applied filters and actual sort fields: system distance ascending,
material percent descending, unsigned system address ascending, then scoped game
body ID ascending. Retained public material evidence and source-relative coverage
come from one repeatable-read transaction. The bounding cube remains an index
pruning step; an exact radius comparison excludes cube corner false positives.
Neither filtering nor paging establishes geographic completeness or yields.

`next_cursor` is null at the end of retained matches. Otherwise it is bounded to
2048 bytes and carries the catalog generation, normalized query fingerprint and
last sort position. Floating-point sort positions preserve their exact bits;
unsigned addresses remain decimal strings rather than lossy JSON numbers. The
cursor is opaque continuation data, not an authorization credential. Decoding
cannot add SQL or expand query scope; all fields and bounds are validated again.

Changing filters, resolved center or page size returns `cursor_query_mismatch`.
Any catalog generation change returns `cursor_stale`, even if the changed data
is outside this query sphere. Restart the query for a new snapshot. With an
implicit commander center, movement between calls therefore invalidates the old
continuation instead of silently moving it. An explicit copy of the original
resolved center can continue that fixed query while its catalog generation stays
unchanged. The cursor stores no source path, raw journal or literal commander
center.

Hydration suggestions use the normalized query fingerprint and exclude cursor
position/generation, so paging does not create a new suggestion per page. Search
does not wait for hydration. MCP optionally submits intent through its independent
HTTP credential after the result is available; admission failure does not change
that result. See [MCP-BRIDGE.md](MCP-BRIDGE.md).

## Verification and limits

```sh
cargo test -p edd-search --tests -- --include-ignored
cargo test -p edd-mcp-server --test search_query -- --ignored
```

Disposable-database tests exercise inclusive numeric bounds, unknowns, true/
false/any landability, exact positive/negative radius boundaries, cube false
positives, tied material values/body identities, full unsigned addresses,
multi-page ordering without repeats/skips, malformed inputs, changed query and
stale generation. Actual MCP discovery/schema and calls verify defaults,
filters, continuation and explicit safe restart reasons. Cursor paging is a
bounded interactive path, not a bulk export mechanism. Full regional completeness
geometry and larger-history/load benchmarks remain separate acceptance work.

Explicit public center acceptance is separate and uses only disposable SQL and
synthetic HTTP services:

```sh
cargo test -p edd-search --test center -- --ignored
cargo test -p edd-mcp-server --test center_selectors -- --ignored
```

These verify unsigned maximum addresses, exact case-insensitive names/aliases,
bounded ambiguous alternatives, unknown coordinates, invalid/mixed selectors,
public operation with the private API stopped, retained private source/receipt
ages, hydration suppression for unresolved choices, equivalent-center cursor
continuation, changed-center/stale-generation refusal and the catalog generation
fence between resolution and material SQL. No live game or public catalog is
read by these tests.

## Dense/sparse plan and storage sample

```sh
cargo test -p edd-search --test spatial_plan -- --ignored --nocapture
```

This disposable synthetic fixture contains 50,008 shuffled public positions:
20,000 dense-grid points, 20,000 sparse-grid points, 10,000 distant background
points and eight exact-boundary/corner/tie cases. It seeds source identity,
projection, aliases and partial source-relative coverage, with 50,013 body
observations and 150,039 material rows. Direct SQL seeding measures query/storage
behavior independently of importer throughput. The test rejects catalog relation
sizes above 512 MiB and uses 16 MiB work memory; no scan method is disabled or forced.

After `ANALYZE`, both selective dense (7 ly) and sparse (150 ly) queries naturally
use the narrow cube-expression GiST index. The test verifies the actual index
condition, exact corner exclusion, inclusive edge results and deterministic ties.
It also rejects a plan that scans body observations outside candidate systems.
The existing catalog-owned latest-observation policy is applied through correlated
bounded lookups, so a selective spatial query does not first materialize the
whole catalog's body projection. The same narrowing protects nearby-coverage
existence checks.

The first measured fixture exposed that global projection scan. At 50,013 body
observations it visited every observation for either sphere; the narrowed query
visits approximately 185 dense or 15 sparse observations. A representative
high-composition query's full-search median fell from about 927 to 11 ms dense,
and 180 to 9 ms sparse. Fixed material SQL execution fell from about 36 ms to
1.3/0.17 ms. These are small, cache-influenced local samples, not latency targets
or cold-cache/concurrency results.

The same sample uses about 292 MB of catalog heap, indexes and auxiliary storage
(about 5,839 bytes per system with this particular detail/provenance mix). Narrow
position storage itself is about 3.0 MB main heap plus 7.0 MB indexes; per-source
coverage is about 62.8 MB total. This demonstrates why projection/provenance and
indexes must enter the storage budget. It does not establish galaxy-wide fit.

Evidence is `.eddington/results/spatial-plan-sample.json`, including relation sizes,
full `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)` plans, ordinary-query timing samples,
position/body/material row visits, buffer access amplification and reported
plan-node memory. The initial regression sample is retained separately as
`.eddington/results/spatial-plan-before-narrowing.json`. Buffer accesses may repeat
the same block; row visits derive from rounded per-loop EXPLAIN averages. Node
memory is not aggregate process/PostgreSQL peak RSS. Coverage totals and source
age summaries still aggregate retained catalog data; large source/history costs,
WAL/headroom, total RSS and concurrent workload acceptance remain unmeasured.
