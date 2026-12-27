# Galaxy query routes

This page is about what the galaxy routes have in common: requests, limits, errors
and how to switch them on. For what they can find, see
[searches in the typed galaxy tables](GALAXY-SEARCH.md).

## Requests

Every search is a `POST` with a JSON body of at most 4 KiB that needs the private
reader's bearer credential. Collector and cache-interest credentials do not
authorize it. The read-only MCP tools forward their requests through the same
routes, so they need no database of their own.

`center` is `[x, y, z]` in light years, each within ±100,000. Without it, the
API starts from the last confirmed journal position of the commander. It never
substitutes a selected destination, an origin or a guess: without a confirmed
position the answer is HTTP 409 `center_unavailable`. An old confirmed position
remains usable, and `center_context` preserves its evidence. An explicit center
does not read the commander's context at all, so it also works while the collector
is offline. `limit` is 1 to 100 and 20 if left out.

Authentication precedes body buffering. A body has five seconds to arrive, and at
most two requests can occupy the routes at once. Responses use
`Cache-Control: no-store`. No upstream source is contacted during a search.

## Dashboard routes

`POST /v1/dashboard/search/galaxy/…` runs the same searches for the dashboard's
[Search page](../apps/edd-ui/README.md#search). These routes take the same JSON
bodies and return the same responses as `/v1/galaxy/search/…`, with the same
4 KiB body cap, five-second read deadline and seven-second total deadline. They
share two request slots, separate from the API routes' slots. The lookup of
[names](GALAXY-SEARCH.md#stations-and-bodies-by-name) has two more, and a body cap of 1 KiB. All
share the galaxy pool's two connections.

Both can [continue a partial search](GALAXY-SEARCH.md#continue-a-partial-search).

They authorize like the other dashboard feeds. In token mode they require the
reader credential. In trusted-device mode, credentials are ignored and a request
is accepted unless its `Origin` does not match `Host` or its `Sec-Fetch-Site` is
`cross-site`; those requests get HTTP 403 `dashboard_origin_refused`.

## Search errors

| Status | `error` | Meaning |
| --- | --- | --- |
| 400 | `refused` | Malformed body, unknown field or value out of range. `detail` says which. |
| 401 | | Missing or wrong credential. |
| 408 | | The body did not arrive within five seconds. |
| 409 | `center_unavailable…` | No `center`, or `from_system` for a route, was sent and no confirmed commander position is known. |
| 409, 410 | `search_continuation_…` | A partial search can't go on. See [its errors](GALAXY-SEARCH.md#errors). |
| 413 | | The body exceeds 4 KiB. |
| 429 | | Both request slots are busy. |
| 503 | `galaxy_query_timeout` | The statement timeout or the total deadline ended the search. Try a smaller radius. |
| 503 | `galaxy_query_busy` | Other searches held every database connection. Try again shortly. |
| 503 | `galaxy_query_unavailable` | The database refused or failed the search. |
| 503 | `typed_galaxy_unavailable` | No galaxy database is configured, or its typed tables are not ready. |

Design decision: A search canceled by the five-second statement timeout reports
`galaxy_query_timeout`, as one stopped by the total deadline does. Callers can
then tell a search that is too wide from a database failure.

## Activation owned by the operator

Build the updated `eddington` binary. Before enabling queries, provision the additive galaxy schema using the separate galaxy maintenance workflow. Configure the pool with `--galaxy-database <database> --galaxy-user <login>` (config keys `galaxy_database` and `galaxy_user`). The default configuration uses a dedicated public read-only login. Without a configured reader the route remains authenticated and reports HTTP 503 `typed_galaxy_unavailable` after validation.

Grant that login CONNECT to the dedicated database, USAGE on `edda_galaxy`, and SELECT on the galaxy query relations. It must have no ownership, writes, private-schema access, administrative/delegating privileges or reachable privileged roles. The API reuses the public catalog capability audit on every new pool connection and refuses executable galaxy SECURITY DEFINER capabilities. Connections default to read-only transactions, two connections maximum, a 3-second acquisition timeout and a 5-second statement timeout; the complete query, including confirmed-position resolution, has a 7-second deadline after body receipt. No migrations or role grants run in the query service. Commander SQL authority and MCP public catalog configuration remain separate.

Use `--galaxy-database-host <hostname-or-IP>` and `--galaxy-database-port <port>`
(config keys `galaxy_database_host` and `galaxy_database_port`) to override the
PostgreSQL endpoint for this pool. Both options require a configured database
and login. Supply IPv6 addresses without brackets and ports from 1 through
65535. Omitted fields use the existing PostgreSQL defaults. An IP address goes
before a `PGHOSTADDR` in the environment. A host name can't, so the connection
is refused until `PGHOSTADDR` is unset. When either override is set, SQLx resolves pgpass using the effective host, port, database,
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

`cargo test -p edd-ingest-api --lib galaxy` covers credentials, invalid
arguments, an unknown center and the limits of a request body.
`cargo test -p edd-mcp-server --test galaxy_bridge` uses a real stdio MCP
subprocess and a synthetic API to check discovery, schemas, calls, defaults,
validation and refused credentials. The tests that start their own PostgreSQL run
with `-- --ignored`. One of them checks that a reader with a write grant or an
executable SECURITY DEFINER function in the galaxy schema is refused.

`cargo test -p edd-ingest-api --lib galaxy_pool_owner_login -- --ignored`
uses an existing local PostgreSQL server and a disposable database to verify
that the default pool refuses the owner login and the opt-in pool allows reads
while rejecting writes in its default read-only transactions.
