# Eddington architectural boundaries

Status: working architectural draft, 24 October 2026, implementation checkpoint
updated 25 October. Eddington is the locked initiative name. This tree is the current
design; the [v0.3 technical specification](../../elite-dangerous-mcp-technical-spec.md)
is preserved as historical design input. New decisions here supersede conflicting
scope in that document. Journal transport/private projections, bounded regional
preparation, sample catalog/material search, source-relative coverage/retention
ports, public lookup tools and bounded durable prepared-source jobs exist.
Restricted cache SQL capabilities, controller process recovery, MCP demand,
bounded BroadScan, closed importer merge ports and recovery have isolated proofs.
Optional direct TLS, corrected-parser authority upgrade and bounded complete-record
Spansh quarantine are implemented slices; they do not establish deployment or
full-source scale. The [acceptance matrix](../../docs/CORE-ACCEPTANCE.md) owns current
acceptance status; [crate boundaries](../../docs/CRATE-BOUNDARIES.md) records the
application/module ownership.

## Product and scope

Eddington combines a public, reported galaxy catalog with private commander context to find nearby landable bodies containing requested raw materials. Planetary composition is an observation, never a promise of harvesting yield. Coverage and observation age accompany results.

Initial scope includes known-system identities and coordinates, regional body trees and material composition, journal-confirmed location, engineering inventory, typed MCP tools, and bounded background hydration. Stations, markets, Powerplay, farming-site evidence/confirmation, feature correlations, trade arithmetic, route optimization, and derived spatial archives are outside initial component contracts. There are no placeholder tables or tools for these features in the initial migrations.

## Decisions confirmed with the user

| Decision | Boundary consequence |
|---|---|
| Eddington is the initiative name | Use Eddington in product prose, `edd-*` for packages and executables |
| Separate binaries, allowed on one host | Process, resource, credential, and deployment boundaries are explicit |
| Collector forwards unchanged journal JSON lines; server is authoritative | Game parsing, normalization, replay/order and reduction belong to commander ingestion; supersedes earlier normalized uploads |
| Collector is thin and may run on a separate game PC | No dumps, archives, importer or database dependencies; outbound HTTPS only |
| Initial server is the laptop, reachable on LAN | No public Internet ingress/tunnel required initially |
| Backfill all available journal data | Durable checkpoints and deduplication prevent repeated test-start uploads |
| Imported journals do not expire for now | Retain one durable raw representation for server-side reconstruction |
| Initial commander hydration radius is 150 ly | Exact Cartesian sphere; coverage remains source/capacity bounded |
| Stations, markets, Powerplay deferred | Initial catalog contracts only cover systems and bodies/materials |
| Farming-site confirmation deferred | No evidence catalog or confirmed-site search in initial scope |
| Private observations remain private | No automatic journal-to-public-catalog projection |
| Searches can request bounded background hydration | Demand admission is an internal write capability, distinct from catalog reads |
| Eddington may use 8–16 GB RAM on a laptop | Bound combined Eddington process/database memory, not just importer buffers; this is Eddington’s allowance, not total machine RAM |
| Database budget is approximately 32–64 GB | Scope the retained catalog to measured capacity; preparation/source disk is flexible but should minimize redundant copies and unnecessary retention |
| Prototype representative small samples before full datasets | Initial preparation may take hours; validate resource costs before scaling |
| Background hydration may lag by minutes | Return partial results immediately and report pending coverage |
| Use last confirmed position after a session ends | Report age/staleness without requiring reconfirmation |
| Searches never schedule full upstream scans | Missing indexed sources wait for operator-scheduled preparation |
| Assume geographic neighbors are scattered in source order | Bound indexed-read amplification; evaluate geographic repacking |
| Private exploration suggestions and Mac speech authorized | Rules stay server-side; local speech is opt-in and never blocks journal receipt |
| Separate Mac event client selected | Server publishes a bounded private stream; clients own presentation/actions |
| Three component agents with root coordination | Catalog/query, exploration rules, and delivery can progress independently |

## Component map and proposed names

Names below are descriptive proposals; only Eddington itself is locked. Avoid mythological names for internal components because ownership should be visible in imports and operational logs.

