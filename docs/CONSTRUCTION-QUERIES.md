# Construction-depot status queries

`ColonisationConstructionDepot` is a full requirements observation keyed by
`MarketID`. Each resource reports `RequiredAmount`, `ProvidedAmount`, and optional
`Payment`. Eddington computes remaining units as `max(required - provided, 0)` and
retains the original required/provided values. The progress fraction and
completion/failure flags come from the report; absent fields stay unknown.
`ColonisationContribution` is separate evidence that a delivery occurred. It
does not subtract inventory from a full report a second time. If it follows the
latest report, `awaiting_report_after_contribution` remains true until another
full requirements report arrives.

The immutable journal archive already preserves these events. The query API now
uses a **derived in-memory materialized view**, rebuilt once during startup and
updated from the verified contiguous processed prefix. Queries perform no raw
file scan. This avoids additional database migrations, durable-cache recovery
or changes to commander checkpoint encoding/parser activation.

Latest lookup uses a market-ID index. History uses sequence-ordered indexes;
as-of source-time lookup uses a separate ordered timestamp/sequence index, so
source timestamps need not increase with transport sequence. Repeated unchanged
reports share one requirement-state allocation while retaining their individual
source timestamp, receipt time, sequence and event digest. `status_changes`
counts the initial state and changes to the full interpreted report, including
progress, flags, payment and resources. `changes_only` history omits repeated
unchanged reports.

The view is bounded to 128 sites, 16,384 historical observations and a conservative
32 MiB accounting budget, with at most 128 resources per report. Old history can
leave the cache; latest status is preserved separately for each retained site.
Oldest sites can leave at the site limit. `history_truncated`, earliest retained
sequence and observation counters expose these limits. Full raw history remains
in the archive and is not deleted. These bounds are cache coverage, not a claim
that every past observation is queryable indefinitely. Malformed full reports
increment `invalid_reports`; a retained site's `newer_invalid_report` identifies
an invalid report newer than its last valid state. Invalid/missing clocks are
unknown and cannot satisfy source-time lookups.

Both filesystem and SQL authorities support the view. Filesystem mode builds it
in the existing ordered replay pass over both legacy records and retained batches.
SQL mode reads bounded pages through `OnlineArchive::read_processed_records`,
checking active authority/profile/generation, the processed fence, immutable
artifact checksums and individual record metadata. Cache reconciliation also
repairs a range committed before a prior tick returned an error. Pending receipts
and records behind a sequence gap do not become current requirements. During
cache lag/unavailability, reads return 503 instead of presenting an older cache
as current. A scope change or backward processed fence requires restart/rebuild.

The cache has no disk namespace and is not part of a backup payload. Restore,
rebind and API restart rebuild it from the restored canonical processed history.
No public construction-site catalog or shared market promotion is performed.

## HTTP queries

The existing private reader credential authorizes:

```text
GET /v1/commander/construction?market_id=123456
GET /v1/commander/construction?market_id=123456&commodity=structuralregulators
GET /v1/commander/construction?market_id=123456&remaining_only=true
GET /v1/commander/construction?market_id=123456&view=history&changes_only=true
GET /v1/commander/construction?market_id=123456&at_time=2026-10-31T22%3A46%3A30Z
GET /v1/commander/construction?view=sites
```

Collector/interest credentials cannot read these views. Select one explicit
decimal-string `market_id` or exact station label `station_name`. Ambiguous names
return alternatives. With neither selector, only a depot matching the explicitly
docked market is eligible; the API never guesses the most recently scanned site
or the current UI destination. Site labels come from matching-market docking
evidence, with their own source observation. A depot report alone supplies no
station/system label.

`view=latest` returns all bounded requirements, optionally filtered by canonical
commodity name/display name or positive remaining amounts. `view=history` returns
newest sequences first, defaults to 25 reports and accepts `limit` 1–100. A
`next_before_sequence` cursor pages older observations without shifting when new
reports arrive. History includes requirement rows only when a commodity filter
is specified, keeping broad history pages small. `view=sites` lists all retained
sites (at most 128). Each has the progress, the completion and failure flags and
`total_remaining` of its latest report, so that a list needs no read per site. They are null
if the report did not say them. A report without any requirements says nothing about what is
left, so its `total_remaining` is null and not 0.

`GET /v1/dashboard/commander/construction` takes the same parameters and gives the same
answers with the permission of the dashboard's other commander reads. The station and system
pages use it. They say that a site is finished only if `construction_complete` is true, and
then whatever the amounts are. Without it, progress is rounded down and never reads 100%.

A finished site can come back as an ordinary station with the same market ID. The pages stop
calling it a site only if somebody docked there after the commander (`docked_at`) and found
services without `construction`. A colonization ship has the type `planetary_outpost`, because
the game gives it the type `SurfaceStation`, so only its services tell that it is one.

