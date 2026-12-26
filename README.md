# Eddington

For agent work, start with [AGENTS.md](AGENTS.md) and the
[context guide](docs/AGENT-CONTEXT.md). The [dataset inventory](docs/DATASETS.md)
and [data-model map](docs/DATA-MODEL.md) distinguish collected artifacts from
loaded data.

Eddington is a Rust project for querying Elite Dangerous galaxy
data alongside a commander's current location and material inventory through
Model Context Protocol (MCP) tools and SQL. The prototype also captures and
serves private journal context.

The project is named after Arthur Eddington, who studied how stars move
through the Milky Way. Edwin is the Eddington MCP assistant.

## Upgrading from Edda

Rebuild and reinstall the binaries and the Windows collector. Register the
MCP server as `edwin`. Rename `edda.toml` to `eddington.toml` and change
application tables from `edda-*` to `edd-*`. Move `.edda/` to `.eddington/`
when ready. Until then the old names work with warnings. Nothing moves
automatically. For environment settings, `EDDINGTON_*` wins over `EDD_*`,
then deprecated `EDDA_*`, then file settings. Existing PostgreSQL database,
schema and login names stay unchanged. No migration is required. The journal event name, saved browser keys, backup
formats, restore markers and generation identifiers retain their original
spellings so subscriptions and persisted data survive upgrades.

## One CLI

Install the pinned tools with `mise install`, then install the dashboard
dependencies once with `(cd apps/edd-ui && bun install --frozen-lockfile)`.
The default build embeds the React dashboard. Installed binaries need no Bun.

Every build of `eddington` embeds its full Git commit. Use `eddington --version`
to identify the base commit, including on a collector-only installation.
Local edits can still differ from that commit. Checkouts read Git HEAD and
`git archive HEAD` fills in `SOURCE-REVISION.txt`. For other source exports,
set `EDDINGTON_GIT_SHA` to the full 40-digit commit SHA or write it to
`SOURCE-REVISION.txt` at the workspace root. Missing, invalid or conflicting
revisions stop the build.

```sh
cargo run -- --version
cargo run -- --help
cargo run -- ingest-api --help
cargo run -- ui --help
cargo run -- galaxy --help
```

Run a component directly with its existing flags. For example, use
`eddington galaxy --root PATH worker` for the projection worker. See the
[dashboard build and flags](docs/UI-CLI.md), [named roles](docs/NAMED-ROLES.md),
[peer searches](docs/PEER-SEARCH.md), [shared configuration](docs/LOCAL-LAUNCH.md)
and [collector-only package](docs/WINDOWS-COLLECTOR-BUILD.md).

## What it will do

- Import known systems, bodies, and material composition from Spansh and EDSM.
- Track a commander's confirmed location and inventory through a Windows journal
  collector.
- Find nearby landable worlds containing requested materials.
- Report sources, observation age, and catalog coverage with results.

The first use case is finding nearby Grade 4 raw-material candidate bodies,
including Polonium, relative to the commander's current system.

## Architecture

- **Rust workspace:** shared domain types, source adapters, journal parsing,
  storage, search, and MCP tools.
- **PostgreSQL:** permanent system identities and coordinates, with a 3-D spatial
  index for proximity searches. Body and material details will be hydrated
  and retained according to geographic interest, freshness, and storage budgets.
- **Windows collector:** reads game journals and forwards unchanged journal JSON lines over
  authenticated HTTPS.
- **Separate binaries:** importer, cache controller, ingestion API, and MCP server
  can share a host. MCP catalog queries use read-only SQL; searches can request
  bounded background hydration through an internal cache-controller API.
- **Authoritative server state:** the Windows collector forwards journal lines;
  the ingestion API parses, normalizes, and reduces them into private commander state and inventory.

The initial deployment serves one configured commander. Public galaxy data and
private commander state remain separate.

## Data boundaries

Eddington covers publicly reported systems and observations. Missing or evicted data
does not mean a body or feature does not exist. Planetary material percentages
and biological signals do not establish a confirmed farming site.

Private journal observations remain separate from the public catalog. Stations,
markets, Powerplay, and farming-site evidence/confirmation are deferred from the
initial component contracts.

Eddington does not automate flight or provide jump-route planning.

## Status

[Construction-depot queries](docs/CONSTRUCTION-QUERIES.md) expose indexed latest,
historical and as-of requirements through HTTP, the Rust CLI and MCP.

The collector also supports [private game companion snapshots and local TOML
configuration](docs/COMPANION-FILES.md), with per-crate examples and Gaspra setup.

