# Nearest commodity, station, system and body queries

The [searches in the typed tables](GALAXY-SEARCH.md) know more filters. They need
a database where those tables are filled.

See the [galaxy batch read](GALAXY-SYNC.md#read-a-batch-of-projected-systems)
for projected system and station facts by address. For every retained fact about
one system, use `GET /v1/galaxy/system/{address}`. It returns the system, its
bodies and its stations, each merged from the dump record and newer EDDN
observations. Stations follow their newest known position, so a carrier that has
left is not listed. See [merged system reads](../edda-galaxy/README.md#merged-system-reads)
for field shapes and limits.

Tiered V1 is implemented behind an explicit cutover option and is not active on the
user's server. It keeps one commodity query near resolved commander XYZ and one
market store/LRU across normalized dump, EDDN and companion observations. This
does not imply complete galaxy-wide market data. See the tiered option below;
the existing default reader configuration remains the legacy path.

`POST /v1/galaxy/find-commodity` accepts the existing private-reader bearer credential. Collector and cache-interest credentials do not authorize it. MCP advertises the read-only `find_commodity` tool and forwards its request through this same authenticated HTTP route; it needs no MCP catalog database configuration. Existing public body/system catalog tools retain their direct restricted reader and hydration behavior.

```json
{"commodity":"gold","center":[0,0,0],"radius_ly":100,"limit":20,"min_stock":1,"max_age_seconds":null,"include_carriers":true}
```

Only `commodity` is required. Defaults are radius 100 light years, limit 20, minimum stock 1, no observation-age cutoff, and carriers included. `center` is an optional three-number `[x,y,z]` coordinate array in light years (`center_ly` is accepted as an alias). Radius is 0–100,000, limit is 1–100, stock must fit a signed 64-bit integer, observation age is 0–3,153,600,000 seconds (100 years of 365 days), and all coordinates must be finite and within ±10,000,000 light years. Unknown fields and malformed requests are rejected. Authentication precedes body buffering. Request bodies are capped at 4 KiB with a five-second read deadline; at most two requests can occupy the route concurrently. Responses use `Cache-Control: no-store`.

With no center, the API reads the authorized commander's last confirmed journal position. It never substitutes a selected destination, origin or guessed location. Missing coordinates yield HTTP 409 `center_unavailable` with instructions to supply a center. Old confirmed positions remain usable; `center_context` preserves location evidence and transport-gap state. Explicit coordinates bypass commander context entirely, so public searches work when the commander collector is offline or private context is unavailable.

Use an exact market commodity name or symbol. Unknown symbols have no
matches. Engineering materials require their own search tools.

- `side: "buy"` (default) finds markets with stock at or above `min_stock`
  (default 1), ordered by distance.
- `side: "sell"` finds markets paying a positive sell price with observed demand
  at or above `min_demand` (default 1). It sorts by sell price descending, then
  distance, system address, and market ID. Each row includes `sell_price`,
  `demand`, and `mean_price` when reported, alongside the existing observation
  time, provenance, and distance. Set `quantity` to get a `demand_covers` boolean.
  Quantity does not filter rows. Demand and quantity must fit a signed 64-bit
  integer. Carrier buy orders count as demand under the same carrier rules.
  A price can change as cargo is sold into demand. The tiered layout refuses
  sell mode.
- Each side refuses the other side's options: `min_demand` other than 1 and
  `quantity` in buy mode, and `min_stock` other than 1 in sell mode.

```json
{"commodity":"platinum","side":"sell","radius_ly":50,"quantity":300,"max_age_seconds":86400,"min_pad":"large"}
```

Design decision: Sell mode searches the entire requested sphere in one query
using the existing sparse or regional SQL strategy. A full first ring does not
rule out higher prices farther away. There is no distance-weighted rank in this
version. For a commodity most markets list, sell mode therefore costs as much as
a buy search that must expand to the full radius. It reads every station in the
sphere, while a buy search usually stops at the 16 ly first ring. No index orders
markets by price. The radius, the result limit and the existing five-second
statement deadline bound the work. Use a smaller radius when a wide search
times out.

The galaxy crate's result is preserved, including distance, stock, market prices, observation timestamps, provenance, and partial coverage limitations. The API adds `commodity_symbol` to matched rows, derives nullable `observation_age_seconds` from each source timestamp, and adds `center_context`. Observations are evidence, not a reservation or a live availability guarantee. Carrier locations can change. No EDDN, Spansh or other upstream source is contacted during a query; acquisition runs independently. The permanent `edda_galaxy` store is independent of the regional catalog's eviction policy.

On the legacy galaxy layout, `min_pad` accepts `small`, `medium`, or `large`.
The station must have a positive observed pad count at that size or larger.
Set `allow_inferred_pads` to accept a qualifying size inferred from station type
when observed counts are missing. `max_arrival_ls` is an inclusive, finite,
nonnegative distance from the arrival star in light seconds. With this bound,
stations need a known arrival distance. Both filters apply before ranking and
the result limit on either side. Carrier markets still need position confirmation
no newer than the market snapshot. The tiered layout has no station capability
projection and refuses requests that set any of these options.

Sell requests and buy requests using these options include `landing_pads`,
`pad_inferred_from_type`, `pad_basis` (`observed`, `inferred_from_type`, or null),
`distance_to_arrival_ls`, and their field clocks in `observed_at`. Buy requests
without capability options keep the original response shape. Upgrade and restart
the API and MCP bridge to use sell mode.

## Nearest station queries

`POST /v1/galaxy/find-station` and the read-only MCP tool `find_station`
search the local live station capability projection. The HTTP route uses the
same private-reader credential, 4 KiB body cap, deadlines, and coordinate,
radius and limit bounds as the commodity route. MCP forwards the request
through the authenticated HTTP bridge.

```json
{"services":["Vista Genomics"],"min_pad":"large","max_arrival_ls":1000,"center":[0,0,0]}
```

Supply at least one exact canonical service name. Every requested service must
appear in the station's observed service list. Examples include `Vista Genomics`,
`Universal Cartographics`, `Material Trader`, `Technology Broker`, `Outfitting`,
`Shipyard`, `Repair` and `Refuel`. `STATION_SERVICES` in the
[station service mapping](../edda-domain/src/query.rs) lists every accepted name,
and the MCP input schema publishes it as an enum. Source aliases such as
`vistagenomics` are normalized during ingestion but refused in requests. Unknown
names, unknown request fields and invalid filter values yield HTTP 400
`invalid_station_query`.

- Design decision: A minimum pad requires a positive observed pad count of that size
  or larger. Set `allow_inferred_pads` to accept a qualifying type-based inference
  where observed counts are missing.
- Design decision: Known fleet and squadron carriers are excluded by default.
  Set `include_carriers` to include them. A station is a known carrier when its
  type normalizes to `FleetCarrier`, `Drake-Class Carrier` or `SquadronCarrier`,
  ignoring case, spaces, hyphens and underscores, or when it reports carrier
  docking access.
- `max_arrival_ls` is an inclusive, finite, nonnegative light-second bound.
  Stations without an observed arrival distance are excluded when it is supplied.
- `center` is optional and defaults to the last confirmed commander location.
  `radius_ly` defaults to 100 and `limit` to 20.

Rows are ordered by straight-line system distance, then system address and market
ID for ties. Each row includes decimal-string identity, names, system `coords`, station type,
observed pad counts, any separately inferred size, `pad_basis` (`observed`,
`inferred_from_type` or null), arrival distance, matching
services and source times in `observed_at`. Unknown fields and their clocks are
null. Coverage is `partial` even when the results are empty. The search joins
stations by observed system address and uses only retained station capability
observations. Station and commodity searches find nearby systems through the
X/Z index from [migration 0050](GALAXY-SYNC.md#index-system-prefixes-and-galaxy-plane-boxes).
The reader requires access to the `edda_galaxy.entity` projection; the tiered
layout refuses the search. Restart the
API and MCP bridge after upgrading to expose the route and tool.

## Nearest system queries

`POST /v1/galaxy/find-system` and the read-only MCP tool `find_system` find the
nearest known systems that satisfy optional cutoffs. They use the same
credential, body cap and deadlines as the other searches.

```json
{"star_classes":["K","N"],"min_bodies":10,"min_age_seconds":2592000,"center":[0,0,0],"radius_ly":500}
```

Every field is optional, and a system must satisfy all that are given.

| Field | Meaning |
| --- | --- |
| `name_prefix` | Literal start of the name, ignoring case. |
| `star_classes` | Main star classes without the subtype digit. Any listed class matches. `STAR_CLASSES` in the [query types](../edda-domain/src/query.rs) and the MCP schema list them. `D` does not cover `DA` or the other white dwarf classes. |
| `min_population`, `max_population` | Observed population. `max_population: 0` finds only systems observed to be unpopulated. |
| `allegiances` | Any listed allegiance matches, ignoring case. |
| `min_bodies`, `max_bodies` | Observed body count. |
| `max_age_seconds` | Seen within this many seconds. |
| `min_age_seconds` | Not seen for at least this many seconds. |
| `center`, `limit` | As for stations: the last confirmed position and 20 rows by default. |
| `radius_ly` | 0 to 100,000. The default is 100, or no bound when `name_prefix` is set. |

An empty list applies no cutoff. An unknown field, an unknown star class, a blank
name or a range that no system can satisfy yields HTTP 400
`invalid_system_query`.

A system whose value is unknown never satisfies a cutoff on that value. Few
systems have a known star class or body count, and far fewer a population, so
an empty result is not evidence of absence.

Rows are ordered by distance, then by address. Each has a decimal-string
`system_address`, `system_name`, `coords`, `distance_ly`, `main_star_class`
with its subtype, `body_count`, `population`, `allegiance`, `observed_at` and
`observation_age_seconds`. Unknown values are null. `observed_at` is the newest
observation of the name or position, which every report of a system carries. An
observation more than five minutes in the future has no age and does not count
as recently seen.

### Partial searches

System rows are scattered on disk, so a search has a budget: it starts no new
batch after 3.5 seconds or 200,000 systems. When the budget ends first,
`search_complete` is false, and the results are exact only nearer than
`searched_radius_ly`. Nothing is claimed beyond that distance.

`searched_radius_ly` is measured on the galaxy plane, which never exceeds the
distance in space. In a finished search it is the distance that settled the
results, at most the radius. It is null for a finished name search without a
radius. A timeout before anything was read is an error, not an empty result.

| Search | Index | Migration |
| --- | --- | --- |
| A name prefix that at most about 2,000 systems share | `galaxy_system_prefix` | 0050 |
| `min_population` of 1 or more, or `allegiances` | `galaxy_system_settled_xz` | 0062 |
| A star class, body count or other population cutoff | `galaxy_system_described_xz` | 0062 |
| Anything else | `galaxy_system_xz` | 0050 |

A broader name prefix is an ordinary cutoff on the nearest-first search, which
may stop early. Without the [indexes from 0062](GALAXY-SYNC.md#index-systems-by-what-is-known-about-them)
a search reads every system by distance, says so in `limitations`, and stops
sooner. Only `galaxy_system_xz` is required. The tiered layout refuses the search.

## Nearest exploration targets

`POST /v1/galaxy/find-exploration-target` and the read-only MCP tool
`find_exploration_target` find the nearest bodies worth a visit. They use the
same credential, body cap and deadlines as the other searches.

```json
{"kind":"biology","genus":"Stratum","landable_only":true,"max_gravity_g":0.5,"center":[0,0,0],"radius_ly":200}
```

`kind` is required and chooses what makes a body worthwhile:

| `kind` | Bodies | Source |
| --- | --- | --- |
| `value` | Estimated mapped value above the projection's floor | `body_value`, migration 0054 |
| `biology` | At least one biological signal or reported genus | `body_signal`, migration 0053 |
| `first_footfall` | Landable, with no footfall or exobiology scan reported in the last 180 days | `body_footfall`, migration 0065 |

A body must satisfy every given cutoff. An unknown value never satisfies one.

| Field | Kinds | Meaning |
| --- | --- | --- |
| `landable_only` | all | Only bodies known to be landable. Always so for `first_footfall`. |
| `max_arrival_ls` | all | Distance from the arrival star in light seconds. |
| `max_age_seconds` | all | Observed within this many seconds. |
| `sort` | `value` | `distance` (default), or `value` for the highest estimates in the radius. Other kinds accept only `distance`. |
| `min_value` | `value` | Estimated mapped value in credits. |
| `genus` | `biology` | A localized genus name, ignoring case, or its codex symbol. |
| `include_unconfirmed` | `biology` | With `genus`, also return bodies whose genera are unreported. |
| `min_bio_count` | `biology` | Number of biological signals, from 1. |
| `max_gravity_g` | `biology` | Surface gravity in g. |
| `atmosphere` | `biology` | One atmosphere, such as `thin ammonia`. |
| `center`, `radius_ly`, `limit` | all | As for stations. |

`GENERA` and `ATMOSPHERES` in the [query types](../edda-domain/src/query.rs) and
the MCP schema list the accepted names. An unlisted name, an unknown field, a
cutoff of another kind or a value out of range yields HTTP 400
`invalid_exploration_query`. A body without an atmosphere is stored like one
whose atmosphere is unknown, so no value of `atmosphere` finds it.

Rows are ordered by distance, then by address and body ID. With `sort: "value"`
the estimate comes first. Every row has `system_address` and `body_id` as decimal
strings, `system_name`, `body_name`, `coords`, `distance_ly`, `sub_type`,
`landable`, `distance_to_arrival_ls`, `observed_at` and
`observation_age_seconds`. Unknown values are null. Only bodies that public scans
reported have a known name. An observation more than five minutes in the future
has no age and does not satisfy `max_age_seconds`.

Partial searches work [as for systems](#partial-searches), with a budget of
three seconds or 1,000,000 bodies. With `sort: "value"`, a partial answer ranks
only the bodies nearer than `searched_radius_ly`. Each kind needs read access to
its own table and spatial index. Without them it fails with
`galaxy_query_unavailable`, and the other kinds keep working. The tiered layout
refuses the search.

### Value

Rows add `est_value_mapped`, `est_value_unmapped` and `terraform_state`. The
[estimates](GALAXY-SYNC.md#estimated-body-values) assume that others have already
discovered and mapped the body, without an efficiency bonus. Bodies at or below
the configured floor are not stored, so a lower `min_value` finds no more.
Landability comes from body signals and public scans. It is unknown for many
bodies, and `landable_only` leaves those out.

### Biology

Rows add `genuses` (codex symbols), `genus_names` in the same order,
`genuses_observed_at`, `biological_count`, `gravity_g`, `atmosphere_type` and
`confirmation`:

- `dss`: a surface scan reported the genera.
- `fss_only`: the body has biological signals, but no scan has reported its
  genera. A genus search leaves it out unless `include_unconfirmed` is set,
  because it may not have the genus. Searches without a genus include it.

`observed_at` is the newest report of the count or the genera. A later count can
leave `genuses_observed_at` much older. A genus does not establish a species,
variant or value.

### No footfall reported

Rows add `footfall_status`, always `no_footfall_reported`, and
`system_population`. The status is what one public scan reported at
`observed_at`. It does not prove that nobody has landed, so show it with its
age. The [source](GALAXY-SYNC.md#reported-footfall) covers only landable bodies
in recent public scans.

A body is left out once a public message of the last 180 days shows a visit: a
scan that reports a footfall, or an exobiology scan of a species on the body. The
visit counts even if a later scan again reports no footfall.

Design decision: Bodies in a system with a known population above zero are left
out, because their reports are unreliable. The search checks the current
population, since a report can be older than the population. A null
`system_population` means unknown.

## Dashboard routes

`POST /v1/dashboard/search/commodities`, `POST /v1/dashboard/search/stations`,
`POST /v1/dashboard/search/systems` and `POST /v1/dashboard/search/exploration`
run the same searches for the dashboard's
[Search page](../apps/edda-ui/README.md#search). They take the same JSON bodies
and return the same responses as `/v1/galaxy/find-commodity`,
`/v1/galaxy/find-station`, `/v1/galaxy/find-system` and
`/v1/galaxy/find-exploration-target`, with the same 4 KiB body cap, five-second
read deadline and seven-second total deadline. The dashboard routes share two
request slots, separate from the API routes' slots. Both sets share the galaxy
pool's two connections.

They authorize like the other dashboard feeds. In token mode they require the
reader credential. In trusted-device mode, credentials are ignored and a request
is accepted unless its `Origin` does not match `Host` or its `Sec-Fetch-Site` is
`cross-site`; those requests get HTTP 403 `dashboard_origin_refused`.

## Search errors

| Status | `error` | Meaning |
| --- | --- | --- |
| 400 | `invalid_commodity_query`, `invalid_station_query`, `invalid_system_query`, `invalid_exploration_query` | Malformed body, unknown field or value out of range. |
| 401 | | Missing or wrong credential. |
| 408 | | The body did not arrive within five seconds. |
| 409 | `center_unavailable…` | No `center` was sent and no confirmed commander position is known. |
| 413 | | The body exceeds 4 KiB. |
| 429 | | Both request slots are busy. |
| 503 | `galaxy_query_timeout` | The statement timeout or the total deadline ended the search. Try a smaller radius. |
| 503 | `galaxy_query_busy` | Other searches held every database connection. Try again shortly. |
| 503 | `galaxy_query_unavailable` | The database refused or failed the search. |
| 503 | `galaxy_unavailable` | No galaxy database is configured. |

Design decision: A search canceled by the five-second statement timeout reports
`galaxy_query_timeout`, as one stopped by the total deadline does. Callers can
then tell a search that is too wide from a database failure.

## Activation owned by the operator

Large regional catalogs also require the explicit market-index upgrade:
`PGDATABASE=edda-dev cargo run -p edda-galaxy --example migrate-online`.
It builds migrations 0037 and 0038 concurrently: commodity names and exact
station system addresses, without indexing stock or price values. This does not
restart the API or ingestion clients. See the
[online migration contract](../edda-galaxy/README.md#online-commodity-key-index)
for timeouts, interruption recovery and schema auditing. Query code changes
still require rebuilding and restarting the operator-managed API.

Build the updated API and MCP binaries. Before enabling queries, provision the additive galaxy schema using the separate galaxy maintenance workflow. Configure the pool with `--galaxy-database <database> --galaxy-user <login>` (config keys `galaxy_database` and `galaxy_user`). The default configuration uses a dedicated public read-only login. Without a configured reader the route remains authenticated and reports HTTP 503 `galaxy_unavailable` after validation/center resolution.

Grant that login CONNECT to the dedicated database, USAGE on `edda_galaxy`, and SELECT on the galaxy query relations. It must have no ownership, writes, private-schema access, administrative/delegating privileges or reachable privileged roles. The API reuses the public catalog capability audit on every new pool connection and refuses executable galaxy SECURITY DEFINER capabilities. Connections default to read-only transactions, two connections maximum, a 3-second acquisition timeout and a 5-second statement timeout; the complete query, including confirmed-position resolution, has a 7-second deadline after body receipt. No migrations or role grants run in the query service. Commander SQL authority and MCP public catalog configuration remain separate.

Use `--galaxy-database-host <hostname-or-IP>` and `--galaxy-database-port <port>`
(config keys `galaxy_database_host` and `galaxy_database_port`) to override the
PostgreSQL endpoint for this pool. Both options require a configured database
and login. Supply IPv6 addresses without brackets and ports from 1 through
65535. Omitted fields use the existing PostgreSQL defaults. When either
override is set, SQLx resolves pgpass using the effective host, port, database,
and login. Without an override, pgpass is looked up with the operating-system
user name, so set `--galaxy-database-host` (even `localhost`) for a login whose
password lives in pgpass.

In a trusted single-operator legacy setup, set `--galaxy-allow-privileged-login`
(config key `galaxy_allow_privileged_login = true`) to allow the database owner
or another privileged login. This bypasses the public-reader capability and
galaxy SECURITY DEFINER checks. Sessions keep their read-only transaction
default and existing timeouts. The login retains its PostgreSQL privileges,
including the ability to change the transaction default. The API rejects this
option at startup when `--galaxy-market-ledger` is set.

The operator must restart the API with the selected database/reader options and restart the MCP client process to advertise the new tool. Implementation and tests do not restart the running service, edit runtime configuration or migrate `edda-dev`.

## Verification

For tiered V1, the operator first installs/audits migration 0039 using
`cargo run --release -p edda-galaxy-sync --bin galaxy-schema -- install` and `audit`,
with the intended dedicated database supplied through DATABASE_URL. This does
not load data, provision credentials or switch the application. To prepare an
existing restricted role, run the same binary's `grant-query-reader --role <role>`.
As the PostgreSQL operator, set `ALTER ROLE <role> SET temp_file_limit='64MB';` before
opening new application connections. Existing broad legacy SELECT grants are not
appropriate for the tiered query role: raw expired/legacy market payloads must be
unreadable. Startup audits the full membership closure and schema history.

Once conversion/ledger/cutover acceptance passes, the operator can add
`--galaxy-market-ledger <measured-ledger.json>` to the existing API database/user
arguments and restart it themselves. Ledger fields and validity are the strict
`VerifiedCharges` contract; total market cap is 1 GiB, all values/provenance/
structures/files/staging/retained market backups included. The producer must
refresh measured charges within their at-most-60-second window; production of
that complete ledger is still pending. Missing/stale/unknown allocation refuses
queries. Do not activate using fabricated zero charges from synthetic tests.

Tiered queries always apply the hard 30-day observation-age bound and earlier
eviction; max_age_seconds may narrow it. Stock zero/empty/unknown and evicted heads
never fall back to older stock. Geometry uses reconciled directory/overlay fields
in one snapshot, and canonical-support-v1 provenance is explicit. Serialized
nearest results/canonical response are bounded to 8 MiB; candidate transfers use
32-row pages rather than retaining all matches. Per-backend temporary files are capped
at 64 MiB, independently of the overall storage ledger. These settings do not
provide a whole-filesystem quota. No server was started or restarted by tests.

Owned fixture commands:

```sh
cargo test -p edda-catalog --test market_reader -- --ignored
cargo test -p edda-ingest-api --lib -- --ignored --exact galaxy::tiered_tests::tiered_route_uses_one_commander_query_and_fresh_ledger
```

They start only isolated disposable PostgreSQL and exercise HTTP in-process;
they never launch an Edda application server or target live application data.

`cargo test -p edda-ingest-api --lib galaxy_route` covers bearer audiences, invalid arguments, unknown fields, unknown center, explicit center without commander context, and retained confirmed context. `cargo test -p edda-mcp-server --test galaxy_bridge` uses a real stdio MCP subprocess and synthetic authenticated HTTP API to check discovery, schemas, calls, defaults, filtering arguments, validation and unauthorized forwarding. Existing bridge and HTTP transport tests cover the expanded tool inventory and preserved transport controls.

The explicitly invoked disposable integration test is `cargo test -p edda-ingest-api --lib galaxy_route -- --include-ignored`. It creates its own `edda_test_*` database and role, installs the galaxy schema there, ingests two market fixtures, checks nearest order/prices/age/provenance and material non-matching, verifies that an omitted center orders markets by the confirmed position, then confirms write grants and executable galaxy SECURITY DEFINER functions make the reader fail closed. It was run successfully; it does not use `edda-dev`.

`cargo test -p edda-ingest-api --lib galaxy_pool_owner_login -- --ignored`
uses an existing local PostgreSQL server and a disposable database to verify
that the default pool refuses the owner login and the opt-in pool allows reads
while rejecting writes in its default read-only transactions.