`at_sequence` selects the last retained report at or before that transport
sequence; `at_time` selects the last retained report at or before that RFC3339
source time. They are mutually exclusive and apply to latest view. Evidence
distinguishes the selected historical report from the site's latest observation.
No result at a boundary is explicitly reported; it does not prove absence from
uncached raw history. Transport IDs/sequences are decimal strings.

## Rust CLI and MCP

From the repository root, using the local development API:

```sh
cargo run -- admin read-construction \
  --market-id 123456 --commodity structuralregulators --allow-insecure-http

cargo run -- admin read-construction \
  --market-id 123456 --view history --changes-only --allow-insecure-http
```

The CLI defaults to `http://127.0.0.1:8733` and `.eddington/reader.token`; `--server`
and `--token-file` override these paths. Explicit HTTP opt-in is required. Its
other query flags mirror the API (`--at-time`, `--at-sequence`, `--before-sequence`,
`--station-name`, `--remaining-only`, `--limit`).

The read-only MCP tool `get_construction_depot` exposes the same fields:

```json
{"market_id":"123456","commodity":"structuralregulators","at_time":"2026-10-31T22:46:30Z"}
```

## Verification

```sh
cargo test -p edd-ingest-api --lib construction
cargo test -p edd-ingest-api --test sql_process construction_cache -- --ignored --test-threads=1
cargo test -p edd-mcp-server --test bridge_protocol
```

The proofs cover unchanged periodic reports, a 535-unit delivery, independent
contribution evidence, source-time and sequence lookup, stable history cursors,
invalid/unknown data, bounded history, filesystem gap/restart rebuilding, actual
SQL/HTTP/CLI crash recovery and MCP argument/result preservation. Queries remain
available from the in-memory view after fixture raw files are made unavailable.

## Suggest a construction haul

Call `GET /v1/commander/construction/haul?market_id=123456&cargo_capacity=128`
with the private reader credential, or call the read-only MCP tool
`suggest_construction_haul` with
`{"market_id":"123456","cargo_capacity":128}`. HTTP responses use
`Cache-Control: no-store`. Use a decimal-string `market_id`, an exact
case-insensitive `station_name`, or omit both to use the explicitly docked
depot. Ambiguous names return alternative market IDs. The haul reads the same
fenced construction view and returns its existing unavailability errors during
cache lag or rebuild.

`cargo_capacity` is the commander's stated free space in units, from 1 to 4096.
The optional `max_market_age_seconds` defaults to 3600 and accepts 60 to 604800.
Only the commander's retained `Market.json` snapshots are considered. The latest
snapshot per market is chosen by game time, with ties broken by snapshot ID.
Snapshots with unknown timestamps sort after dated snapshots. At most 64
distinct markets are considered, including any excluded depot market in that
window. `candidates_truncated` indicates whether more distinct markets were
retained.

Age is measured from the market file's own RFC3339 game timestamp to server
time. Missing or invalid timestamps and timestamps over 300 seconds ahead yield
`unknown_age`. Older observations yield `stale` when they exceed the stated
limit. An unreadable snapshot or an incomplete or malformed `Items` array
yields `partial`. Capture and receipt times do not establish freshness.

The haul evaluates these gates in order. A missing depot report yields
`no_report`. A journal sequence gap yields `transport_gap`, because newer
records may still await processing. A malformed depot report newer than the
latest valid one yields `newer_invalid_report`. A contribution newer than the
report yields `awaiting_report`. Reported completion or failure yields
`complete` or `failed`, and a valid report with zero demand yields
`nothing_remaining`. These outcomes return an empty load. Every response with
a haul result includes the construction view's `transport_gap` flag.

Eligible supply requires positive integer `Stock` and `BuyPrice` on an
unambiguous canonical commodity match. Within each market, requirements are
filled by descending remaining amount, then canonical name. Each line is capped
by remaining demand, observed stock, and free space before the line. The chosen
market supplies the most total units, with ties broken by newest game timestamp
and then smallest numeric market ID. If no market offers matching eligible
stock, the result is `no_eligible_market`.

The result includes the depot report's original sequence, event ID, timestamp
and receipt evidence, the selected market's snapshot ID and age, the bounds for
each load line, and up to 64 market summaries with their eligibility reasons.
This is advice for one pickup using observed stock, which may have changed.
The haul performs no route optimization and makes no changes to cargo,
deliveries, or inventory.

## Public supply near the depot

The haul considers only the commander's own snapshots unless the request sets
`public_supply=true`:

```text
GET /v1/commander/construction/haul?market_id=123456&cargo_capacity=128&public_supply=true&radius_ly=50&min_pad=large
GET /v1/commander/construction/sources?market_id=123456&commodity=steel&min_pad=medium&limit=5
```

