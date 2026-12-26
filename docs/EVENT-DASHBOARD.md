# Live event dashboard

The ingestion API embeds an operations dashboard at `/dashboard` (also
`/dashboard/`). There is no Node runtime, frontend build, separate web server,
database migration, hosted service, or browser dependency to install.

## Activation

Build with `cargo build -p eddington`. The operator must
restart the existing API with the new executable, preserving its configuration,
archive, credentials and SQL authority. Implementation and tests do not restart
or launch the live service.

Open `/dashboard` on the API's existing origin, for example
`http://127.0.0.1:8733/dashboard` for a loopback development service.

### Install Eddington Observatory on the Mac

- **Safari (macOS Sonoma 14 or later)** — open the dashboard and choose
  **File → Add to Dock**, then click **Add**. [Safari web app instructions](https://support.apple.com/en-us/104996)
- **Chrome** — open the dashboard and click the install icon in the address bar,
  or choose **⋮ → Cast, save, and share → Install page as app**.
  [Chrome web app instructions](https://support.google.com/chrome/answer/9658361?hl=en)

Both `http://127.0.0.1` and `http://localhost` are secure contexts for the
dashboard on the Mac running the API. Installation and offline support from
other devices require a browser-trusted HTTPS address configured through
[the API's direct TLS setup](DIRECT-TLS.md).

Open the dashboard while the API is reachable so the browser can cache the
static app shell. The service worker prefers the network and can reopen the
HTML, scripts, stylesheet, manifest, and icons from that cache when offline.
Session configuration, API responses, and events stay out of the shell cache.
When the API cannot be reached, the app shows “API unreachable — showing cached
app shell; live data unavailable.” The notice clears when the API responds
successfully. Reopening the app uses the existing trusted-device or
remembered-token connection flow.

The icon's source is `edd-ingest-api/src/dashboard/icons/icon.svg`. Regenerate
the committed PNGs from the repository root with `rsvg-convert` (2.63.4 used):

```sh
icons=edd-ingest-api/src/dashboard/icons
for size in 180 192 512; do
	rsvg-convert --width "$size" --height "$size" \
		--output "$icons/icon-$size.png" "$icons/icon.svg"
done
```

When adding shell resources, update `SHELL_PATHS` and the cache version in
`edd-ingest-api/src/dashboard/sw.js`.

### Trusted-device access

For this private local deployment, configure:

```toml
dashboard_trusted_devices = true
dashboard_database = "edda-dev"
dashboard_maintenance_user = "your_existing_postgres_operator"
```

Trusted mode connects the dashboard automatically with no token entry. Devices
able to reach its dashboard endpoints are trusted to inspect events and invoke
configured maintenance. Cross-origin browser requests are rejected; this is a
local-network convenience mode, not a publishing/authentication design.

Trust applies only to `/v1/dashboard/*`. The regular collector, commander,
interest, galaxy and `/v1/inspector/eddn` endpoints retain their audience checks.
The server uses a private per-process credential internally for dashboard reads;
it never sends a collector/reader token to the browser. A credential that a
request still carries, such as a token remembered before the mode changed, is
ignored. No database login roles,
grants or migrations are created. Existing SQL login configuration (for example
local socket authentication or a pgpass file) applies to the maintenance user.

The local repository API config has been set to trusted mode and to the existing
`edda-dev` database with its existing schema owner. Activation still requires the
operator to restart the API; no service was restarted during implementation.

If trusted mode is off, enter the **private-reader** token once and leave
“Remember this device” checked to save it in this browser's local storage and
connect automatically on later visits. “Forget token” removes it. Uncheck the
option for memory-only access. Authentication rejection clears the saved token.
Tokens never go in URLs, analytics or third-party assets. Trusted mode removes
any previously saved token from browser storage.

Retained events remain in browser memory until cleared or the page closes;
disconnecting does not clear the list. The static dashboard shell contains no
private data. Use the intended private network/TLS endpoint for your deployment.

For optional EDDN inspection, add the existing galaxy-sync root as an explicit
API configuration setting before the operator's restart:

```toml
# Relative to the API configuration file; use your existing sync root.
dashboard_sync_dir = "../.eddington/galaxy-sync"
```

The equivalent CLI flag is `--dashboard-sync-dir /absolute/path/to/galaxy-sync`.
The API process needs read access to `ack.json`, `worker-state.json` and `queue/`.
It never starts capture, projection or imports, and never changes their files.
Without this option the EDDN card says “Not configured”; journal inspection
continues independently. Before the worker creates its first ACK, the optional
EDDN feed reports unavailable and retries.

When the worker runs on another host, configure the dashboard database
instead. The worker publishes its ACK, captured sequence,
`listener.json` counters and its newest 256 outcomes to
`edda_galaxy.eddn_worker_status` and `edda_galaxy.eddn_recent_outcome`.
Rows are keyed by the worker's host name and canonical spool root, since two hosts
may use the same path.

`outcomes` holds the worker's totals from its outcome ledger, replaced whole at
each publication. It is null when they cannot be read.

| Field | Meaning |
| --- | --- |
| `version` | 1 |
| `tracked_from`, `untracked` | First sequence with a recorded outcome, and retained acknowledged messages without one |
| `held`, `held_bytes` | Messages kept for [replay](GALAXY-SYNC.md#spool-retention) |
| `counts` | Messages by outcome since tracking began. Each message is counted once; a replay moves a held message to its new outcome |
| `kinds` | Up to 64 combinations of `schema`, `event`, `classification` and `reason` with `messages`, `held`, `last_sequence` and `last_at`, the most held first |
| `rejections` | Exact `held` rejection count and a `sample` of up to 12 retained rejections. Absent on older workers, null if diagnostics could not be read |
| `spool` | Payload `bytes` against `quota_bytes`, `file_bytes` on disk, `oldest_sequence` and `oldest_at`. `quota_bytes` is null for a worker that runs without retention |

Each rejection sample includes a decimal string `sequence`, `schema`, `event`,
ledger recording time `recorded_at` and a fixed `reason` code. The code is null
for unrecognized errors. The worker also checks previously recorded held rows,
even when the original kind had no reason. Only messages still held qualify.
The sample has its own limit independent of `kinds`. Neither list includes raw
rejection errors.

For ignored messages, `reason` says why a message was `ignored`: `older_observation`, `unchanged`,
`future_observation` or [`station_not_loaded`](GALAXY-SYNC.md).

The EDDN feed serves one source per client. It keeps the client's current
source (sent back as `source` with the cursor) while that source is live.
Otherwise it prefers a live local spool, then the most recently updated
worker. A local spool counts as live while its `ack.json` is recent or this
host's own worker row is live, and is skipped when its ACK is behind that
row. Liveness ages come from the database clock for database rows and from
the local clock for the spool, so clocks are never compared across hosts. A
live local spool is served without a database read; otherwise the status read
is shared by all polls for one second, and for five seconds after a failure.

Responses carry `source` (`spool` or `database`) and an opaque `source_id`.
When the request named a different source, the cursor is not applied and
`source_changed` is true; the Ingest view then drops its retained events, as
it does on `reset`. Database responses also carry `source_host`,
`source_root`, `sample_age_seconds` and `liveness`, which becomes `stale`
after 90 seconds without an update. An idle worker refreshes its row every 15
seconds and retries a failed write after 15 seconds. `worker.listener.capture`
in a database response lists [recorded capture gaps](GALAXY-SYNC.md) and the
time from which that list is complete; it is absent when that is unknown, which
does not mean capture had no gaps. A listener that exits uncleanly is recorded
only at its next start, so compare `worker.listener.last_durable_at` for the
current state. Database events keep
bounded scalar message fields and the outcome report, not the raw envelope.
The restricted galaxy reader has no access to these tables, and the legacy
`/v1/inspector/eddn` route reads only the local spool.

## Commander view

Open **Commander** to see the last confirmed location, material inventory,
current-system exploration opportunities, and body context. Location includes
source and receipt ages, the transport gap, and parser warnings. Inventory
shows completeness for Raw, Manufactured, and Encoded separately. An observed
zero is shown as zero. Unknown counts, unobserved categories, empty snapshots,
and incomplete data are labeled separately. Source-age policy applies to the
individual observations reported by the API.

Body context shows the journal-derived current body and last scanned body in
the confirmed system. The API takes no body selector and does not observe the
game's selected target. Scan facts and signal reports retain their own evidence.
Exploration opportunities are suggestions based on private journal observations.

The unsold data card shows the [unsold data](UNSOLD-DATA.md) estimate and how
long its oldest record has been held, by the record's game time. A missing
estimate reads "Not estimated", never zero, and nothing held reads as no
unsold data in the captured journal. The card shows the possible first-logged
bonus apart from the total, the part in systems that may already be sold or
lost, and a warning when holdings may be overstated, coverage has a gap or
omissions, or held items have no value. While the index is behind the received
records, an empty result says that nothing has been processed yet.

The view reads `/v1/dashboard/commander/{context,inventory,opportunities,body-context,unsold-data}`
through the same reader handlers as the regular commander API. The
`unsold-data` alias returns only the totals and coverage of
`/v1/commander/unsold-data`: it ignores the query string and has no page of
systems, samples, sales or losses. An API without the alias answers 404, and
the card says it isn't available from that API version. Trusted mode uses
the existing server-side reader credential and origin checks. Other deployments
use the dashboard's private-reader session. Large integer IDs display as exact
decimal strings.

These aliases serve the rest of what the commander API knows, with the same
handler, query and answer as the read without `/dashboard`:

| Alias | Answer |
| --- | --- |
| `/v1/dashboard/commander/profile` | [Name, credits at game start and lifetime totals](COMMANDER-PROFILE.md) |
| `/v1/dashboard/commander/wealth` | [Credits and wealth at each game start](COMMANDER-PROFILE.md#credits-and-wealth-at-each-game-start) |
| `/v1/dashboard/commander/ranks` | [Ranks and reputation](RANKS.md) |
| `/v1/dashboard/commander/factions` | [Reputation with minor factions](RANKS.md#minor-factions) |
| `/v1/dashboard/commander/engineers` | [Engineers](ENGINEERS.md) |
| `/v1/dashboard/commander/cargo`, `/v1/dashboard/commander/ship-locker` | [The hold and the ship locker](COMPANION-FILES.md) |
| `/v1/dashboard/commander/ships` | [Ships and modules](OWNED-SHIPS.md) |
| `/v1/dashboard/commander/missions` | [Missions](MISSIONS.md) |
| `/v1/dashboard/commander/community-goals` | [Community goals](COMMUNITY-GOALS.md) |
| `/v1/dashboard/commander/powerplay` | [Powerplay](POWERPLAY.md) |
| `/v1/dashboard/commander/system-survey` | [Survey of the current system](SYSTEM-SURVEY.md) |

An API without one of them answers 404.

The dashboard reads state on open and coalesces relevant collector events and
stream snapshots into a refresh after one second. It polls again after 60 seconds
without an event-triggered refresh. Refreshes run while the Commander view and
browser tab are visible.

## Storage and maintenance

The **Storage & maintenance** tab polls `/v1/dashboard/database` every ten
seconds, reporting database size, table/TOAST/index sizes of the schemas `galaxy`
and `edda_galaxy`, live and dead rows as PostgreSQL estimates them, last
manual/automatic vacuum and analyze timestamps, largest indexes, connection
activity and lock waits. Measurements are cached for ten
seconds and stamped with their observation time. PostgreSQL statistics may lag.

Database size excludes raw input queues, source artifacts, WAL and backups.
Table size already includes TOAST; ordinary indexes are added once. Dead-row
estimates are not an exact bloat or reclaimable-byte measurement.

The database and existing maintenance login are configured independently of the
restricted galaxy search reader. [Requests for Spansh
dumps](../apps/edd-ui/README.md#who-can-request) need a login other than the reader's. Monitoring runs in read-only transactions. To use a remote PostgreSQL database
for the Storage, Ingest, Backfill and Galaxy tabs, set the optional host and port alongside
the database and maintenance login:

```toml
dashboard_database = "edda_galaxy"
dashboard_maintenance_user = "your_existing_postgres_operator"
dashboard_database_host = "postgres.example.invalid"
dashboard_database_port = 5544
```

The corresponding CLI flags are `--dashboard-database-host` and
`--dashboard-database-port`. Omitting both keeps the existing local connection
defaults. Configure PostgreSQL authentication through the API user's pgpass
file. The dashboard accepts plain connection fields and has no password
setting. Maintenance operations target the same configured database.

Maintenance uses explicit JSON POSTs to `/v1/dashboard/maintenance`, with a
preview followed by a separate Apply button. Supported operations are:

- Analyze one of the tables of the typed `galaxy` schema that merges change, such
  as `system`, `body`, `station` and `market`.
- Ordinary `VACUUM (ANALYZE)` of one of those tables. Space becomes reusable
  internally; files are not shrunk. There is no VACUUM FULL or service control.

The page offers the tables that the maintenance login owns. The largest ones
need more than the 30 seconds that a statement may take here: run those with
`psql`, or leave them to autovacuum.

Only one dashboard maintenance request runs at a time. Connections have a
one-second lock timeout and 30-second statement timeout; complete maintenance
requests have a 35-second deadline. After an uncertain failure/cancel, refresh
state before retrying; no mutation is automatically retried. PostgreSQL enforces
operator privileges. No arbitrary SQL, table editing, migrations, process starts,
process stops or queue deletion are exposed.

## Dashboard tabs

The tabs are **Live events**, **Commander**, **Ingest**, **Backfill**,
**Galaxy** and **Storage & maintenance**. The URL hash records the selected tab
(`#events`, `#commander`, `#ingest`, `#backfill`, `#galaxy`, `#storage`), so
reloads and back/forward navigation keep it. An unknown hash opens Live events.

- **Live events** shows the commander's own collector journal, derived events
  and state snapshots. The collector stream stays connected for the whole
  session, whichever tab is open, so no live event is missed and Commander can
  refresh on relevant events.
- **Ingest** monitors EDDN input from `/v1/dashboard/eddn`: worker ACK cursor,
  pending queue records, inspection gaps, the delivery filter, the incoming
  EDDN event list with details, and EDDN store write timing.
- **Backfill** shows import progress, disk, local checkpoint files and import
  store write timing.
- **Galaxy** shows galaxy coverage, system density and evidence sources.

The EDDN inspector, storage and galaxy reads poll only while their tab is shown
and the browser tab is visible. Write timing feeds both Ingest (EDDN phases)
and Backfill (import phases). Polls update the rendered sections in place, so
the scroll position, focus, open selections and horizontal table scroll stay
put. A failed or busy read keeps the last good render and dims it as stale.

## Backfill and Galaxy views

The **Backfill** and **Galaxy** tabs read the database configured for Storage &
maintenance, including a remote database. Apply the galaxy-sync migration that creates
`edda_galaxy.import_progress` and `edda_galaxy.coverage_snapshot` on that target.
Until the tables exist, the view prompts you to apply the migration. The API
reads published progress and coverage rows. Galaxy polling does not scan
systems, evidence, or packed chunks, or run the coverage producer.

- **Import progress** shows the latest row per root, scope, and source observed
  in the last seven days. The percent and ETA require a usable source position
  and total. Without those fields, the view still shows the scanned-record
  ordinal and selected, outside, deferred, and skipped future patch counters.
  Records per second uses the change in ordinal between consecutive database
  samples. ETA uses the change in source position between samples with the
  same total. A counter reset or missing sample can leave these unknown.
  Charts keep the newest point in each server-side bucket, up to 500 points
  per import, and show selected systems, scanned records, and database size.
- **Disk** shows volume free, used, and total and database size from the most
  recent import sample. It also shows a separate live PostgreSQL database-size
  measurement. Volume figures describe the machine that published the
  sample. Missing measurements are shown as Unknown.
- **Coverage** shows the newest import snapshot, which tallies systems selected
  by that import, and the newest store snapshot, which a build of the explorer's
  tiles stores for all systems. A page never counts systems or bodies itself: the
  numbers are as old as the snapshot, and its time is next to them. This embedded
  page draws schema 1 snapshots only. The
  [Bun dashboard](../apps/edd-ui/README.md#galaxy-density-maps) draws all of them.
  A resumed import can omit earlier ordinals from its tally. The view shows the
  gap when the producer reports it.
- **Evidence sources and daily EDDN counts** always use the store snapshot.
  Run `eddington galaxy explorer-tiles build` to create or refresh it.
- **Local checkpoint files** are a fallback when `dashboard_sync_dir` is set
  and no database progress rows are available in the window, including when
  the database or migration is unconfigured. The API reads only local
  `imports/*.json` files, up to 64 files of at most 256 KiB from the first
  256 directory entries. Local rates use consecutive API polls. The API
  does not access the import host's filesystem.

The browser polls each visible tab's galaxy endpoints every five seconds:
progress and import write timing on Backfill, coverage on Galaxy, and EDDN
write timing on Ingest. Database responses are cached for 20 seconds
and read in repeatable-read, read-only transactions. Each statement has a
five-second timeout and each database sample has an eight-second deadline.
The view displays the age of each observation. A successful poll can return
an old import or store snapshot until the producer publishes a newer one.

To check the views with synthetic data, load the dashboard HTML, stylesheet
and `galaxy.js` from local files. Call `GalaxyDashboard.renderImports(payload)`
and `GalaxyDashboard.renderCoverage(payload)` and append the returned fragments
to `#galaxy-imports` (Backfill section visible) and `#galaxy-coverage` (Galaxy
section visible). `GalaxyDashboard.refresh(workspace, session, signal, request, parse)`
exercises the polling path with a stub `request` that resolves to an object with
a `text()` method.
The imports payload has the status, live `database_bytes`, sample time, and
`imports` array with `root`, `scope_hash`, `source`, `latest`, and `history`.
History rows are `[observed_at, selected, ordinal, database_bytes]`.
The coverage payload has the status, sample time, and `snapshots` with
`import` and/or `store` entries containing metadata and schema 1 `data`.
Use decimal strings for synthetic integer values above JavaScript's safe
range. The production dashboard preserves those values when parsing the API.

### Store write timing

Ingest shows EDDN phases and Backfill shows import phases. Each table lists the
latest published minute per phase, combining the EDDN worker or import
processes that reported that minute. Operations include failed calls. Rates use
the reported minute, and errors are summed. The API merges histogram counts to
calculate p50, p90, p95 and p99 by nearest rank. Max is the largest observed
duration. The table includes each window's age. An older phase can still appear
in the table when its 24-hour trend has no data.

Histogram buckets are powers of two: bucket *b* counts durations below
2^(b-1) µs, and the last bucket is open-ended. A percentile reports its
bucket's upper bound, clamped to the window max (the open bucket reports the
max), so it is accurate to within a factor of two. A reported 0 µs means
under 1 µs.

For the phase chosen in the 24-hour trend selector, one latency chart draws
p50, p90, p99 and max as four lines on a single shared y axis: solid, dashed,
dotted and dash-dot. The axis is logarithmic by default, with one tick per
decade, and a separate "< 1 µs" baseline appears only when a zero is present.
A selector switches to a linear axis. Pointing at the chart shows all four
values for the nearest window. Rows per second is a separate chart because its
units differ. **Trend data** expands a table of every trend point.

Each `latest` and `trend` point in the response has `window_end` (Unix seconds),
`minutes`, `operations_per_second`, `rows_per_second`, `errors` (decimal
string), and `p50_micros`, `p90_micros`, `p95_micros`, `p99_micros` and
`max_micros` (integers or null). `p90_micros` and `p99_micros` were added
without changing the other fields.

The read-only `GET /v1/dashboard/galaxy/write-timing` uses the same access,
pool, timeouts, and cache as the other Galaxy reads. An unconfigured pool shows
“Not configured.” A database without the table shows the migration
required message. The configured dashboard database login needs schema usage
and SELECT on `edda_galaxy.write_timing`.

Trend charts group the last 24 hours into at most 288 five-minute spans per
phase. Rates divide by the number of minutes with reports in the span. Empty
spans create gaps. Percentiles and max combine the samples in each span.
The table and charts do not add together different phases because they overlap.

For synthetic rendering, load the dashboard HTML, stylesheet and `galaxy.js`
from local files, make the Backfill section visible, then append
`GalaxyDashboard.renderWriteTiming(payload, "import", {}, Date.now())` to
`#import-write-timing`. Pass `"eddn"` and `#eddn-write-timing` on Ingest.
Use a payload like this one, or pass `{status: "migration_required"}` to
check the unavailable state.

```js
const windowEnd = Math.floor(Date.now() / 60000) * 60;
const latest = {
	window_end: windowEnd, minutes: 1, operations_per_second: 10, rows_per_second: 20,
	p50_micros: 800, p90_micros: 2000, p95_micros: 3000, p99_micros: 4095,
	max_micros: 4500, errors: "0",
};
const payload = {
	status: "available",
	phases: [
		{source_kind: "eddn", phase: "entity_upsert", latest, trend: [latest]},
		{source_kind: "import", phase: "chunk_write", latest, trend: [latest]},
	],
};
document.getElementById("import-write-timing")
	.replaceChildren(GalaxyDashboard.renderWriteTiming(payload, "import", {}, Date.now()));
```

## Inspecting events

- The list shows browser arrival time, event type, source, and a short context
  extracted from the payload. Newest arrivals appear first.
- EDDN defaults to a **50 ly sphere around the latest confirmed commander
  position**, independently of the galaxy-sync import box. Radius is adjustable
  from 1–500 ly. “All EDDN · firehose” explicitly disables geographic filtering.
  The filter lives on the Ingest tab. Changing it clears retained EDDN rows; the
  Live events list and the EDDN cursor are preserved.
- The API resolves commander coordinates on each page, so the filter follows
  confirmed jumps. No confirmed location means nearby EDDN waits; it never falls
  back to an origin, the configured region center, or all traffic. Existing
  transport-gap evidence is displayed with the center. Retained event distances
  refer to the commander position at delivery, not a later position.
- EDDN coordinates come from message `StarPos` where supplied. For messages such
  as commodities without coordinates, the API uses the existing restricted
  `galaxy_database` / `galaxy_user` reader to resolve the exact system name,
  game world and optional address. Missing/ambiguous matches and unknown worlds
  remain unlocated. No fuzzy names, privileged roles or upstream requests are
  used. Without that reader only events carrying coordinates can be admitted.
- Outside-radius and unlocated counts are separate from inspection gaps. A database
  lookup failure is displayed explicitly; unresolved records are excluded.
- Search covers the payload and envelope, including names and IDs. Source and
  event-type filters apply to the retained buffer, not upstream subscriptions.
- Select a row to inspect expandable parsed JSON fields, payload JSON, or its
  inspector envelope. The envelope contains stream metadata and, for EDDN,
  the original decoded EDDN envelope. Copy JSON follows the selected detail view;
  the fields view copies its underlying payload.
- Freeze list holds the visible buffer while intake continues. Resume catches
  the list up. Selected details remain stable even if the row is evicted.
- Clear empties retained rows and selection without disconnecting. Session
  arrival/gap counts remain cumulative. Those counts include derived events
  and state snapshots; they are not counts of database inserts.
- The main buffer retains at most 300 records and 8 MiB of serialized event
  JSON. Frozen rows and selected details may retain another bounded buffer.
  Integer literals outside JavaScript's safe range are shown as exact decimal
  strings, including inside copied JSON, rather than silently rounded numbers.

Collector rows are decoded private journal payloads published after raw commit
and ordered reduction. Their presence does not imply that every field was
supported by the commander parser. Derived opportunities and current exploration
snapshots have separate source labels; snapshots are not new journal arrivals.
Malformed journal JSON is archived but is not emitted by the existing stream.

## Live-only delivery and EDDN limits

The collector view uses `/v1/dashboard/events`, backed by the existing commander SSE handler, through streaming
`fetch`, which supports the reader Authorization header. The client handles
fragmented UTF-8, SSE comments, multi-line data and CRLF. It reconnects with
bounded backoff and never requests historical replay or sends `Last-Event-ID`.
The existing eight-subscriber service limit still applies. A lag notice increments
the gap count. Reconnecting begins at a new live watermark; the number of events
missed while disconnected is unknown and is not included in that counter.

### WebSocket event clients

- `GET /v1/commander/events/ws` requires a private-reader bearer token. Use this
  endpoint from clients that can set an `Authorization` header on the upgrade.
- `GET /v1/dashboard/events/ws` uses the same access settings as dashboard SSE.
  In trusted-device mode it can upgrade without a bearer token. Every dashboard
  upgrade requires an HTTP or HTTPS `Origin` whose authority matches `Host`.
  Missing or mismatched origins return HTTP 403 `dashboard_origin_refused`.

Both endpoints share the SSE subscriber limit, queue capacity, and optional
`?types=FSDJump,Location` filter. A full hub returns HTTP 429
`too_many_subscribers`. `Last-Event-ID` returns HTTP 400 `replay_not_supported`.
Every WebSocket text frame carries the same JSON as the SSE `data:` payload.
The first frame is `ready` with the current watermark and `live_only:true`.
Current state snapshots can follow, along with live events and lag notices.
Reconnects start at a fresh watermark without replay.

Send a JSON text message to replace the filter on an open socket:

```json
{"v":1,"type":"subscribe","types":["FSDJump","Location"]}
```

Use an empty array to receive all types. The limit is 64 names of up to 64 ASCII
letters, digits, or underscores each. A successful command replaces the
subscription in its existing slot, discards the prior queue and pending lag,
and sends a fresh `ready` watermark followed by any current snapshot. The new
filter applies to events published after the replacement.

The server sends a Ping every 15 seconds and accepts Ping and Pong frames.
Invalid commands, binary messages, and messages or frames over 4,096 bytes
close with code 1008. An expired reader credential also closes with 1008.
Server shutdown closes with 1001. Code 1011 signals an unavailable event hub
during filter replacement.

### EDDN inspector

`GET /v1/dashboard/eddn` (or the bearer-only `/v1/inspector/eddn`) is reader-authenticated and opt-in through the configured
root. It accepts `scope=nearby` (default), `radius_ly=50` (default, finite 1–500),
and `after=DECIMAL_SEQUENCE`. `scope=all` opts into the firehose. The first request
establishes the current worker ACK without returning history. Use `next_after`
for subsequent requests.

Each page advances through consecutive acknowledged filenames, up to 128 records,
256 KiB per file and a 1 MiB aggregate input budget, plus a bounded 64 KiB worker
state read. When a page fills, its cursor stops at the last inspected record;
the next page resumes there. `has_more` / `pending` distinguish catch-up from loss.
The dashboard requests catch-up pages every 100 ms while pending, otherwise polls
once per second, backing off to 30 seconds on failure. Worker checkpoint jumps
no longer discard all but the latest 32 records.

No directory enumeration, queue lock, filesystem size audit, process control or
mutation occurs. Serialized responses can be larger than the input budget because
payload and original envelope are both represented. File reads use the existing
bounded blocking pool and two-second request deadline. Nearby mode also performs
one bounded coordinate lookup batch as needed, with a two-second timeout, through
the same audited two-connection read-only pool used by commodity queries. Unknown
query keys, malformed cursors/scopes and invalid radii are rejected.

EDDN rows are **worker-acknowledged observations**, including outside-scope,
deferred or unsupported observations: ACK does not mean database insertion.
Captured input waiting behind the worker's ACK is not shown yet. The latest
checkpoint's per-record outcome is included only when its sequence matches;
other outcomes are unknown. Source timestamps come from the message. Capture
receipt timestamps and replay/live classification are not available in the
current queue format, so those fields remain unknown. The worker may have
replayed old input; EDDN events must never be interpreted as the private
commander's actions.

Missing/cleaned, malformed, unreadable and oversized payloads increment `skipped`
and named `skip_reasons`. Ordinary page/byte limits defer input to the next page
and do not increment gaps. `filter.outside_radius` and `filter.unlocated` describe
intentional exclusions after reading, independently of `skipped`. The gap counter
aggregates true queue-read failures with collector lag notices; it is an inspector
diagnostic, not an upstream loss measurement. Catch-up status shows the remaining
acknowledged queue backlog without raising a loss warning.
A backward ACK resets the cursor, with an explicit notice. The adapter does not
promise detection of a replay that advances beyond the prior ACK between polls.
Unchanged ACKs do not establish worker liveness: the dashboard explicitly labels
liveness unknown. The durable journal archive and retained EDDN input remain the
authorities, not this best-effort browser view.

MCP clients read the same route through the compact
[`nearby_eddn_events`](MCP-BRIDGE.md#nearby-eddn-events) tool.

## Voice

Dashboard voice is off by default. Select **Enable voice** to receive live
announcements through the browser's Web Speech API. **Test voice** checks
browser audio without waiting for a game event. The rate setting (0.5–2.0) is
saved on this device. Use only one speaker for the same game session: dashboard
voice or the Mac events client with `--speak`. Both use the same Rust policy.

Voice uses one extra slot in the same eight-subscriber limit as the event
stream. It uses `/v1/dashboard/announcements/ws` on trusted devices or an
authenticated streaming fetch to `/v1/dashboard/announcements` in reader-token
mode. Disabling voice or disconnecting closes its stream and clears pending
speech. Transport reconnects use backoff and begin at a new live watermark.
The browser drops expired items, prioritizes exploration alerts over queued
routine observations, and cancels retracted alerts, including active ones.

The browser keeps up to 512 attempted IDs and their timestamps in local
storage. Browsers with Web Locks coordinate simultaneous attempts across tabs.
If storage is unavailable the current tab still deduplicates in memory. Without
Web Locks, simultaneous attempts in separate tabs can race. The CLI ledger is
separate from browser storage. The dashboard chooses continuation phrasing in
stream order. The CLI can use completed playback order; dashboard speech
acknowledgment over the control channel is future work.

## Recent commander events for MCP clients

The reader-authenticated recent-events API and the MCP tool
`recent_commander_events` expose a window of published event frames bounded at
256 frames and 1 MiB. The window is lost on ingestion API restart. It is neither
a complete history nor an archive replay. Live subscribers still connect
at the current watermark, and SSE continues to refuse `Last-Event-ID`.
Current commander state is available through the existing state endpoints and
tools. See the [recent-events API contract](../edd-ingest-api/README.md#recent-commander-events).

## Verification

`cargo test -p edd-ingest-api --lib` covers the existing SSE contract and adds
inspector tests for reader/collector/interest audience separation, live cursor
initialization, bounded catch-up, missing/oversized/malformed files, backward
ACKs, exact integer preservation, unconfigured state and static resource headers.
Additional tests cover 350-record consecutive catch-up, byte-boundary continuation,
spherical radius edges, moving/missing commander coordinates, exact game-world
identity, invalid query parameters, and unknown-position exclusion.

`cargo test -p edd-ingest-api --lib nearby_resolves_exact_systems_with_restricted_reader -- --ignored`
creates a disposable database on the existing PostgreSQL service and proves exact
name/address/world resolution and ambiguous-name exclusion through an audited
reader. It never starts PostgreSQL or touches the live Eddington database.
The shell uses a restrictive content security policy, no-store responses,
no-referrer policy and text-only payload rendering.

Browser verification can use the embedded files with synthetic events without
starting a server. Check source/type/search filters, stable selection, all detail
views, freeze/resume, retention limits, untrusted HTML displayed as text,
fragmented SSE input, reconnect/disconnect, and narrow layouts. Actual collector
and EDDN delivery after activation requires the operator-managed processes.

The ignored `storage_is_reported_and_maintained` test
starts a PostgreSQL server of its own to verify storage accounting, previews that
change nothing, and analyze/vacuum. Authentication tests verify trusted endpoints, cross-origin rejection,
continued protection of the regular API, input bounds and the SQL allowlist.
