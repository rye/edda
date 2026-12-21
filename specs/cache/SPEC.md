# Cache policy and demand boundary

Status: bounded policy/demand/controller implementation in `edd-cache` and
`eddington cache-controller`, verified with disposable PostgreSQL and HTTP tests.
Closed cache SQL capabilities, default restricted startup, real-login isolation,
controller crash/restart and MCP demand-client composition are verified.
Resource watermarks/cost measurements, importer closed merge/recovery and broader
runtime acceptance remain unfinished. No live controller or eviction policy is
enabled. See [implementation](../../docs/CACHE-CONTROLLER.md).

The catalog now supplies source/system/tier coverage, generation counters,
bounded persisted eviction plans and a private revisioned guard projection.
Missing/stale/expired protection refuses catalog eviction. The controller now
persists minimum confirmed interest, finite configured admission/rate/byte
budgets, containment coalescing, expiry/cooldown, pins and source-wait receipts.
Interest/pin/lease changes invalidate guards transactionally. Complete bounded
guard snapshots include the exact protected sphere, pins and active leases;
missing confirmed position refuses protection certification. These ports do
not enable production eviction or complete the remaining runtime requirements.

## Ownership

Own geographic priority calculation, bounded hydration-demand admission, retention policy versions, demand rollups, pins and dry-run/execute cache plans. Read catalog coverage/resource summaries and the minimum authorized commander-interest projection. Request durable jobs through ingestion-owned ports and detail eviction through catalog-owned ports. Do not parse journals, interpret provider payloads or mutate permanent identities.

The controller is a separate process. It exposes a private authenticated demand endpoint for MCP and an operator-only status/plan interface. It can read coarse interest `(commander_id, confirmed_position, observed_at, active/stale)` but cannot read raw journals, material inventory, names or planned route. This operational use of location does not publish location as catalog data.

## Search-triggered hydration

`POST /internal/v1/hydration-demands` accepts an authorized scope token, bounded center/radius, detail tier, query fingerprint and idempotency key. Scope token is derived from server authentication, never accepted directly as another commander ID from a tool argument. Only permitted tiers and finite validated coordinates/radii are accepted.

Return a receipt with `accepted`, `coalesced`, `rate_limited`, `rejected_budget`, or `unavailable`, plus demand ID, expiry and reason. Acceptance means intent admitted, not bytes available or completion promised. Queue/source status separately reports waiting for a future source scan. Search-triggered hydration never schedules a full upstream dump scan, including on the first request. It uses already available indexed/staged bytes or bounded scoped sources; otherwise it waits for operator-scheduled source preparation.

Apply per-principal request-rate caps, bounded active scopes, radius/system/estimated-byte caps, expiry, cooldown and global work budget. Coalesce overlaps conservatively. Unknown cost uses a conservative cap or operator review, not unlimited admission. Numeric defaults remain open; production auto-hydration requires configured finite limits. Demand-store failure leaves the search result usable with an explicit unavailable receipt.

## Priority policy

Single configured commander's confirmed position drives priority. Explicit search demands and operator pins supplement it. Planned route/target never changes the confirmed center. `PriorityProvider` accepts a frozen interest snapshot, coverage, freshness and cost estimates; returns ranked bounded requests with reason codes. Keep commander keys for future extension without implementing multi-user fairness/billing now.

Initial commander-centered hydration targets a sphere of radius 150 light-years. Given commander position (cx,cy,cz), include a system when (x-cx)^2 + (y-cy)^2 + (z-cz)^2 <= 150^2. Coordinates already use Cartesian light-years; no angular/surface conversion is needed. Use a bounding cube for index pruning followed by this exact test. Radius is a hydration target, not a restriction on explicit query centers or proof of complete source coverage. Protection, optional pins, larger-radius falloff and admission caps remain to be refined. Protection means do not evict eligible protected detail and prioritize gaps; it cannot guarantee unavailable provider data or exceed physical capacity. Stale interest is retained with reduced priority according to explicit policy. Reads never make observations fresh. Update scores periodically or on persisted interest revision; polling is correctness, notifications merely reduce latency.

## Eviction safety

Generate versioned dry-run plans before enabling bounded execution. Use high/low watermarks to avoid thrashing; earlier 75/65 percent values are tuning proposals. Keep permanent identity/coordinates, compact body identities, pins, protected regions and active leases. Recheck generation, latest pins/interest and leases at execution, not only planning time.

Catalog deletion and coverage downgrade commit together. The executor cannot issue arbitrary generated SQL or cascade into permanent identity. Read age, source age and access buckets are separate. Row deletion provides reusable database space; it does not promise immediate filesystem shrinkage. Disk emergency with no eligible rows stops new work and alerts rather than violating protection.

An explicit [bounded watermark selector](../../docs/CACHE-WATERMARK-SELECTION.md)
now ranks eligible detail within a finite system-ID page using versioned source
age/distance policy and catalog-owned row/byte cost probes. It freezes policy,
interest, catalog/guard generation and resource observation, then uses the
existing guarded saved-plan executor. Unknown/stale evidence, no eligible work
and exhausted budgets remain visible. This supplies a dry-run selection port;
it enables no automatic eviction or production policy and promises no physical
space recovery.

## Verification

Verify repeated MCP searches cannot bypass admission limits, unavailable gzip detail stays source-waiting, commander movement changes priority without rescanning, expired demand loses influence, stale plans cannot evict newly protected data, and failed demand admission does not fail completed searches. Emit admitted/rejected demand, source-wait, protected gaps, estimated/actual bytes and rehydration-thrash metrics.
