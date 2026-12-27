# Game companion files and local configuration

The collector samples the game-generated JSON files in the configured journal
directory as well as tailing `Journal.*.log`. The default companion files are
`Market.json`, `Cargo.json`, `Status.json`, `Outfitting.json`, `Shipyard.json`,
`ModulesInfo.json`, `NavRoute.json`, `Backpack.json`, `ShipLocker.json`, and
`FCMaterials.json`. This follows the game's
[journal/file interface](https://hosting.zaonce.net/community/journal/v37/Journal_Manual_v37.pdf).
Missing files are normal. No other filesystem directories are scanned.
`companion_files` can add up to sixteen JSON basenames for future game files.

Snapshots contain exact UTF-8 contents, a SHA-256 digest, source basename and
collector capture time. Capture time does not establish when the game last
updated a file; use the timestamp inside its contents. Stale market files can
belong to a previous station. Parse validity does not establish semantic currency.
Each file is at most 1 MiB. Partial JSON and files changing during the read are
retried on a later poll. Files must be regular files; Unix opens reject symlinks.

Changed observations enter the existing durable collector spool before upload.
They have separate receipts and do not consume journal sequences, change journal
identities, or enter material-inventory reduction. An unsent observation is kept
until its matching receipt arrives; later changes are sampled after that. Queue
and journal records share `max_spool_bytes`. Preserve collector state across updates.
Pause/rejection gates apply to both transports. `--once` sends available snapshots
and complete journal lines, then exits. Older servers require
`--no-companion-files` until upgraded; pending snapshots remain retained.

The API stores the latest received version per filename atomically under
`<data_dir>/companion/`, separately from journal history. It additionally retains
**immutable commodity-market snapshots** in `companion/market-history/`, keyed by
the exact file digest and indexed by lossless decimal market ID, station/system
labels and original game timestamp. Repeated delivery of the same contents keeps
one observation and its original receipt time. Revisiting a station with changed
contents retains another version; observations from other stations remain available.
Startup also archives an existing latest `Market.json` without requiring the
collector to resend it. Missing market IDs cannot establish station-scoped history.
Previously overwritten files cannot be recovered retroactively.

Market history is capped at 4,096 observations and 256 MiB; no automatic eviction
occurs. At capacity, new observations are not acknowledged and stay pending at
the collector. Latest-file capture supports up to 64 filenames. Plotted-route retention
is described below. Quiesced runtime backup/restore now preserves these files and their
original receipt envelopes as a separate format5 authority, including immutable
market history. See [companion recovery](BACKUP-COMPANION-RECOVERY.md) for bounds,
validation and compatibility. Companion contents never become journal events.
Polling and overwrites cannot recover every intermediate game update or changes
made during an outage. This is observed current-file capture, not a complete
historical market feed. Trade analysis and public-market enrichment remain separate.
If a source disappears or contains a partial rewrite, the last received snapshot
remains available; it must not be treated as proof the file is still present.

Collector credentials authorize `POST /v1/collector/files`; independent reader
credentials authorize `GET /v1/commander/files/Market.json` (or another basename).
Reads return the original snapshot plus server receipt time. Missing observations
return 404. Reader credentials cannot upload; collector credentials cannot read.
The MCP bridge exposes `get_game_file` with a basename, optional top-level `field`
(for example `Items`), and `offset`/`limit` for bounded array pages. It preserves
station/system identifiers and file timestamps in the default response.

Two reads answer what the hold and the ship locker contain, with names from the
game or the public catalogs. `GET /v1/commander/cargo` uses `Cargo.json` and
`GET /v1/commander/ship-locker` uses `ShipLocker.json`; the dashboard has both
under `/v1/dashboard/commander/`. They take no query. Over MCP, use
`get_game_file`.

- `file.status` is `captured`, `not_captured` or `unreadable`. A list is `null`
  when it is unknown and empty when the game wrote an empty one.
- While `vessel` is `SRV`, `Cargo.json` lists the SRV's cargo. The ship's cargo is
  then unknown.
- The locker leaves out the backpack. It adds up the rows that the game splits by
  the commander an item was taken from, and never returns those IDs.
- `mission_id` is `null` for an item without a mission, which the game can write as
  the largest number.
- `unreadable_rows` counts rows without a usable name or count.

`list_market_snapshots` lists retained observations, optionally filtered by exact
`market_id`; its immutable `snapshot_id` selects history through
`get_game_file(name="Market.json", snapshot_id=...)`. The corresponding reader-only
HTTP endpoints are `GET /v1/commander/market-snapshots` and
`GET /v1/commander/market-snapshots/{snapshot_id}`. Listing supports `market_id`,
`offset` and `limit` (1–100), and orders observations by reported game timestamp.
Historical prices are not advertised as live prices.

`diff_market_snapshots` (HTTP `GET /v1/commander/market-snapshots/diff`) compares
two retained observations of one market. It accepts `market_id`, `from` and `to`
snapshot IDs, `commodities` (comma-separated over HTTP, a list over MCP),
`min_change`, `include_unchanged`, `offset` and `limit` (1–100, default 50).
Without `to` it uses the market's latest snapshot. Without `from` it uses the
next older snapshot relative to `to` in listing order, breaking game-time ties by
snapshot ID. Changes are `to` minus `from` even when the IDs are given in reverse
order. Each commodity, matched by exact `Name`,
reports stock, demand, buy and sell price before and after with the exact integer
change; it is `changed`, `added`, `removed` or (only on request) `unchanged`.
`min_change` drops changed rows whose largest integer change is smaller, and added
or removed commodities are always reported. The response names both snapshots'
IDs and game timestamps. If the defaults cannot select two distinct snapshots,
the result is `status: "insufficient_history"`. This includes choosing the oldest
snapshot as `to` or the latest as `from` and leaving the other side unspecified.
Refusals carry a JSON `error` code.
`different_markets` (409), `market_snapshot_not_found` (404),
`invalid_market_diff_query` (400) or `market_snapshot_unreadable` (422).
An explicit empty `Items` array reports an empty market. A missing or malformed
array, a blank commodity name or a duplicate name makes the comparison unreadable.
HTTP retains the existing explicit development-only client opt-in; HTTPS remains
the collector default. Snapshot content stays private and is not published publicly.

## Plotted route history

Three private reader endpoints return route evidence with `Cache-Control: no-store`.
The third [compares a route with the catalog](#what-the-catalog-lacked-before-a-plot).

- `GET /v1/commander/routes` lists the newest route plots first. Each entry
  includes plot time, file evidence, end time and reason, explicit clear time,
  waypoint count, and first and last systems. Unobserved plots appear with
  unknown waypoint data.
- `GET /v1/commander/routes/current` returns `active`, `unobserved`,
  `cleared`, or `never_captured`. An active route includes ordered waypoints
  with `star_system`, lossless decimal-string `system_address`, `star_pos`
  in light-years, and `star_class`. Optional zero-based `offset` and `limit`
  (1–64, default 64) page through the waypoints. Use `route_id` to detect
  a re-plot between pages. The MCP `get_current_route` tool uses this endpoint.

- Design decision: An observed route ID combines the file's original
  timestamp with the SHA-256 digest of its exact contents. An unobserved
  plot has a journal sequence and time, with a null route ID. Individual
  jumps leave the route identity intact.
- Design decision: Match exact source timestamps first. Within the same
  timestamp, pair files in receipt order with journal plots in sequence
  order, favoring the latest plots if fewer files were captured. Otherwise
  match the earliest available file at most five seconds after a plot,
  before any intervening re-plot or clear. An unmatched journal plot
  remains unobserved. An unmatched valid file is route evidence on its own.
  These rules use source timestamps for matching across transport delays.
- Design decision: A re-plot ends its predecessor with reason `replotted`.
  A `NavRouteClear` or explicit empty file ends the active route with reason
  `cleared`. Empty files lacking a source timestamp use the collector's
  capture time, identified in the clear marker. Destination arrival is
  reflected when a clear is observed.
- Design decision: Return the latest 64 plot entries, retaining up to 128
  route signals in the verified processed journal prefix and up to 128
  companion observations or 8 MiB of serialized envelopes, whichever comes
  first. Companion retention evicts oldest receipts first. Coverage carries
  processed/received sequences, transport gaps, and truncation. Journal route
  signals rebuild from the archive in either storage authority. The API
  seeds retention from an existing latest file and preserves the bounded
  companion history across restarts and runtime backup/restore.

### What the catalog lacked before a plot

`GET /v1/commander/routes/reconnaissance` compares a route with the public
galaxy catalog as it was before the plot. It is private like the other two, and the
dashboard has all three under `/v1/dashboard/commander/`, where Commander shows them in Travel.

| Parameter | Meaning |
| --- | --- |
| `route_id` | A retained route. Without it, the active one |
| `compare_to` | Another retained route, flown or not |
| `offset`, `limit` | A page of the waypoints, 1–64 at a time |

Each waypoint has one `class`:

| Class | Before the plot, the catalog |
| --- | --- |
| `not_in_catalog` | Didn't have the system |
| `route_only` | Had it only because plotted routes named it |
| `survey_incomplete` | Had a dated report, with bodies or their number missing |
| `count_matches` | Had as many bodies as somebody had counted. Scan details can still be missing |
| `uncertain` | Isn't known. `uncertain_because` says why |

| `uncertain_because` | Reason |
| --- | --- |
| `not_checked` | The catalog wasn't read for this system |
| `catalog_incomplete` | The check predates the plot or a verified full import by plot time could not be established |
| `may_have_come_from_plot` | The catalog had the system, and nothing proves that it did before the plot |
| `reported_since_plot` | A report from the system came in between the plot and the check |
| `undated_facts` | The catalog had facts about the system that carry no time |

`summary` counts each class in `jumps` and in `systems`. A jump is an arrival, so a system
that the route passes twice is two jumps and one system. The start is a system and not a
jump. The totals are those of the whole route on every page. With `compare_to`, `compared_with`
has the baseline and totals of the other route and `shared_systems`, and each waypoint has
`on_other_route`. Both compare by system address.

`baseline.status` is `complete`, `partial`, `pending`, `not_retained` (its baseline
is gone), `not_configured` (the API has no galaxy database) or `unreadable`. In every
one but the first, systems without a check are `uncertain` and never count as missing.
`baseline.catalog` describes the first check. It gives the full import verification time,
when available, and the last merge time. A complete check can still have uncertain results.

An unknown route returns 404 `route_not_found`, and an invalid query returns 400
`invalid_route_reconnaissance_query`.

#### How a baseline is made

A public report of the same route can reach the catalog before or after the private file
arrives, and the catalog doesn't store when it first got a system. So the API looks up
the systems of each captured route once, right after the upload, and keeps the answer.

- **Missing.** The catalog retains systems. An absence at or after plot time counts
  only if the loader verified the full import by plot time. A later report cannot
  change the saved result. The API checks for one `verified-stream` receipt matching
  the contiguous load batches in `galaxy.progress`. An interrupted load can have
  contiguous batches too. Older or manual loads without a receipt leave missing
  systems uncertain. Import verification says nothing about unexplored space.
- **Present.** A public report of this route may have arrived first. A system counts
  as previously known only if its row predates a database snapshot mark or another
  route check already found it. That mark or check must precede the plot by at least
  one minute. The API takes marks every minute and keeps them in memory for a day.
  An old report may arrive late, so its date alone cannot prove membership. A missing
  visit time never establishes absence.
- **Older checks.** If the check of an earlier route didn't find a system, `absent_at_earlier_check`
  has that time. It establishes absence only for then, so the class doesn't change.

The galaxy reader needs read access to `galaxy.progress` and `galaxy.source_position`
as well as the catalog tables. The API loses its marks on restart. For the first
minutes, even dated systems can be `uncertain` without a prior check. The game writes the time
of the player's computer. If that clock is visibly fast, the plot counts as earlier. A clock that is
slow by more than a minute can go unnoticed.

One worker per commander checks pending routes. After a failure it retries for about
thirteen minutes. New uploads can wake it sooner. A later upload or restart also retries
outstanding work. Routes captured before this version are looked up at the first start, so most of
their systems that are there now are `uncertain`.

Baselines are in `companion/.route-baselines`, for the routes in the retained history and up
to 8 MiB. The oldest go first. Nothing of a private route is written to the
public catalog. An [expedition](EXPEDITION-PROGRESS.md) keeps its own copy in `companion/.expeditions`.

#### What a plot proves

A plotted route proves that a system exists, with its name, address, position and the class of its
main star. It takes a visit to learn how many bodies it has, and scans to learn what they are.

A missing system doesn't show that nobody was there. People explore without sending reports, and
the game doesn't say in a route who came first. So `not_in_catalog` promises no credit for a
first discovery.

## Route scan evidence

The read-only MCP neutron-star query combines `GET /v1/commander/routes/current`
with the local public catalog and this reader-only endpoint:

```text
GET /v1/commander/body-scans?bodies=42%3A1%2C18446744073709551615%3A1
```

The decoded `bodies` value contains 1–64 comma-separated
`system_address:body_id` pairs of unsigned decimal strings. The response's
`bodies` array echoes each pair in request order with a `status` of `scanned`,
`not_observed_in_imported_journals`, or `unknown`. Only a processed `Scan` with
both matching IDs supplies scan evidence. Missing matches stay unknown during
a transport gap or after index truncation. Existing positive matches remain
available in either case.

Both storage authorities maintain an in-memory index of up to 1,000,000 distinct
pairs in up to 262,144 systems using the same verified processed prefix as the
[construction cache](CONSTRUCTION-QUERIES.md). Bodies that only
`SAAScanComplete` names count toward the bound, because the same index serves
the [system survey](SYSTEM-SURVEY.md). Only scanned pairs contribute to
`coverage.indexed_body_keys`. Mapping-only entries and the system limit can
therefore cause truncation below one million scanned pairs. Commander
resets don't clear scans from this read. The endpoint returns HTTP 503
while the index is unavailable or behind the processed prefix. Its `coverage`
reports `processed_through`, `received_through`, `indexed_body_keys` and
`unscoped_scan_events` as decimal strings, plus `transport_gap` and
`index_truncated` flags. These reads do not modify the archive or catalog.

## Configuration

The collector, ingestion API, event client and MCP server read their settings
from the `[app]` table of a shared `eddington.toml` (see `eddington.example.toml`), or
from a legacy per-app `config.toml`. [Local launch](LOCAL-LAUNCH.md#shared-configuration)
describes the lookup order, `--config PATH`, `EDDINGTON_CONFIG` and migration.
`--no-config` disables automatic loading for fully explicit launches and isolated
process tests; it conflicts with `--config`.
Each app also has a committed `config.toml.example` beside its manifest. Local
`eddington.toml` and `config.toml` files and token files are ignored by Git.

Keys use existing CLI names with underscores. CLI values override file values;
built-in defaults apply last. Unknown keys and invalid TOML fail before startup.
Path values ending in `_file` or `_dir` (and the API's `commander_sql_config`)
are relative to the config file; other values and CLI paths are relative to the
working directory. Use absolute Windows paths in single-quoted TOML strings.
Shell variables such as `$env:USERPROFILE`, `%LOCALAPPDATA%` and `~` are not expanded.
Credentials remain in separate token files; TOML stores their paths only.

From the repository root, after copying/editing the examples:

```sh
cargo run -- ingest-api
cargo run -- events
cargo run -- mcp
```

Use separate terminals for the API and event client. MCP normally runs under its
host. Existing shell launchers still pass their explicit defaults; direct
launch is the simplest way to use TOML without launcher overrides.

### Upgrade notes

When started from the workspace root and using per-app config discovery, the
collector and other Rust apps move `apps/<application>/config.toml` to
`<application>/config.toml`, keeping the existing token, state and journal path
targets. When both paths resolve to files, the app compares their contents,
including through symlinks. Matching configs use the new path, and differing
configs stop startup with both paths named. Symlinks stay in place. If there
is no usable destination and the move is blocked, the app loads the old file
and prints a warning. See the
[local launch upgrade notes](LOCAL-LAUNCH.md#upgrade-notes) for manual moves.

## Gaspra

Clone this repository once on Gaspra, with Rust and the Visual Studio C++ build
tools installed. Copy `edd-collector/config.toml.example` to
`edd-collector/config.toml`. Edit the Mac address, Windows username and
**existing** state/token locations. Do not create a new collector identity or
delete its state. The Mac API must be upgraded/restarted before snapshot uploads.

Run from the repository root in PowerShell:

```powershell
cargo run --release -p eddington --no-default-features --features collector -- collector
```

For later updates, stop the collector with Ctrl-C, then:

```powershell
git pull --ff-only
cargo run --release -p eddington --no-default-features --features collector -- collector
```

Git leaves the ignored config and existing state/token files in place. Cargo
rebuilds as needed. Native Windows build, filesystem durability and live LAN
acceptance must still be verified on Gaspra; Mac tests do not establish those.

## Isolated verification

```sh
cargo build -p eddington
python3 scripts/check-companion-files.py --bin-dir /actual/cargo/target/debug
```

The script creates synthetic files/credentials and ephemeral local services in a
temporary directory. It checks all ten companion files, exact bytes, TOML paths,
CLI overrides, market history across stations and revisits, deduplication,
API/collector restart, partial rewrites and unchanged journal history. It never
reads the live game directory or restarts live services.