| Component spec | Proposed Rust package(s) | Owns |
|---|---|---|
| [Domain](../domain/SPEC.md) | `edd-domain` | IDs, units, observation semantics, transport-safe primitives |
| [Catalog](../catalog/SPEC.md) | `edd-catalog` | Public identity, coordinates, body/material projections, coverage |
| [Sources](../sources/SPEC.md) | `edd-sources` (initial adapter crate) | Provider formats and normalization; separate source entry points |
| [Ingestion](../ingestion/SPEC.md) | `edd-ingestion`, `edd-prepared-source`; `edd-importer` (`eddington import`) | Artifacts, bounded staging, durable jobs and import execution; shared prepared-extract format |
| [Cache](../cache/SPEC.md) | `edd-cache`; `edd-cache-controller` (`eddington cache-controller`) | Demand admission, geographic priority, retention plans |
| [Journal](../journal/SPEC.md) | `edd-journal`; `edd-collector` (`eddington collector`) | Opaque journal line capture and durable transport |
| [Commander](../commander/SPEC.md) | `edd-commander`, `edd-commander-state`, `edd-journal-archive`; `edd-ingest-api` (`eddington ingest-api`) | Private ordered acceptance/storage; pure reduction/checkpoint codecs and bounded raw-archive format |
| [Exploration](../exploration/SPEC.md) | `edd-exploration` | Private per-body scan facts and explained DSS suggestions |
| [Events](../events/SPEC.md) | `edd-events`, `edd-event-narration`, `edd-events-client` | Private live fanout, event summaries and client actions |
| [Search](../search/SPEC.md) | `edd-search` | Typed spatial queries, coverage-aware results |
| [MCP](../mcp/SPEC.md) | `edd-mcp`; `edd-mcp-server` (`eddington mcp`) | Agent protocol, authentication, schemas, demand signaling |
| [Runtime](../runtime/SPEC.md) | `edd-runtime`; shared `edd-pg-session`, `edd-http` | Composition, configuration, migrations and deployment; generic session checks and bounded HTTP serving mechanics |

Journal transport envelope types must remain independent of game domain types so the collector does not require domain-parser updates.

A component is a logical owner, not necessarily a single crate. Do not create a generic `db` crate that owns all business queries: SQL stays with its owning component. Runtime may share connection setup without acquiring domain policy. A single ordered migration directory records owner names; logical ownership does not require a database per component.

The five extracted shared crates preserve those owners. Prepared-source format
and inspection are SQL-free; registration remains in ingestion and independent
catalog privacy/identity/tier checks remain in catalog. Commander state has no
SQL or filesystem authority; the archive crate accepts generic readers without
choosing files, locks or publication order. Session helpers do not set role
policy, timeouts or advisory locks. HTTP serving shares connection/header and
shutdown mechanics while each application retains authentication, body policy
and work permits. See the [crate boundary map](../../docs/CRATE-BOUNDARIES.md).

## Dependency rules

The approved retained-galaxy extension is described in
[galaxy state ownership](../../docs/GALAXY-STATE-PLAN.md). `edd-galaxy` owns a
permanent public projection in the same PostgreSQL database, independent of
regional-cache eviction. `edd-galaxy-sync` owns EDDN capture and artifact
acquisition; queries do not invoke upstream sources. This is an additional public
read model and does not change the existing regional catalog's coverage claims.

`edd-domain` has no infrastructure dependencies. Sources and journal parsing depend on domain types, not SQL. Catalog and commander own independent repositories. Search consumes read ports from both. Cache consumes public coverage, coarse geographic interest and demand; ingestion consumes cache plans and source streams, then calls catalog mutation ports. MCP consumes search and a narrow demand client. Binaries compose these modules.

No source adapter writes SQL. No MCP handler imports provider parsers or holds importer credentials. No collector connects to PostgreSQL. No query waits for a source scan. No cache policy reads raw private journal payloads. Public data remains usable with the collector offline.

## Process and communication boundaries