The MCP tool `suggest_construction_haul` accepts the same options, for example
`{"market_id":"123456","cargo_capacity":128,"public_supply":true,"min_pad":"large"}`.
Both reads use the private reader credential and return
`Cache-Control: no-store`. Without `public_supply` the haul answer is unchanged,
and `radius_ly`, `min_pad` and `max_arrival_ls` are refused.

`radius_ly` is 1 to 250 and defaults to 50. `min_pad` is `small`, `medium` or
`large`, and `max_arrival_ls` is 1 to 1,000,000 light-seconds. The search is
centered on the depot: its own public station report, or else the system named
by the commander's docking evidence for the depot. It is never centered on the
commander's current location. If neither position is known, the public status
is `depot_position_unknown` and no public search runs.

Each remaining requirement, largest first, runs one buy-side search of the typed
galaxy tables (the same search as `galaxy_markets`), ordered by distance, with
the pad and arrival filters. Carriers are excluded because they move. At most 16
requirements are searched. Both reads check the nearest 10 stations per
requirement, and at most 64 distinct public stations are considered. All public
reads of one request share a 5-second budget, and each search may walk outward
for at most 1.5 seconds. The galaxy reader pool is read-only and has its own
statement timeout. Public reads never use the commander's market history.

Public candidates follow the haul's rules. Each needs positive supply and buy
price. Its age comes from the station's own market report time, and stale,
unknown-age and depot-market reports are excluded with the same reasons as
private snapshots. A public report is never merged with a private snapshot of
the same market, and units are never added across candidates. When both
sources report the same market, the newer observation takes precedence. The
private snapshot wins a tie. If a newer public observation omits a requirement
that the private snapshot could supply, that older stock is unverified.
A public station's stock covers only the requirements whose searches returned
it, so it is a lower bound.
The haul still recommends one pickup, capped by remaining demand, observed stock
and stated capacity. The search does not plan multi-stop routes.

In public mode every market summary has `source`, either `private_snapshot` or
`public_market`, along with that observation's own `observed_at` and
`age_seconds`. Public entries also include the station, system, distance from
the depot, arrival distance, largest pad and buy prices. With `min_pad` or
`max_arrival_ls`, the requirement-bearing private snapshots are checked against
their public station report. A private snapshot whose station is missing, or
that cannot be checked in time, is excluded as `dock_unverified`. An unknown
pad or distance satisfies no filter (`pad_unknown`, `arrival_unknown`). Other
exclusions are `pad_too_small` and `arrival_too_far`.

`public_supply` reports the search status (`searched`, `not_needed`,
`unavailable` with a reason, or `depot_position_unknown`). It also gives the
center, filters, per-requirement `coverage` and `stations_truncated`.
`requirements` gives each remaining requirement a status:

- `supplied`: at least one eligible private or public market has it.
- `no_known_supply`: no eligible market has it, every private snapshot in the
  window was readable, the private window was not truncated, and the public
  search covered the whole radius under the stated filters.
- `incomplete_evidence`: no eligible market has it, and `incomplete_reasons`
  names what was missing. Reasons include `private_snapshot_partial`,
  `private_candidates_truncated`, `dock_unverified`, `public_search_incomplete`,
  `public_search_timeout`, `public_search_not_run`, `unknown_public_commodity`,
  `galaxy_not_configured`, `typed_galaxy_unavailable` and
  `depot_position_unknown`.

A full page of nearest results (`public_row_limit`) may hide eligible offers
farther away, especially when the exact age check excludes those nearest.
A station dropped at the global bound marks its affected requirements
`public_stations_truncated`. Duplicate offers or different report times in a
single public candidate give `ambiguous_public_offer`. Missing pad or arrival
evidence leaves the relevant filtered results incomplete.
Stale or undated listings alone are ineligible. If no market supplies
anything and every
requirement is `no_known_supply`, the haul status is `no_known_supply` instead
of `no_eligible_market`.

`GET /v1/commander/construction/sources` always includes public reports. It
lists the eligible sources for each remaining requirement, or for one
requirement selected by `commodity`. Selection happens before the 16-requirement
limit, so a smaller requirement can be searched on its own.
Private snapshots come newest first,
followed by public stations nearest first. `limit` (1 to 10, default 5) caps each
source's list for each requirement. Each candidate gives `stock` and
`up_to_units`, the smaller of stock and remaining demand. The same requirement
statuses, the depot report gates (`no_report`, `transport_gap`, and others) and
the `ambiguous_station` alternatives apply. A depot that needs nothing returns an
empty list.

Public reports come from other players through EDDN and dumps. They can be
older than they look, and stock may have changed since. No result proves that
stock exists or that no station within the radius sells a commodity.

Verification without a server:

```sh
cargo test -p edd-domain -- haul construction_sources
cargo test -p edd-ingest-api --lib construction
cargo test -p edd-mcp-server --lib query_contract
```

The `public_markets_near_the_depot_respect_pad_and_source_labels` test runs the
public search against the typed tables. It starts an isolated PostgreSQL server,
so it is ignored by default.
