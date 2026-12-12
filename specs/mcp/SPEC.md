# MCP and agent interface boundary

Status: proposed contract. Package: `edda-mcp`; executable: `edda-mcp-server`.

## Implemented local bridge proof

The default implementation is a local stdio adapter, described in
[`docs/MCP-BRIDGE.md`](../../docs/MCP-BRIDGE.md). A separately enabled
[authenticated HTTP backend](../../docs/MCP-HTTP.md) binds only to loopback for
a configured static client and trusted TLS proxy; external client/proxy
integration remains separate. The bridge guide lists the sixteen
[advertised tools](../../docs/MCP-BRIDGE.md#advertised-tools), including the read-only
[`suggest_construction_haul`](../../docs/CONSTRUCTION-QUERIES.md#suggest-a-construction-haul).
Commander reads use the authenticated ingestion API; catalog material search uses a restricted
SELECT-only PostgreSQL role. Owner, admin and catalog-write credentials are
refused. Optional separately authenticated post-query hydration intent is
implemented with normalized minute-bounded retry keys and a one-second
sub-budget. The result remains usable on admission failure; request_hydration=false
suppresses submission. Search metadata declares this side effect. There are no
source downloads or default public listener in this adapter.
The live proof successfully initialized MCP, discovered tools and read confirmed
commander context from the development server. A five-second live event wait
timed out without matching events; this verifies connectivity, not delivery of
a new real game event or speech inside ChatGPT.

`wait_for_events` is a client-initiated, time-limited subscription. It does not
wake an idle agent or provide autonomous notifications. ChatGPT hosted MCP Events
uses a distinct webhook subscription integration; whether it can deliver into an
ongoing local voice conversation remains unverified. Local host registration also
does not establish that an already-running conversation has discovered the tools.
The remaining sections describe the intended broader interface, not tools already
implemented by this proof.

Current HTTP acceptance covers fixed principal/credential scope, exact Host and
Origin, bounded stateless SDK requests, disconnect/timeout capacity release,
direct upstream clients and query readiness through an owned database restart.
OAuth/discovery, actual TLS/client deployment and credential rotation remain
open. [Reader scope](../../docs/READER-SCOPE.md) audits dormant SET ROLE access
without requiring a new role binding or changing legacy reader LOGIN setup.

## Ownership

Own authenticated MCP transport, tool JSON Schemas, principal-to-private-scope mapping, request limits, cancellation, typed error rendering and submission of bounded hydration suggestions. Use the official Rust MCP SDK after verifying its supported version during implementation. Business query semantics live in search; no source parser, reducer, cache scoring or catalog-write credential belongs here.

Serve Streamable HTTP at `/mcp` behind TLS with client-compatible authentication. Exact OAuth/discovery setup depends on the target client and remains an integration decision. Do not treat a network-accessible endpoint or a database connection as authorization. Collector and internal-demand credentials have distinct audiences/scopes.

## Tools

Expose `get_commander_context`, `get_material_inventory`, `get_system`, `get_body`, `search_bodies`, and `get_cache_coverage`. Tools document units, maxima, optionality, coverage and stale-center policy. Do not advertise `find_farming_sites`, feature analysis, station/market queries or arbitrary SQL in the initial server.

Responses preserve typed source/coverage semantics. Material percentage describes planetary composition only. Tool descriptions cannot imply confirmed harvesting sites or guaranteed yields. External strings and provider metadata are untrusted content, never instructions to execute.

## Read access and hydration side effect

The user's search-triggered hydration choice means some search requests have a bounded background side effect. The MCP process retains read-only SQL privileges. After obtaining a search result and hydration suggestion, it can call the cache controller's private demand endpoint using a separate narrowly scoped service credential and delegated principal scope.

An admitted demand cannot alter the synchronous result or imply that missing data was already searched. Return the receipt with status and reason, including unavailable/rate-limited/controller-unreachable. Demand timeout is a short sub-budget within the ordinary tool deadline. A controller outage does not discard an otherwise successful query. Idempotency key derives from principal, normalized request and a bounded demand window, avoiding a unique demand per retry.

Tool metadata must honestly describe this behavior: hydration-enabled search is not universally annotated as side-effect-free/read-only merely because catalog SQL is SELECT-only. Pure lookup tools can carry read-only hints. The side effect is documented as bounded internal cache demand, with no commander mutation or arbitrary upstream action.

## Limits and verification

Enforce schema validation, fixed page/radius caps, per-principal concurrency, server-side query deadline and response-byte cap. Proposed ordinary deadline is 10 seconds. Database timeout/cancellation outlives neither request nor budget. Do not log credentials, raw private payloads or private search centers in public metrics.

Verify auth failures, scope isolation, malformed IDs/radii, cancellation, oversized responses, demand idempotency/budget rejection and cache-controller outage. Verify all advertised tools against protocol schemas and an actual compatible MCP client. No general SQL execution tool is exposed.
