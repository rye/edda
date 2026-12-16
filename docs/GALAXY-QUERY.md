# Galaxy query routes

Bodies, markets, stations, modules and ships are searched in the typed tables. See
[searches in the typed galaxy tables](GALAXY-SEARCH.md), which also know more
filters for systems.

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

## Dashboard routes

`POST /v1/dashboard/search/systems` runs the same search for the dashboard's
[Search page](../apps/edda-ui/README.md#search). It takes the same JSON body and
returns the same response as `/v1/galaxy/find-system`, with the same 4 KiB body cap, five-second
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
| 400 | `invalid_system_query` | Malformed body, unknown field or value out of range. |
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