The [31 October local acceptance checkpoint](docs/OPERATIONS-CHECKPOINT.md)
records a verified 33,369-record real journal replay, current verification lanes,
Windows source/build preparation and remaining deployment prerequisites. The
[journal event table](docs/JOURNAL-EVENT-SUPPORT.md) says which event kinds are
modeled, kept raw or still unsupported, and which parser version recognizes each;
parsers 3 and 4 support explicit [SQL upgrades](docs/COMMANDER-PARSER-UPGRADE.md).
A [read-only inventory audit](docs/JOURNAL-INVENTORY-AUDIT.md) compares calculated
counts with later snapshots; the copied history has nine category discrepancies
across five session starts, so event recognition and count agreement remain
separate measures.

The first journal prototype is implemented: a thin collector, a shared wire
contract, and a server with durable raw storage, replay, confirmed position and
material inventory. See the [LAN setup and verification guide](docs/JOURNAL-PROTOTYPE.md).

Start with the [architectural boundary specification](specs/architecture/SPEC.md)
and [component spec index](specs/README.md). A [bounded regional extractor](docs/REGIONAL-EXTRACTOR.md) also reads local
Spansh/EDSM samples into coverage-aware system/body/material observations.
A [PostgreSQL sample loader and typed material query](docs/CATALOG-SAMPLE.md)
are proven in the local `edda-dev` database. Bounded prepared-source jobs,
[cache admission and protection](docs/CACHE-CONTROLLER.md), restricted cache
and importer roles, closed leased merge ports and process recovery have isolated
tests. [Resource admission](docs/RESOURCE-ADMISSION.md) gates new work and source
acquisition using explicit measured budgets. The bounded [BroadScan path](docs/BROAD-SCAN.md)
streams permanent system identity separately from admitted detail and durable
progress. [Opt-in reservation renewal](docs/ACQUISITION-RENEWAL.md) preserves a
fixed overall deadline; hours-long stress and full resource acceptance remain
open. No live controller or eviction
policy is enabled. The [acceptance matrix](docs/CORE-ACCEPTANCE.md) records the
remaining contracts and evidence.

Shared [crate boundaries](docs/CRATE-BOUNDARIES.md) now isolate PostgreSQL session
guards, prepared-source format, commander state, journal archive format and
bounded HTTP serving. Components retain their SQL and authorization policy.

[Offline backup/restore](docs/BACKUP-RESTORE.md) and
[collector rejection recovery](docs/COLLECTOR-RECOVERY.md) now have isolated
process proofs. New immutable publication uses atomic no-replace operations on
macOS/Linux; Windows crash/durability acceptance remains separate.
The [optional commander SQL API](docs/COMMANDER-CHECKPOINTS.md) adds bounded
private metadata, durable receipt recovery, scoped asynchronous reads and
inactive replay generations behind explicit setup. Raw content remains
filesystem-authoritative. [Quarantined backup recovery](docs/BACKUP-COMMANDER-RECOVERY.md)
and physical authority rebind have isolated proofs; default API authority stays
unchanged. [SQL login enrollment](docs/COMMANDER-ENROLLMENT.md) is a separate
explicit Rust operator action. An isolated
[combined workload](docs/COMBINED-WORKLOAD.md) measures concurrent journal,
query and import progress without claiming galaxy-scale capacity.
The [local MCP bridge](docs/MCP-BRIDGE.md) serves commander/body context,
[filtered nearby-material search and cursor pages](docs/MATERIAL-QUERY.md)
through a [restricted public reader](docs/READER-SCOPE.md), with optional independently authenticated
background-demand receipts. Optional [MCP HTTP](docs/MCP-HTTP.md) adds a bounded,
authenticated loopback backend for a trusted TLS proxy; stdio remains the default.
The original [v0.3 technical specification](elite-dangerous-mcp-technical-spec.md)
is preserved as historical design input; the new spec tree supersedes conflicting
initial scope and boundary decisions.

The Windows collector has delivered live journals to the laptop server. The
extractor has been checked against small real public samples using a saved
commander reference; complete 150 ly geographic coverage is not established.
Geographic compressed-block storage remains a proposal to validate with samples.
Rust operator preparation has also loaded 45 public bodies from HIP 76875;
surrounding regional coverage is still incomplete.

The embedded [operations dashboard](docs/EVENT-DASHBOARD.md) provides searchable
parsed journal details, optional EDDN observations, database storage monitoring
and bounded maintenance at `/dashboard`, with optional trusted-device access.

The private [event hub and separate Mac client](docs/EVENT-CLIENT.md) provide
terminal or spoken confirmations for scans, bounties, landing and other selected
events. [Biology/DSS suggestions](docs/EXPLORATION-ALERTS.md) are a separate rule,
using the same journal stream while keeping private scans out of the public catalog.

[Event delivery](docs/EVENT-DELIVERY.md) pushes live game events to a chat
through a [private tunnel](docs/PRIVATE-MCP-TUNNEL.md) that also carries every MCP
tool. It keeps the user's current objective and requested notes across event runs. Ongoing monitoring has no
event-count cutoff. Automatic spoken reactions have not worked in the voice trials.
