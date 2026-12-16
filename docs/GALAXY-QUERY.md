# Nearest system and body queries

Markets, stations, modules and ships are searched in the typed tables. See
[searches in the typed galaxy tables](GALAXY-SEARCH.md), which also know more
filters for systems and bodies.

See the [galaxy batch read](GALAXY-SYNC.md#read-a-batch-of-projected-systems)
for projected system and station facts by address. For every retained fact about
one system, use `GET /v1/galaxy/system/{address}`. It returns the system, its
bodies and its stations, each merged from the dump record and newer EDDN
observations. Stations follow their newest known position, so a carrier that has
left is not listed. See [merged system reads](../edda-galaxy/README.md#merged-system-reads)
for field shapes and limits.

## Requests

Every search is a `POST` with a JSON body of at most 4 KiB that needs the private
reader's bearer credential. Collector and cache-interest credentials do not
authorize it. The read-only MCP tools forward their requests through the same
routes, so they need no database of their own.

`center` is `[x, y, z]` in light years, each within ±10,000,000. Without it, the
API starts from the last confirmed journal position of the commander. It never
substitutes a selected destination, an origin or a guess: without a confirmed
position the answer is HTTP 409 `center_unavailable`. An old confirmed position
remains usable, and `center_context` preserves its evidence. An explicit center
does not read the commander's context at all, so it also works while the collector
is offline. `limit` is 1 to 100 and 20 if left out.

Authentication precedes body buffering. A body has five seconds to arrive, and at
most two requests can occupy the routes at once. Responses use
`Cache-Control: no-store`. No upstream source is contacted during a search.

## Nearest system queries

`POST /v1/galaxy/find-system` and the read-only MCP tool `find_system` find the
nearest known systems that satisfy optional cutoffs.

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
| `center`, `limit` | The last confirmed position and 20 rows by default. |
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
`find_exploration_target` find the nearest bodies worth a visit.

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
| `center`, `radius_ly`, `limit` | all | The last confirmed position, 100 light years and 20 rows by default. |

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

`POST /v1/dashboard/search/systems` and `POST /v1/dashboard/search/exploration`
run the same searches for the dashboard's
[Search page](../apps/edda-ui/README.md#search). They take the same JSON bodies
and return the same responses as `/v1/galaxy/find-system` and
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
| 400 | `invalid_system_query`, `invalid_exploration_query` | Malformed body, unknown field or value out of range. |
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
including the ability to change the transaction default.

The operator must restart the API with the selected database/reader options and restart the MCP client process to advertise the new tool. Implementation and tests do not restart the running service, edit runtime configuration or migrate `edda-dev`.

## Verification

`cargo test -p edda-ingest-api --lib galaxy` covers credentials, invalid
arguments, an unknown center and the limits of a request body.
`cargo test -p edda-mcp-server --test galaxy_bridge` uses a real stdio MCP
subprocess and a synthetic API to check discovery, schemas, calls, defaults,
validation and refused credentials. The tests that start their own PostgreSQL run
with `-- --ignored`. One of them checks that a reader with a write grant or an
executable SECURITY DEFINER function in the galaxy schema is refused.

`cargo test -p edda-ingest-api --lib galaxy_pool_owner_login -- --ignored`
uses an existing local PostgreSQL server and a disposable database to verify
that the default pool refuses the owner login and the opt-in pool allows reads
while rejecting writes in its default read-only transactions.
