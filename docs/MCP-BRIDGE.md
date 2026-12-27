# Local Eddington MCP bridge

`eddington mcp` defaults to a local **stdio** MCP adapter to the existing authenticated Eddington HTTP API. A compatible local MCP host starts this executable and communicates through stdin/stdout. This default opens no listening port or host configuration. The separately enabled [authenticated HTTP backend](MCP-HTTP.md) binds only to loopback for an explicitly configured client and trusted TLS proxy; existing launch defaults do not enable it.

The bridge uses the [official Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk), pinned to [`rmcp` 3.7.0](https://docs.rs/rmcp/3.7.0/rmcp/) with server, schema/macros and stdio transport support. The dependency version was verified against primary SDK documentation on 25 October 2026. The proof exercises the legacy initialize lifecycle with protocol `2025-11-25`; the SDK performs version negotiation.

For remote access to the same tools, see [private access through a tunnel](PRIVATE-MCP-TUNNEL.md). To push
journal events to a chat, see [event delivery](EVENT-DELIVERY.md).

## Configure a local stdio client

This example uses Claude Desktop on macOS. It assumes the Eddington API is already
running at `http://127.0.0.1:8733` and its private-reader token file is available
at `.eddington/reader.token` under the checkout root. Build the executable once from
the repository root:

```sh
cargo build --locked --target-dir target -p eddington
```

In `~/Library/Application Support/Claude/claude_desktop_config.json`, add the
configuration below. If the file already has an `mcpServers` object, merge the
`edwin` entry into it. Replace every `/absolute/path/to/eddington` with the absolute
path to the checkout root.

```json
{
	"mcpServers": {
		"edwin": {
			"command": "/absolute/path/to/eddington/target/debug/eddington",
			"args": [
				"--workspace", "/absolute/path/to/eddington",
				"mcp", "--", "--no-config"
			]
		}
	}
}
```

The client launches the built executable directly from any working directory,
without a shell or Cargo at launch. The launcher runs the bridge from
`--workspace`, where the default reader token path resolves. `--no-config`
skips automatic TOML loading so local settings cannot switch this entry to
HTTP transport. Stdout carries only MCP JSON-RPC, and diagnostics go to stderr.
Client registration and credential provisioning are operator steps. See
[launcher defaults and environment overrides](LOCAL-LAUNCH.md).

Fully quit and reopen Claude Desktop, then ask it to call Eddington's
`get_commander_context` with `{}`. Expect a commander context result with
synchronization state. Location can be unknown. If the bridge fails to start,
check `~/Library/Logs/Claude/mcp-server-edwin.log` for stderr diagnostics.
See the [Claude Desktop setup reference](https://py.sdk.modelcontextprotocol.io/get-started/real-host/#claude-desktop).

For development, `cargo run --quiet -- --workspace . mcp` builds and runs the same launcher. It takes settings from the shared connection profile, environment and local app configuration; `--no-config` skips automatic file selection (see [local launch](LOCAL-LAUNCH.md)). Its development fallbacks are the loopback API at `http://127.0.0.1:8733`, private-reader token file `.eddington/reader.token`, and an HTTP opt-in for that default server. It does not create a credential, start/restart the ingestion server or play audio. Its stdout is MCP JSON-RPC, so a terminal invocation waits for an MCP client rather than displaying a dashboard. Compiler errors and diagnostics use stderr. See [local launch](LOCAL-LAUNCH.md) for explicit workspace paths and literal argument forwarding.

HTTPS is required unless HTTP is explicitly enabled for the trusted development LAN. HTTP does not encrypt the bearer token or private commander data. URLs cannot contain embedded credentials, query strings or fragments. Tokens are read from a bounded local file, never passed inline or printed. Redirects are disabled.

The ingestion server's `--reader-token-file` authorizes only private reads and
event subscriptions. Its collector `--token-file` authorizes raw transport POST
only; its optional interest bearer authorizes minimum interest only. These files
must be distinct at new startup. MCP receives the reader credential, never a
collector write credential. The demand bearer is also separate from the MCP
reader bearer. See [credential audiences](JOURNAL-PROTOTYPE.md#credential-audiences).
Existing running processes are not changed by the new launch defaults. An
explicit file override can target a deliberately retained legacy server, but
new default startup refuses shared collector/reader credentials.

## Advertised tools

Every tool that reads private data also takes an optional `commander`, and its result
names the commander ([several commanders](COMMANDERS.md)).

| Tool | Inputs | Behavior |
|---|---|---|
| `list_commanders` | none | The commanders' IDs and names, whether each can be read, and which one a call without `commander` is about |
| `get_construction_depot` | site selector, optional view/commodity/as-of/history filters | Indexed private depot requirements and original evidence; no raw-file scan ([query guide](CONSTRUCTION-QUERIES.md)) |
| `suggest_construction_haul` | `cargo_capacity`, optional `market_id` or `station_name`, optional `max_market_age_seconds`; opt-in `public_supply` with optional `radius_ly`, `min_pad` and `max_arrival_ls` | One pickup suggestion based on a private depot report and captured market evidence, and with `public_supply` also public market reports near the depot. Returns per-line bounds, excluded markets and, in public mode, each candidate's source and each requirement's supply status ([haul guide](CONSTRUCTION-QUERIES.md#suggest-a-construction-haul), [public supply](CONSTRUCTION-QUERIES.md#public-supply-near-the-depot)) |
| `get_unsold_data` | Optional `view`, `offset`, `limit` (1–50, default 20, at most 10 for `sales`), paired RFC 3339 game times `earnings_from` (inclusive) and `earnings_to` (exclusive) | Private exploration and exobiology holdings, estimates, past sales and data lost at deaths. A window of at least one second adds reported credits per hour over the whole interval, independent of paging ([rules](UNSOLD-DATA.md)) |
| `get_owned_ships` | Optional `view`, `ship_id` (modules view only), `offset`, `limit` (1–50, default 20) | Private list of owned ships with their places and loadout figures, the modules of one ship, stored modules, and former ships ([rules](OWNED-SHIPS.md)) |
| `get_missions` | Optional `view`, `offset`, `limit` (1–50, default 20) | Private list of open missions with what each needs, its expiry and reward, or of recently ended ones with their outcome ([rules](MISSIONS.md)) |
| `get_vouchers` | Optional `view`, `offset`, `limit` (1–50, default 20) | Private bounty vouchers and combat bonds that are not redeemed, with the credits owed by each faction, or what deaths took off that list and whether the loss is certain ([rules](VOUCHERS.md)) |
| `get_crime_debts` | Optional `view`, `offset`, `limit` (1–50, default 20) | Private fines and bounties that the commander owes to each faction and power, or the crimes behind them, and whether the record is clean or only without a known debt ([rules](CRIME-DEBTS.md)) |
| `get_trades` | Optional `view`, `from`, `to`, `offset`, `limit` (1–50, default 20) | Private market purchases and sales in a time range with the profit that the game states, or the cargo aboard with what it cost, `null` when some came without a price or a purchase may be missing ([rules](TRADES.md)) |
| `get_commander_profile` | none | Private commander name, the credits, loan and game mode at the last game start, and lifetime totals for wealth, exploration, trade, mining, combat, exobiology, smuggling, crime, passengers, rescue, engineering, material trading and time played, with the time of each fact ([rules](COMMANDER-PROFILE.md)) |
| `get_wealth_history` | Optional `offset`, `limit` (1–250, default 100) | Private credits, loan and total wealth at each captured game start, the latest first ([rules](COMMANDER-PROFILE.md#credits-and-wealth-at-each-game-start)) |
| `get_ranks` | none | Private ranks with the progress toward each next rank, and the reputation with each superpower, with the time of each fact ([rules](RANKS.md)) |
| `get_faction_reputation` | Optional `offset`, `limit` (1–100, default 50) | Private reputation with each minor faction as of the last arrival in a system with it, the latest change first ([rules](RANKS.md#minor-factions)) |
| `get_engineers` | none | Private progress with each engineer the game named: the game's word, grade and way to the next grade ([rules](ENGINEERS.md)) |
| `get_community_goals` | none | Private joined community goals by deadline with place, contribution, tier and bonus as of the latest list, and ended goals with the reward paid ([rules](COMMUNITY-GOALS.md)) |
| `get_powerplay` | none | Private Powerplay pledge with power, rank, merits and time pledged, the time of each fact, recent merit gains by time and system, and how stated totals agree with the gains before them ([rules](POWERPLAY.md)) |
| `get_system_survey` | none | Private survey of the current system: body count, stars and planets found by kind of scan, mapped bodies, and whether the survey is complete ([rules](SYSTEM-SURVEY.md)) |
| `get_query_performance` | Optional `hours` (1–336, default 24), `limit` (1–50, default 30), `rule`, `query_id` | Open findings and the costliest SQL statements on the galaxy database. `query_id` returns one statement's full text, estimated plan and findings ([rules](QUERY-PERFORMANCE.md#mcp)) |
| `get_write_timing` | Optional `source_kind` (`eddn` or `import`), `phase` | Latest minute and slowest span of the last 24 hours for each write phase. `phase` adds its trend |
| `get_commander_context` | none | Last confirmed system/address/coordinates, source/receipt ages and synchronization ([read schema 2](PRIVATE-READ-CONTRACTS.md)) |
| `get_material_inventory` | none | Engineering counts, category completeness and separate category source/receipt evidence ([schema 2](INVENTORY-PROVENANCE.md)) |
| `get_body_context` | none | Private approach/arrival/landing or last-scan context, scoped decimal-string body identity, dated signal counts and explicit unknown selection/receipt/public enrichment |
| `find_route_neutron_stars` | Optional `offset`, `limit` (1–8, default 8) | Cataloged neutron stars along the current observed route, with separate public coverage and scoped private scan evidence |
| `get_current_route` | Optional `offset`, `limit` (1–64, default 64) | Current plotted route identity, status and waypoints ([route history](COMPANION-FILES.md#plotted-route-history)) |
| `get_game_file` | `name`, optional `snapshot_id`, `field`, `offset`, `limit` | Latest private game companion file or an immutable market snapshot; bounded array pages and capture/receipt metadata ([capture guide](COMPANION-FILES.md)) |
| `list_market_snapshots` | optional `market_id`, `offset`, `limit` | Retained commodity market observations across stations and times, with immutable snapshot IDs and source timestamps |
| `diff_market_snapshots` | `market_id`, `from` or `to`; optional `commodities`, `min_change`, `include_unchanged`, `offset`, `limit` | Stock, demand and price changes, plus added and removed commodities, between two retained observations of one market; defaults to the latest two ([details](COMPANION-FILES.md)) |
| `get_exploration_opportunities` | none | Up to 100 private biological candidates, evidence timestamps and uncertainty |
| `wait_for_events` | `types`, optional `timeout_seconds` and `max_events` | One bounded, caller-initiated live event wait; compact confirmations only |
| `recent_commander_events` | Optional `after`, `types`, `limit` | Compact confirmations from the recent in-memory event window, with `next_after`, `has_more`, and explicit cursor gaps |
| `nearby_eddn_events` | Optional `scope` (`nearby`/`all`), `radius_ly`, `after` with `source` | Compact public EDDN observations acknowledged by the galaxy worker near the last confirmed position, with source times, distances, a `{after, source}` cursor, gaps and distinct `busy`, `unavailable`, `not_configured` and `position_unknown` states |
| `search_bodies` | `material`, filters, optional `radius_ly`, `limit`, one of `center_ly`/`center_system_address`/`center_system_name`, `request_hydration` | Retained composition candidates, public center resolution, provenance, partial coverage and optional background-demand receipt |
| `get_system` | One of `system_address`, `system_name`, or `provider`/`provider_key`; optional `limit` | Exact public identity resolution, ambiguous alternatives, bounded bodies and source evidence |
| `get_body` | `system_address`, `game_body_id` | Public retained attributes, materials, unknowns or an unavailable identity stub |
| `get_cache_coverage` | `system_address`, optional `limit`, `demand_id` | Retained source/system/tier states and generation; optional authenticated receipt progress, no hydration request |
| `galaxy_systems`, `galaxy_bodies`, `galaxy_stations`, `galaxy_markets`, `galaxy_trades`, `galaxy_hotspots`, `galaxy_materials`, `galaxy_carrier_materials`, `galaxy_changes`, `galaxy_colonies`, `galaxy_opportunities` | Optional `near_system` or `center`, `radius_ly`, `limit` and `filter` | Searches near a point in the typed galaxy tables ([filters](GALAXY-SEARCH.md)) |
| `galaxy_boxel_gaps` | `boxel` or `bounds` (`low_ly`, `high_ly`); optional `size_classes`, `limit`, `continue_at` | Names to try in the game, from gaps in the numbers of boxels ([guide](BOXEL-GAPS.md)) |
| `galaxy_route` | `to_system` and `rules` with `jump_range_ly`; optional `from_system` | A route with few jumps through reported systems ([guide](ROUTES.md)) |
| `galaxy_grand_tour` | `aim`, `minutes` and `rules` with `jump_range_ly`; optional `from_system`, `to_system`, `extra_jumps`, `stops`, `dropped` | A tour for the time that the player has ([guide](GRAND-TOUR.md)) |
| `galaxy_read_systems` | `systems` (names or addresses, up to 100), optional `bodies`, `stations`, `offset`, `limit` | Whole systems, for example the stops of a route, with 40 bodies and stations of each at a time |
| `galaxy_read_station` | `id`, optional `market`, `outfitting` | One station |
| `galaxy_history` | `system` or `station_id`, optional `commodity`, `days` | How population, influence or prices changed |
| `galaxy_terms` | `vocabulary` | The values that a filter knows |

Pure lookups carry read-only hints. `search_bodies` conservatively declares a
side effect: when an operator configures demand admission, it submits bounded
background intent after obtaining the query result. Its SQL remains SELECT-only;
it cannot write commander state or public catalog tables. No query downloads
sources or starts upstream scans. Farming-site search and the best order for several
stops remain unsupported;
companion-file reads expose captured game data. Old confirmed positions keep their original timestamps;
a recent receipt is not a recent in-game observation.

`get_system` accepts exactly one selector. Names are exact case-insensitive
aliases; multiple identities return `ambiguous` with alternatives. Provider keys
are namespaced, for example `{"provider":"edsm","provider_key":"id:214325"}`.
Quarantined provider-only identities report `unresolved`. Public name/coordinate
evidence is separate from private commander observations. `get_body` requires an
explicit system and scoped game body ID; it does not infer navigation selection.
Unknown/evicted composition stays unavailable rather than becoming an empty
known material list. Coverage is capped at 100 source tiers and does not certify
complete geographic or game coverage.

`search_bodies` defaults to a 150 ly exact sphere and 20 results (maximum 100,
radius maximum 1000 ly). Omit all explicit center selectors to read the last
confirmed private API position. Explicit `{ "x": 103.59375, "y": 79, "z": 265.15625 }`
coordinates, a decimal-string `center_system_address` or an exact case-insensitive
`center_system_name` override it and work with the commander server offline.
Only one explicit selector is permitted. Public identities need retained public
coordinates; unknown coordinates never fall back to commander location. Missing confirmed
coordinates fail rather than substituting a planned target. Results describe
composition, not a farming site, yield or jump route.

Ambiguous public names return `center_ambiguous` with up to 20 address/name/position
alternatives and a truncation flag. Missing/unresolved/unlocated identities return
`center_unavailable` with a specific reason. These responses have
`query_executed=false`, `results=null` and hydration reason `center_unresolved`;
neither a material query nor background intent is submitted. Resolved public
metadata stays separate from private source/receipt ages. Resolution and search
are fenced by catalog generation; `center_resolution_stale` asks the caller to
retry when the catalog changes between them.

Composition minimum, landability, temperature and arrival-distance bounds and
generation-fenced cursor continuation are described in
[MATERIAL-QUERY.md](MATERIAL-QUERY.md). Defaults retain the original landable
query behavior. Cursor continuation requires the same normalized query, resolved
center and page size; catalog changes require restarting it.

`get_cache_coverage` can also read your existing search receipt's aggregate
progress through optional `demand_id`. The separate controller credential maps
the principal; other-principal IDs are indistinguishable from missing ones.
Status has a one-second sub-budget, preserves public coverage on failure and
does not admit or renew intent. See [hydration status](HYDRATION-STATUS.md).

Optional `--demand-server URL --demand-token-file PATH` enables post-query intent.
The demand bearer must differ from the private-reader bearer. HTTPS is required;
`--allow-demand-loopback-http` permits explicit local tests only. The controller
maps that credential to principal/commander scope; tool arguments cannot choose
either. `--demand-namespace` is trusted retry-key configuration, not authorization.
The default helper does not enable this optional service.

Search supplies a bounded typed suggestion. Equivalent material case and signed
zero normalize to the same fingerprint; a principal namespace and one-minute
window bound retry keys. The controller independently enforces rate, byte/scope
budgets and coalescing. `request_hydration=false` suppresses submission. Returned
`hydration` receipts distinguish accepted/coalesced, rate/budget rejection and
unavailable service. An accepted receipt is intent, not searched or available
data. The synchronous result and coverage do not change after admission.

The local helper uses `edda-dev` and `edda_material_reader`; override these with
`EDDINGTON_CATALOG_DATABASE` and `EDDINGTON_CATALOG_USER`. A directly launched binary needs
`--catalog-database NAME --catalog-user READER` to enable catalog reads. The
operator configures the reader using `eddington catalog --database edda-dev
configure-reader` as the database owner. MCP rejects owner/admin and catalog-write credentials,
uses two database connections, read-only repeatable-read transactions, a
five-second SQL timeout and a nine-second query deadline. Optional admission has
an additional one-second sub-budget, keeping the complete tool call within ten
seconds. Timeout, authentication failure and controller outage preserve usable
query results; cancellation drops pending work without retrying it.

The isolated Rust protocol proof uses a real restricted reader, independent
HTTP controller credential and restricted cache login:

```sh
cargo test -p edd-mcp-server --test hydration -- --ignored
```

Rust now verifies the actual MCP subprocess, real temporary ingestion API and
catalog CLI against a disposable PostgreSQL catalog with a restricted reader:

```sh
cargo build -p eddington
cargo test -p edd-mcp-server --test commander_catalog -- --ignored
```

It covers confirmed/explicit/missing centers, movement, source/receipt ages,
privacy, bounds, private API/catalog unavailability and reader/owner credentials.
No live journals or edda-dev writes are used. The two coupled Python private/
material proofs are retired; [RUST-VERIFICATION.md](RUST-VERIFICATION.md) records
their assertion mapping and preserved debugging workflow. The broad bridge
protocol proof and explicit live read/wait maintenance command below are also Rust.

Public name/address centers have a focused actual MCP/SQL proof, including
ambiguity, cursor fencing and zero private API/demand calls for unresolved choices:

```sh
cargo test -p edd-mcp-server --test center_selectors -- --ignored
```

The real prepared public-data protocol check is already Rust:

```sh
cargo test -p edd-mcp-server --test catalog_protocol -- --ignored
```

It requires the retained v1 HIP 76875 extract plus the loaded v2 provider-ID
extract at `.eddington/regions/hip76875-identity-single-v2`. It independently reads
the prepared source and compares all four
Polonium candidates to real MCP subprocess output using explicit public
coordinates. It performs only catalog reads and does not need the private API
running. It also calls system/provider, body and coverage tools. The result is
saved in `.eddington/results/material-mcp-hip76875.json`.

`get_body_context` keeps current observed approach/arrival/landing context separate from a historical last scan. Each scan and signal report retains private-journal event kind, sequence and source observation time. Planetary mining, geological and biological counts stay distinct; they do not identify individual surface sites or establish resources/loot. Missing landability/scans/counts remain unknown. The tool reports selected-target support as unavailable rather than inferring selection from approach/scan records, and preserves the server's partial journal/public-catalog coverage status.

Example wait arguments:

```json
{
  "types": ["Scan", "FSSBodySignals", "Touchdown", "Bounty"],
  "timeout_seconds": 10,
  "max_events": 5
}
```

`types` contains 1–16 ASCII alphanumeric/underscore event names of at most 64 bytes. Wait duration is 1–20 seconds, with a default of 10; result count is 1–20, also defaulting to 10. A fresh SSE subscription begins after the server's current sequence watermark. Replayed/older events and repeated IDs within that wait are excluded. Responses distinguish deadline, event limit, disconnection and stream lag. Each wait closes its subscription when complete or cancelled; no background subscriber persists between calls.

`wait_for_events` **does not provide autonomous push into a conversation**. It returns only after an MCP client invokes it. To push events to a chat, use [event delivery](EVENT-DELIVERY.md).

### Recent commander events

`recent_commander_events` reads the reader-only recent-events API without
opening a live subscription. Its window holds at most 256 frames and 1 MiB
of serialized JSON and is lost on ingestion API restart. It is neither a
complete event history nor a replay of the archive. Current commander state
comes from the existing state tools.

Omit `after` to read the newest matching frames in oldest-first order. Pass
`next_after` as `after` to page forward. The tool accepts a decimal string
or an integer cursor. Use decimal strings and lossless parsing of the
returned JSON for sequences above JavaScript's safe integer range. The
default `limit` is 50, with accepted values from 1 to 100. Frames sharing a
sequence stay together. Check `gap` for evictions, oversized events or a
cursor ahead of the current window after restart. The full contract is in
the [ingestion API README](../edd-ingest-api/README.md#recent-commander-events).

The reader-only HTTP endpoint returns full SSE-shaped event frames. The MCP
tool replaces `frames` with the same compact confirmations as
`wait_for_events`, and preserves the API's ring status, cursor and gap metadata.
Events without confirmations can leave a page with fewer rows while
`next_after` still advances. The bridge's 256 KiB result cap can apply when
a single sequence group exceeds the requested page limit.

### Nearby EDDN events

`nearby_eddn_events` reads the reader-authenticated dashboard inspector,
`GET /v1/dashboard/eddn`, described in the
[event dashboard](EVENT-DASHBOARD.md#eddn-inspector). It opens no stream and
changes nothing. Rows are public EDDN observations the galaxy worker has
acknowledged, not database insertions and not the commander's own actions.

`scope` is `nearby` (default) or `all`; `radius_ly` is 1–500 and defaults to
50. Nearby distances are measured from the commander's last confirmed
position, which the result names in `filter`. Without `after`, a local
spool starts at its current acknowledgment and returns no rows, while a
database copy published by a worker on another host returns up to its 128
most recent retained rows. Pass both `next.after` and `next.source` to page
forward: the tool refuses `after` without `source`, because the route
starts a different source afresh instead of applying a foreign cursor. When
that happens the result sets `source_changed` and `gap`. `gap` also reports
a cursor reset and acknowledged records that could not be read, with the
route's reasons. Filtered rows still advance the cursor, so a page can be
empty while `has_more` is true.

Each row keeps the sequence and game identifiers as decimal strings, kind,
the message's own timestamp as `observed_at`, system, station, market and
body identity, distance, position basis and the worker's classification.
`gateway_received_at` is when the EDDN gateway received the message, taken
from the envelope header when it is a valid RFC 3339 time of at most 40
bytes; otherwise it is absent. Public rows have no commander-side receipt
time. The system name comes from `StarSystem`, `SystemName`, `systemName`
or `System`, whichever the schema uses. Message bodies, uploader envelopes, worker
outcome reports and the worker's host and spool path are not returned. Text
fields are cut to 96 serialized bytes and end in `…` when shortened. The
route can return up to 4 MiB for one page, because it carries the message
and envelope; the tool reads up to that and returns a page of at most 128
rows in well under 256 KiB. The route's 128-row page always fits, so the
next rule is a defense against a future route change: if a page exceeds
the row budget, the tool
returns the rows that fit, sets `compacted_page`, and stops `next.after` at
the last returned row so the next call rereads the rest. Skip counts in
`gap` then describe the whole scanned range and can be reported again.

`state` is `available`, `position_unknown` (no confirmed position in nearby
scope), `not_configured` (no spool or worker status, or a pending
migration, with the route's `code`), `busy` (HTTP 429, a full store or
commander read pool, or a full bridge slot; retry later) or `unavailable`
(the inspector, store, commander reader or transport failed or timed out,
or a successful response could not be read). Only known machine codes are
relayed; others become `http_429` or `http_503`. A refused credential, an
invalid request and other HTTP statuses are tool errors, not states.

## Bounds and privacy

The bridge allows two concurrent tool executions, uses eight-second ordinary HTTP deadlines, caps ordinary HTTP JSON bodies and SSE frames at 1 MiB, permits up to 4 MiB for companion-file envelopes before paging and for one EDDN inspector page, caps cumulative event-wait input at 4 MiB, and caps each compact MCP result payload at 256 KiB. Cancellation drops in-flight HTTP/SSE work. Oversized results fail clearly rather than returning falsely complete data.

API outputs are projected to tool-specific fields. Both `wait_for_events` and `recent_commander_events` return IDs, sequence, kind, bounded formatter summaries, and observation/receipt metadata. Chat, friends, and unknown events get kind-level confirmations. Raw journal payloads stay in the reader-scoped API and never enter either tool result. Error response bodies are withheld. Planetary composition, biological candidates and reported footfall remain evidence rather than guaranteed sites, yields or bonuses.

## Synthetic proof

```sh
cargo build -p eddington
cargo test -p edd-mcp-server --test bridge_protocol
```

The Rust proof starts an isolated synthetic HTTP/SSE server and real MCP subprocess. It checks initialization, the full tool inventory and object schemas, current side-effect hints, authenticated calls, exact unsigned identifier and source timestamp preservation, body/inventory/opportunity privacy views, fragmented SSE cutoff/replay/dedup, raw-chat exclusion, bounded timeout/lag and unsupported-tool rejection. Companion-file reads additionally verify market-row pagination, exact unsigned market identifiers, history listing and immutable snapshot selection. Construction queries verify commodity/as-of selectors and original report evidence. It also verifies redirect refusal and HTTP/frame/result size limits. It uses temporary credentials and does not access live journals, restart the development server, change host configuration or play audio. [Rust verification parity](RUST-VERIFICATION.md) maps every retired Python assertion.

An explicit live mode performs the same MCP initialization/tool discovery, reads the running server's confirmed context, then waits at most ten seconds for newly arriving `Disembark`, `Embark`, `Scan`, `FSSBodySignals`, `Docked` or `Touchdown` confirmations:

```sh
cargo run --quiet -p edd-mcp-server --example check_bridge -- \
  --live --reader-token-file .eddington/reader.token \
  --allow-insecure-http --timeout-seconds 5
```

This is an explicit maintenance example, never a test that could run accidentally with `--include-ignored`. Both `--live` and an existing private `--reader-token-file` are required; it defaults to the loopback server, and development HTTP requires the explicit flag. Override `--server` for HTTPS. It injects no events, starts no fixture server, changes no configuration and plays no audio. One bounded JSON report contains current system/processed sequence/source timestamp and at most five compact event summaries, or an empty list with an honest stop reason. Output excludes coordinates, raw payloads and arbitrary error bodies. There is no collector credential fallback, demand submission or persistent subscriber. The maintenance workflow is acceptance-tested against a synthetic server; this verification does not establish live delivery or voice playback.

## Preserved body-context investigation

The current journal transport exposes scans, signals, approach, arrival, landing and departure. These do not establish arbitrary navigation selection. `FSDTarget` identifies a system target; `ShipTargeted` is ship targeting. The inspected live archive had no generic body-selection event and no `Status` records.

The private body dossier combines `(SystemAddress, BodyID)`-scoped journal scans and signal counts, naming its evidence basis such as `scanned`, `approach`, `arrived` or `landed`. Planetary mining, geological and biological counts remain distinct, and private evidence does not enter the public catalog automatically. Public cached enrichment is optional and source-labeled; the current frozen public sample does not cover the inspected HIP 76875 body context.

True current navigation selection may require a separately versioned opaque companion-snapshot transport for [`Status.json` and its `Destination {System, Body, Name}`](https://doc.elitedangereuse.fr/Status%20File/). This file is replaced periodically rather than appended to a journal. The collector currently does not forward it. A future implementation must validate actual destination/ring identity semantics and keep selection separate from confirmed location; this bridge does not add collector support or advertise selected-body tools.

## Neutron stars on the imported route

`find_route_neutron_stars` reads the current observed plotted route and uses its
in-file `timestamp` as route evidence. At most eight waypoints are returned in
file order. Use `page.next_offset` for the next page and compare
`route.snapshot_sha256` across calls to detect a changed route. The catalog
lookup covers at most eight distinct addresses in one read-only snapshot. It
examines up to 100 retained body entries plus one lookahead per system and returns
up to eight candidates per system. Each limit has a truncation flag.

Public catalog candidates have the exact `sub_type` value `Neutron Star`,
which both source adapters preserve as supplied. [Spansh schema](https://raw.githubusercontent.com/spansh/elite_dangerous_schemas/main/model.openapi.json) · [EDSM body classifications](https://www.edsm.net/en/faq/bodies)

The route's `StarClass` is separate evidence and carries no body ID.
`public_coverage` is `none` when there is no catalog entry or catalog read,
`partial` when details are incomplete or a result bound is reached, and
`retained_details` when the retained tier meets its field requirements and
the listing is untruncated. `known_neutron_stars` is null for `none` coverage. An empty
candidate list means the query found no matches in retained data and never
establishes absence in the game.

The bridge requests up to 64 exact system/body pairs from the private journal
index. If that read is unavailable, candidates keep `scan_status: "unknown"`
and `journal_coverage` is null. An unavailable read has a safe reason in
`catalog_unavailable_reason` or `journal_unavailable_reason`. An available journal read
includes processed-prefix coverage and the index bounds. Addresses and body
IDs are decimal strings.
See the [private reader contract](COMPANION-FILES.md#route-scan-evidence).

## Answer a player's question

The assistant that uses the bridge interprets the question. No tool takes a
sentence, and the server has no language model. The assistant chooses a typed
`galaxy_*` search, fills in its arguments and words the answer. The dashboard's
[Search page](../apps/edd-ui/README.md#search) offers the same searches as forms and
doesn't need the bridge.

1. **Choose the tool and the values.** Commodities to buy or sell are in
   `galaxy_markets`, services, modules and ships in `galaxy_stations`, and stars,
   planets and moons in `galaxy_bodies`. The [other searches](GALAXY-SEARCH.md) have a
   tool each, and `galaxy_route` plots a route once the player has given a jump range.
   `galaxy_terms` lists the values of a vocabulary, for example `station_service` for "repair" or `body_class` for "water worlds".

2. **Ask if the question is open.** "Where can I get platinum?" can mean to buy it
   (`galaxy_markets`) or to mine it (`galaxy_hotspots`). Without a start the API uses
   the last confirmed location of the commander that the caller may read. If it has
   none, the call fails with `center_unavailable`. Ask for a system then, and don't put
   in Sol, a plotted destination or another commander. `commander_required` means to
   ask which commander.

3. **Name what can't be searched.** No filter knows whether a landing pad is free
   right now. Say so, and offer the search without that condition. An unknown argument
   is refused, and so is a value that doesn't exist.

4. **Say what you assumed:** the start, radius and order, and that carriers are left
   out unless `include_carriers` is set.

5. **Change one thing at a time.** Send a follow-up with all other arguments as they
   were.

6. **Let the player choose a costlier search.** A wider price or value search can
   take longer because it must account for a larger area. A rare filter can also
   make a nearest search look farther for enough matches. Ask before broadening
   the search unless the player already requested it. Raising `limit` won't
   resolve a timeout.

The examples below are from a made-up galaxy. Each has the arguments of `tools/call` and
a possible reply.

### Sell a commodity

`side` is what the player does. It is `buy` if left out, so a sale needs `sell`. The
rows are then stations that want the commodity, with the highest `sell_price` in
credits for a ton first and a `demand` of at least 1 t.

**Where can I sell platinum?**

```json
{
	"name": "galaxy_markets",
	"arguments": {
		"radius_ly": 50,
		"limit": 5,
		"filter": {"commodity": "platinum", "side": "sell", "order": "price"}
	}
}
```

The API has no confirmed location, so the call fails with `center_unavailable`:

> Eddington has no confirmed location for you. Which system should I start from? I
> would look within 50 ly for the best price and leave out fleet carriers.

**From Sol.**

```json
{
	"name": "galaxy_markets",
	"arguments": {
		"near_system": "Sol",
		"radius_ly": 50,
		"limit": 5,
		"filter": {"commodity": "platinum", "side": "sell", "order": "price"}
	}
}
```

> Within 50 ly of Sol, Example Outpost in Example Beta pays most: 61,500 credits for a
> ton. It is 25 ly away and wanted 120 t on 2026-12-01. Example Port in Example Alpha
> pays 48,000. It is 13 ly away and wanted 900 t on 2026-12-20. Prices and demand can
> have changed since. I left out fleet carriers.

The follow-up changes only `radius_ly`. The commodity, side, order and start stay:

**Only within 20 ly, please.**

```json
{
	"name": "galaxy_markets",
	"arguments": {
		"near_system": "Sol",
		"radius_ly": 20,
		"limit": 5,
		"filter": {"commodity": "platinum", "side": "sell", "order": "price"}
	}
}
```

> That leaves Example Port in Example Alpha, 13 ly from Sol. It paid 48,000 credits
> for a ton and wanted 900 t on 2026-12-20.

### Find a service

`galaxy_stations` answers with the nearest first. `docked_at` says when the services
were reported, `distance_ly` is in light-years from the start, and `arrival_ls` in
light-seconds from the arrival star.

**What is the nearest repair station within 30 ly of Sol?**

```json
{
	"name": "galaxy_stations",
	"arguments": {
		"near_system": "Sol",
		"radius_ly": 30,
		"limit": 3,
		"filter": {"services": ["repair"]}
	}
}
```

> Example Port in Example Alpha, 13 ly from Sol and 250 ls from the arrival star. It
> offered repair when its services were last reported, on 2026-12-20. I left out fleet
> carriers.

**Is there one within 5 ly?**

```json
{
	"name": "galaxy_stations",
	"arguments": {
		"near_system": "Sol",
		"radius_ly": 5,
		"limit": 3,
		"filter": {"services": ["repair"]}
	}
}
```

`rows` is empty and `search_complete` is true:

> No station with repair has been reported within 5 ly of Sol. The search covered the
> whole 5 ly, but the reports do not have every station.

### Rank bodies

With `order` set to `value` the highest `value_cr` comes first, wherever it is
within the radius. It is an [estimate](GALAXY-SEARCH.md) for scanning and mapping a
body that others have already discovered and mapped. The question names no start, so
the call leaves it out, and `center_context` in the answer says which location was
used and when it was observed.

**What are the highest value water worlds within 500 ly?**

```json
{
	"name": "galaxy_bodies",
	"arguments": {
		"radius_ly": 500,
		"limit": 3,
		"filter": {"classes": ["water_world"], "order": "value"}
	}
}
```

> I started from your last confirmed location, Sol, as of 2026-12-20. The most
> valuable is Example Epsilon 3, 300 ly away: about 1,229,057 credits for scanning and
> mapping it if others have already done both. Next is Example Delta 3 for about
> 439,920 credits, only 60 ly away. Both were last scanned on 2026-12-20.

### Tell an incomplete answer from an empty one

| Result | Meaning |
| --- | --- |
| `search_complete` true, with rows | These are all matches or the best `limit` of them |
| `search_complete` true, no rows | Nothing matching was reported within the radius. That is not proof that there is nothing |
| `search_complete` false, with rows | These cover only `searched_radius_ly`. A better one can be farther out |
| `search_complete` false, no rows | Nothing within `searched_radius_ly`. The rest is unknown |
| Error `galaxy_query_timeout` | No answer. Offer a smaller radius |
| Error `galaxy_query_busy` | No answer. Try again shortly |

Give both the requested and covered radii for partial answers. If the covered
radius is zero or missing, say that the search established no coverage.

A complete search for the nearest can end when it has `limit` rows, so its
`searched_radius_ly` can be less than the radius. If there are `limit` rows, there
can be more matches.

**Now try 2,000 ly.**

```json
{
	"name": "galaxy_bodies",
	"arguments": {
		"radius_ly": 2000,
		"limit": 3,
		"filter": {"classes": ["water_world"], "order": "value"}
	}
}
```

`search_complete` is false, and `searched_radius_ly` is 640:

> The search ran out of time after 640 ly, so this is not the answer for 2,000 ly. The
> most valuable within 640 ly is still Example Epsilon 3, 300 ly away, for about
> 1,229,057 credits, last scanned on 2026-12-20. There may be better ones farther out.

**Is there an ammonia world within 1,000 ly of Sol?**

```json
{
	"name": "galaxy_bodies",
	"arguments": {
		"near_system": "Sol",
		"radius_ly": 1000,
		"limit": 1,
		"filter": {"classes": ["ammonia_world"]}
	}
}
```

`search_complete` is false, `searched_radius_ly` is 310 and there are no rows:

> I don't know yet. The search ran out of time after 310 ly and found none that near.
> The rest of the 1,000 ly is unknown. I can search around another start if you name
> one.

**Where is the nearest Anaconda for sale within 500 ly of Sol?**

```json
{
	"name": "galaxy_stations",
	"arguments": {
		"near_system": "Sol",
		"radius_ly": 500,
		"limit": 1,
		"filter": {"ships": ["anaconda"]}
	}
}
```

The call fails with `galaxy_query_timeout`:

> The search timed out without an answer, so I can't say whether there is one. Shall I
> try again within 100 ly?

Give the time of the facts with them: `market_at` for prices and demand, `docked_at`
for services, `modules_at` and `ships_at` for what a station sells, and `scanned_at`
for a body. A value of null was never reported.

### Check the examples

The calls, responses and replies are in
[`question-examples.json`](../edd-mcp-server/tests/fixtures/question-examples.json).
The first command checks them against the registered tools with a synthetic API, and
that this page has the same. The second one asks the real API and searches in a
disposable PostgreSQL database. Neither needs a language model.

```sh
cargo build -p eddington
cargo test -p edd-mcp-server --test question_examples
cargo test -p edd-mcp-server --test question_search -- --ignored
```

## Buying and selling

`galaxy_markets` finds where to buy or sell a commodity, and `galaxy_stations`
finds stations by services, modules and ships. Both go through the authenticated
HTTP bridge to `/v1/galaxy/search/…`, so they need no catalog database. Markets
are ordered by price and leave out carriers unless the request says otherwise:

```json
{"near_system": "Sol", "radius_ly": 100,
	"filter": {"commodity": "steel", "min_quantity": 500, "order": "distance",
		"station": {"include_carriers": true, "min_pad": "large"}}}
```

They search market commodities and never ask an upstream provider. Private market
snapshots are a separate tool, `list_market_snapshots`. See the
[filters and answers](GALAXY-SEARCH.md).