```mermaid
flowchart LR
  P[Public sources] --> I[edd-importer]
  I --> C[(Public catalog)]
  W[edd-collector on Windows] -->|HTTPS opaque journal lines| A[edd-ingest-api]
  A --> V[(Private commander state)]
  A --> G[(Coarse cache interest)]
  K[edd-cache-controller] -->|admitted jobs| J[(Durable import queue)]
  G --> K
  J --> I
  M[edd-mcp-server] -->|read-only| C
  M -->|authorized private reads| V
  M -->|authenticated internal demand request| K
  K -->|owned eviction operations| C
```

All database boxes may be schemas in one PostgreSQL instance. Demand communication uses a private authenticated HTTP endpoint on the cache controller. It is not an Internet-facing catalog mutation API. No broker is required initially. SQL-backed jobs and a transactional commander-interest update avoid reliance on transient notifications.

## Cross-component invariants

1. Permanent system identity and narrow coordinates survive detail eviction. Coordinates can be corrected by validated observations; permanent does not mean immutable.
2. Missing detail, stale detail, explicit absence, and evicted detail remain distinguishable. Completeness always names a source, tier, scope, and snapshot.
3. Ordinary upstream gzip is sequential. A job can be queued while waiting for source, but cannot be leased without accessible bytes or a scheduled scan.
4. Journal acknowledgments follow durable acceptance. Duplicate delivery never applies an inventory delta twice.
5. Authenticated principal selects private commander scope. Client arguments never select another commander.
6. Reads never rewrite observation timestamps. Search demand is an explicit bounded side effect, observable separately from catalog mutation.
7. Private journal observations never become public catalog facts through an incidental join, importer, or cache operation.

## Delivery sequence

User-directed prototype order supersedes the original catalog-first milestone order:

1. Define the shared [journal transport](../journal-transport/SPEC.md), then implement collector and ingestion server with separate agents against that contract.
2. Integrate raw journal upload, retained replay, authoritative position and inventory on synthetic fixtures; run the laptop server and Windows collector across LAN to establish the real commander position.
3. Using that confirmed position, implement public dump reading and select a 150 ly sample. Prove bounded parsing/extraction before full-dataset work or committing to a compressed storage layout.
4. Build catalog migrations, indexed sample search and accurate coverage; evaluate geographic compression against indexed gzip using measurements.
5. Add cache policy, bounded background hydration and authenticated MCP, then expand capacity only as justified.

The initial regional extractor streams local JSON/gzip sources into normalized JSONL with partial-coverage manifests; it does not yet build the public database.

The first journal prototype uses a durable private filesystem store; it does not implement the public PostgreSQL catalog. Raw journals must remain replayable, so future private database projections can rebuild without collector re-upload. Prototype gaps and platform validation are reported explicitly.

Performance goals inherited from v0.3 are proposals, not measurements: warm regional material search p95 under 1 second, commander context under 200 ms, ordinary tool deadline 10 seconds, connected journal delivery within 5 seconds. Measure representative data before claiming them.

## Decisions still requiring refinement

- Exact memory cap within Eddington’s 8–16 GB allowance and measured operational headroom. Extra preparation/raw-source disk is available as needed; estimate requirements and check free space before acquisition.
- Pin behavior, protection/falloff beyond the agreed 150 ly hydration sphere, maximum automatic hydration cost, and initial refresh cadence.
- Freshness thresholds for labeling the last confirmed location; staleness does not prevent using it.
- Authentication for the chosen MCP client, collector enrollment and credential rotation.
- Provider/field merge precedence, coordinate correction conflicts, supported game editions.
- Efficient raw-journal storage representation and replay generation management; all available history is backfilled and imported raw data has no expiry initially.

These are open decisions, not permission gates for drafting or for the already agreed architecture. Component specs identify provisional rules where implementation depends on an answer.

## Further user-raised discussions

Private [exploration opportunities and alerts](../exploration/SPEC.md) use existing journal events without changing the collector. The user subsequently selected a separate Mac client on a private [event hub](../events/SPEC.md), including ordinary event confirmations. Speech is client-owned and opt-in. Neither this feed nor the sample query authorizes outside messaging or public promotion of private scans.
