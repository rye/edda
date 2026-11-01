# Nearest commodity queries

`POST /v1/galaxy/find-commodity` accepts the existing private-reader bearer credential. Collector and cache-interest credentials do not authorize it. MCP advertises the read-only `find_commodity` tool and forwards its request through this same authenticated HTTP route; it needs no MCP catalog database configuration. Existing public body/system catalog tools retain their direct restricted reader and hydration behavior.

```json
{"commodity":"gold","center":[0,0,0],"radius_ly":100,"limit":20,"min_stock":1,"max_age_seconds":null,"include_carriers":true}
```

Only `commodity` is required. Defaults are radius 100 light years, limit 20, minimum stock 1, no observation-age cutoff, and carriers included. `center` is an optional three-number `[x,y,z]` coordinate array in light years (`center_ly` is accepted as an alias). Radius is 0–100,000, limit is 1–100, stock and age must fit signed 64-bit integers, and all coordinates must be finite and within ±10,000,000 light years. Unknown fields and malformed requests are rejected. Authentication precedes body buffering. Request bodies are capped at 4 KiB with a five-second read deadline; at most two requests can occupy the route concurrently. Responses use `Cache-Control: no-store`.

With no center, the API reads the authorized commander's last confirmed journal position. It never substitutes a selected destination, origin or guessed location. Missing coordinates yield HTTP 409 `center_unavailable` with instructions to supply a center. Old confirmed positions remain usable; `center_context` preserves location evidence and transport-gap state. Explicit coordinates bypass commander context entirely, so public searches work when the commander collector is offline or private context is unavailable.

The query asks where the commander can **buy** the commodity: markets selling positive stock, ordered by spatial distance. Use an actual market commodity name or symbol. Raw/encoded/manufactured engineering materials are not interchangeable with market commodities; no fuzzy substitution or invented commodity match is performed. Unknown symbols and empty results must be interpreted using the galaxy store's returned status and coverage, rather than as proof that no market exists.

The galaxy crate's result is preserved, including distance, stock, market prices, observation timestamps, provenance, and partial coverage limitations. The API adds `commodity_symbol` to matched rows, derives nullable `observation_age_seconds` from each source timestamp, and adds `center_context`. Observations are evidence, not a reservation or a live availability guarantee. Carrier locations can change. No EDDN, Spansh or other upstream source is contacted during a query; acquisition runs independently. The permanent `edda_galaxy` store is independent of the regional catalog's eviction policy.

## Activation owned by the operator

Large regional catalogs also require the explicit market-index upgrade:
`PGDATABASE=edda-dev cargo run -p edda-galaxy --example migrate-online`.
It builds migrations 0037 and 0038 concurrently: commodity names and exact
station system addresses, without indexing stock or price values. This does not
restart the API or ingestion clients. See the
[online migration contract](../crates/edda-galaxy/README.md#online-commodity-key-index)
for timeouts, interruption recovery and schema auditing. Query code changes
still require rebuilding and restarting the operator-managed API.

Build the updated API and MCP binaries. Before enabling queries, provision the additive galaxy schema using the separate galaxy maintenance workflow and a dedicated public read-only login. The API accepts `--galaxy-database <database> --galaxy-user <restricted-reader>` (equivalent config keys `galaxy_database` and `galaxy_user`). Neither option is enabled by default. Without a configured reader the route remains authenticated and reports HTTP 503 `galaxy_unavailable` after validation/center resolution.

Grant that login CONNECT to the dedicated database, USAGE on `edda_galaxy`, and SELECT on the galaxy query relations. It must have no ownership, writes, private-schema access, administrative/delegating privileges or reachable privileged roles. The API reuses the public catalog capability audit on every new pool connection and refuses executable galaxy SECURITY DEFINER capabilities. Connections default to read-only transactions, two connections maximum, a 3-second acquisition timeout and a 5-second statement timeout; the complete query, including confirmed-position resolution, has a 7-second deadline after body receipt. No migrations or role grants run in the query service. Commander SQL authority and MCP public catalog configuration remain separate.

The operator must restart the API with the selected database/reader options and restart the MCP client process to advertise the new tool. Implementation and tests do not restart the running service, edit runtime configuration or migrate `edda-dev`.

## Verification

`cargo test -p edda-ingest-api --lib galaxy_route` covers bearer audiences, invalid arguments, unknown fields, unknown center, explicit center without commander context, and retained confirmed context. `cargo test -p edda-mcp-server --test galaxy_bridge` uses a real stdio MCP subprocess and synthetic authenticated HTTP API to check discovery, schemas, calls, defaults, filtering arguments, validation and unauthorized forwarding. Existing bridge and HTTP transport tests cover the expanded tool inventory and preserved transport controls.

The explicitly invoked disposable integration test is `cargo test -p edda-ingest-api --lib galaxy_route -- --include-ignored`. It creates its own `edda_test_*` database and role, installs the galaxy schema there, ingests two market fixtures, checks nearest order/prices/age/provenance and material non-matching, verifies that an omitted center orders markets by the confirmed position, then confirms write grants and executable galaxy SECURITY DEFINER functions make the reader fail closed. It was run successfully; it does not use `edda-dev`.
