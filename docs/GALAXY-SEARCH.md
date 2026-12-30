# Searches in the typed galaxy tables

The API and the MCP bridge answer questions from the PostgreSQL schema `galaxy`
([how it stores things](design/GALAXY-STORAGE.md)). [Galaxy query routes](GALAXY-QUERY.md)
has their limits and how to switch them on.

| MCP tool | API route `/v1/galaxy/search/…` | Question |
| --- | --- | --- |
| `galaxy_systems` | `systems` | Which systems are like this? |
| `galaxy_bodies` | `bodies` | Which stars, planets and moons are like this? |
| `galaxy_stations` | `stations` | Which stations, settlements and carriers are like this? |
| `galaxy_markets` | `markets` | Where can I buy or sell this, or rare goods? |
| `galaxy_trades` | `trades` | Which two stations trade best there and back? |
| `galaxy_hotspots` | `hotspots` | Where is a hotspot of this mineral, and who pays most for it? |
| `galaxy_materials` | `materials` | Where do I collect a raw material, and where is the next trader? |
| `galaxy_carrier_materials` | `carrier-materials` | Which fleet carrier sells or buys this on-foot material? |
| `galaxy_changes` | `changes` | What changed near me since my last visit? |
| `galaxy_colonies` | `colonies` | Which system is worth claiming? ([scores](#systems-to-colonize)) |
| `galaxy_opportunities` | `opportunities` | Where can I help those I support, or hinder those I oppose? ([guide](POLITICS.md)) |
| `galaxy_boxel_gaps` | `boxel-gaps` | Which systems are probably missing in the records? ([guide](BOXEL-GAPS.md)) |
| – | `boxel-estimates` | How many systems are probably missing in each cube? ([guide](BOXEL-ESTIMATES.md)) |
| `galaxy_route` | `route` | How does my ship get there in few jumps? ([guide](ROUTES.md)) |
| `galaxy_grand_tour` | `grand-tour` | What is worth doing in the time that I have? ([guide](GRAND-TOUR.md)) |
| `galaxy_read_systems` | `read-systems` | What is in these systems? |
| `galaxy_read_station` | `read-station` | What does this station have? |
| `galaxy_history` | `history` | How did population, influence or prices change? |
| `galaxy_terms` | `terms` | Which values does a filter know? |

The dashboard has the same routes under `/v1/dashboard/search/galaxy/`, and one more there
for [names](#stations-and-bodies-by-name). All are `POST` with a JSON body of at most 4096
bytes and need the reader credential.

## Searches near a point

```json
{"near_system": "Sol", "radius_ly": 200, "limit": 10,
	"filter": {"materials": [{"name": "polonium", "min_percent": 0.8}], "landable": true, "order": "material"}}
```

These filters of `bodies` find something to fly to: valuable bodies, bodies with
a genus, and bodies where nobody reported a footfall:

```json
{"min_value_cr": 1000000, "order": "value"}
{"signals": [{"name": "stratum", "include_unconfirmed": true}], "landable": true, "max_gravity_g": 0.5}
{"no_footfall": true, "max_age_hours": 720}
```

Start from `near_system` (a name or address), from `center` (`[x, y, z]` in
light-years), or without both from the last confirmed place of the commander.
`radius_ly` is 100 and `limit` 20 if left out, and the most are 100000 and 100. A
search for systems with a `name_prefix` and no `radius_ly` looks everywhere.
Do not give both `center` and `near_system`. Coordinates must be finite and each
must be within ±100000 light-years; the minimum radius is zero, and the minimum
limit is one. Rust callers use checked `edd_galaxy_search::Near::new` after
resolving one origin; HTTP and MCP keep the same request format.

Everything in `filter` is optional. A list accepts any of its values, except
where the table says *every*. A value that nobody reported satisfies no filter.
Names of values ignore case, spaces and punctuation, so `high_tech` and
`High Tech` are the same. A name that does not exist is refused, and the answer
lists those that do.

`side` is what the player does. With `buy`, which it is if left out, stations count
that sell the goods, and with `sell` those that want them. For how an assistant
gets from a question to a search, see
[Answer a player's question](MCP-BRIDGE.md#answer-a-players-question).

| Search | Filters |
| --- | --- |
| `systems` | `name_prefix`, `min_population`, `max_population`, `allegiances`, `governments`, `economies`, `securities`, `powers`, `power_states`, `star_classes`, `min_bodies`, `max_bodies`, `max_age_hours`, `min_age_hours`, `faction` with `min_influence_percent`, `faction_states`, `conflicts`, `signals` (*every*), `colonizable`, `survey`, `catalog` (see [gaps in the catalog](#gaps-in-the-catalog)), `departure_faction`, `departure_power`, `claim_faction`, `claim_allegiance`, `acquisition_power`, `bodies` (*every*: `like` with the filters of `bodies`, and `min_count`) |
| `bodies` | `classes`, `landable`, `atmospheres`, `volcanic`, `volcanism`, `terraforming`, least and most of `gravity_g`, `temperature_k`, `mass_earths` and `radius_km`, `max_arrival_ls`, `materials` (*every*: `name`, `min_percent`), `signals` (*every*: `name`, `min_count`, `include_unconfirmed`), `ring_classes`, `reserves`, `no_footfall`, `min_value_cr`, `max_age_hours`, `order` (`distance`, `material`, `signal`, `gravity`, `value`), `hide_completed` (see below) |
| `stations` | `name`, `types`, `include_carriers`, `surface`, `services` (*every*), `material_trader` (`raw`, `manufactured`, `encoded`), `technology_broker_type` (`guardian`, `human`; see below), `max_broker_evidence_age_hours`, `modules` (*every*: `name`, `class`, `rating`), `ships` (*every*), `min_pad`, `allegiances`, `governments`, `economies`, `faction`, `max_arrival_ls`, `max_age_hours` |
| `markets` | `commodity` or `rare`, `side` (`buy`, `sell`), `min_quantity`, `price_limit`, `max_market_age_hours`, `order` (`price`, `distance`), `station` with the filters of `stations` |
| `trades` | `max_hop_ly` (40), `cargo` (100), `max_market_age_hours` (48), `station` |
| `hotspots` | `mineral`, `min_count`, `ring_classes`, `reserves`, `max_arrival_ls`, `min_demand`, `max_market_age_hours`, `station`, `sell_radius_ly` (see [rings with a sell nearby](#rings-with-a-sell-nearby)) |
| `materials` | `materials` (*every*; the first decides the order), `max_gravity_g`, `max_arrival_ls`, `volcanic`, `max_trader_ly` (100), `station`, `farming`, `farming_order` (`rank`, `distance`; see [material farming](#material-farming)) |
| `carrier-materials` | `material`, `side` (`buy`, `sell`), `min_quantity`, `price_limit`, `max_age_hours`, `order` (`price`, `distance`) |
| `changes` | `hours` (168), `min_influence_points` (5), `min_price_percent` (20) |
| `colonies` | `weights`, `must_have` (*every*), `min_landable`, `home_system`, `claim_faction`, `claim_allegiance`, `departure_faction`, `departure_power`, `acquisition_power` (see [systems to colonize](#systems-to-colonize)) |
| `opportunities` | `support`, `oppose` (each with `powers`, `factions`, `superpowers`), `kinds`, `include_outdated` (see [politics](POLITICS.md)) |

`surface` finds only ports on the ground (`true`) or in space (`false`). One of which nobody knows is in
neither ([where ports are](design/STATION-HOSTS.md)). `latitude_deg` and `longitude_deg` in the
answers are there if somebody reported them.

The answer has `rows`, nearest first unless the search ranks them. With
`search_complete: false` the time was up: nothing is missing nearer than
`searched_radius_ly`, and nothing is known beyond it. Ask again with a smaller
radius or more filters, not with a higher limit, or
[continue the search](#continue-a-partial-search). A module or ship that at
most 1,000 stations sell is found in the whole radius, however large. `markets`
reads the offers of the commodity from an index when the stations near the point
take too long, and in order of price before them from a radius of 10 light-years.
The index `market_in_stock` or `market_wanted` of migration 0084 makes that fast, and
`eddington galaxy-store install` builds both beside running work. With `min_quantity: 0`
there is only the way from station to station. `bodies` with `order: "value"` reads
the most valuable bodies of the galaxy first from a radius of 500 light-years, if the
database has the [optional index](design/GALAXY-STORAGE.md#the-most-valuable-bodies-of-a-wide-radius)
for it. `hotspots` answers with
two such lists, `hotspots` and `markets`, unless it asks for `sell_radius_ly`.

IDs and addresses are decimal strings. Null means that nobody reported the value,
which differs from a reported `none` or 0. A row of `bodies` has the `atmosphere` and,
as `pressure_atm`, its pressure at the ground, where that of Earth is 1. Times such as `updated_at` and
`market_at` say how old the facts are. A system without `updated_at` has no
dated visit evidence. Plotted routes and some carrier reports can name a
system without establishing a visit. A search with no matches does not
establish absence.

### Continue a partial search

Add `?resumable=true` to a search. If the time is up, the answer then has
`continuation`:

```json
{"token": "…", "expires_in_seconds": 598, "requests_left": 14}
```

`POST /v1/galaxy/search/continue` with `{"token": "…"}` goes on from the last shell that
was finished, and returns the answer for the larger radius. That answer replaces the
earlier one: its rows are the best of the whole radius searched so far, not only the new
ones. It has another `continuation` if the time was up again. Without `resumable` nothing
changes, and a complete answer never has a `continuation`. The dashboard has the same
route under its own prefix. A token works only under the prefix that it came from.

**Consistency.** When the last part is done, the rows and their order are those of one
search that was never interrupted. Shells that were finished are not read again, and the
one that was not is read again from its start. All parts must see the same data, so the
server compares the PostgreSQL snapshot and the start time of the server before and after
each part. If any transaction ended in between, the search doesn't go on, and the answer
is an error, never a mix. This counts writes in every database of that PostgreSQL server,
also those that have nothing to do with the search. **While reports are being imported,
most searches therefore can't go on.** The center, the filters, the radius and the limit
stay those of the first request, also if the commander has moved since.

**What can go on.** `systems`, `bodies`, `stations`, `markets`, `carrier-materials` and
`colonies`. Otherwise `continuation` is `{"unavailable": "…"}` with a reason:

| Reason | Meaning |
| --- | --- |
| `unsupported_search` | `trades`, `hotspots`, `materials` and `changes` are not one walk from the center outward. A filter that nobody has checked for this counts too. |
| `relative_time` | What matches depends on the time of the request: `max_age_hours`, `min_age_hours`, `max_market_age_hours`, `no_footfall`, `survey` and `catalog`. A row could stop matching between two parts. |
| `private_evidence` | What matches depends on the commander's journal: `hide_completed`, `technology_broker_type` and `max_broker_evidence_age_hours`. |
| `data_changed` | Something was written while the first part ran. |
| `not_verified` | The version of the data could not be read. |
| `no_progress` | This part finished no shell, so the next would not either. |
| `work_limit`, `expired` | The search had all its requests, or all its time. |
| `too_large`, `busy` | The server can't keep these rows, or not one more search. |

The faster ways to an answer, such as the index of a commodity or of the most valuable
bodies, are tried only in the first part. The later parts go from shell to shell.

**Limits.** A search can go on for 10 minutes after its first request, and going on does
not extend that. It can take 15 requests, those that failed included, each with the time,
the slots and the checks of any other search. The server keeps up to 4 searches per
caller, where a new one replaces the oldest, 64 in all, 2 MiB of rows for one and 32 MiB
for all. They are in the memory of the API process, so a restart ends them. No connection
or transaction is open between two requests.

**Who can go on.** Only the caller that got the token, with the same commander. With
[accounts](ACCOUNTS.md) that is the session, and signing out ends its searches. In
trusted-device mode and with the reader token there are no sessions, so everybody with
access is the same caller and only the token, which is random, tells searches apart. A
token works once. If a request fails, times out or is given up, the same token still
works. If the answer was sent but lost on the way, start the search again.

### Search in the background

An administrator can have the server go on with a search that takes minutes, and come back
for the results. This needs [accounts](ACCOUNTS.md) and is off by default. It is turned on
with a table in the API's settings and a restart:

```toml
[edd-ingest-api.deep_searches]
directory = "path/to/deep-searches"  # private files, apart from every data_dir
minutes = 10                         # 1–60: how long one search may work
keep_days = 7                        # 1–90: how long it is kept after its end
```

The API requires accounts, a galaxy database and the limits shown above. Choose a dedicated
directory outside every `data_dir` and the `commanders_dir` used for newly paired collectors.
The API creates it if needed. On first use an existing directory must be empty and private
(0700 on Unix). A shared or unrelated directory is refused without changing its permissions.

| Request under `/v1/dashboard/deep-searches` | Effect |
| --- | --- |
| `POST` with `{"kind": "markets", "request": {…}, "view": {…}}` | Checks the search like any other and puts it in the queue. `request` is what `/v1/dashboard/search/galaxy/{kind}` takes. `view` is optional, for the page to show the search again. The status is 202, or 200 with the earlier search if the same one already waits or runs. |
| `GET` | All searches of this account, without results, and the limits. `status` is `disabled` without the table. |
| `GET` with `/{id}` | One search with its `answer`, also while it runs |
| `POST` with `/{id}/stop` | Stops it. What it found stays. |
| `POST` with `/{id}/resume` | Goes on where it stopped |
| `POST` with `/{id}/rerun` | Adds the same search again, as a new one |
| `DELETE` with `/{id}` | Removes a search and its file, and stops it first if it has not ended |

**What it can do.** The same searches as [above](#continue-a-partial-search). For
`unsupported_search`, `relative_time` and `private_evidence` the answer is
`deep_search_unsupported` with that `reason`. The center is looked up once, when the search
is added, and stays the same if the commander moves.

**Consistency.** A search works in parts of 10 seconds, or up to 60 if a shell needs more.
All parts read one PostgreSQL snapshot, so other writes neither stop the search nor show up
in it, and the results are those of one search that was never interrupted. `data_at` is the
moment of the snapshot. Reports have their own times, as always. A search ends as soon as
nothing farther out can change the answer, so it doesn't have to read the whole radius.

| `state` | Meaning |
| --- | --- |
| `queued`, `running` | `ahead_in_queue` says how many are before it. `searched_radius_ly` is the radius that is done. |
| `complete` | The answer is the best of the whole radius |
| `stopped` | The answer is the best within `searched_radius_ly` only. `reason` says why it stopped. |

| `reason` | Meaning | Can resume |
| --- | --- | --- |
| `canceled` | Somebody stopped it | Yes |
| `gave_way` | Another connection waited for a table that the search was reading | Yes |
| `failed` | `problem` has the error, for example `galaxy_query_timeout` | Yes |
| `time_limit` | It worked for all of `minutes` | No |
| `no_progress` | One shell takes longer than 60 seconds | No |
| `too_large` | There is no room for the results | No |
| `data_changed` | It was resumed, but the data were no longer the same | No |
| `restarted` | The API ended while it ran | No |
| `not_allowed` | The account is no longer an active administrator | No |

**Resume or run again.** The snapshot is only open while a search works. A search that
waits or has stopped holds no connection and no transaction. Resuming takes a new snapshot,
and goes on only if it shows the same data as the first. That is possible within 10
minutes, if a part was finished, and with the time that is left. That comparison counts writes in every database of the PostgreSQL
server, accounts included, so **on a server that takes in reports, resuming usually ends
with `data_changed`**. The earlier results stay. Running again starts from
the center with current data. The earlier search stays available for comparison.
Results of two searches are never mixed.

**Limits.** One search runs at a time and five wait. An account keeps 20 searches, and all
accounts together 40. Results take up to 2 MiB for one search and 32 MiB for all. When
there is no room, a new search is refused, and nothing is deleted early. Queued searches
survive a restart. A running one stops as `restarted` with the results it has, because the
place to go on from is only in memory.

**Load.** The searches have one connection, `edd-api-galaxy-deep-search`, beside those of
other searches, and use no parallel workers. A search waits up to 30 seconds for a moment
when nobody else searches, and [comparisons](SEARCH-REQUESTS.md) wait for it. While it
works, its snapshot keeps `VACUUM` from removing rows that were deleted since, on the whole
server and for up to `minutes`. Between two parts it looks whether something waits for a
table that it reads, such as a migration, and stops if so. That can take a minute.

**Who can see them.** Only the account that added a search, and only while it is an
administrator. This is checked for each request and before each part. Other
administrators get 404, like for a search that doesn't exist. Trusted devices and the
reader token don't say who asks, so they get 403. Signing out leaves a search running.
Disabling the account or removing its role stops it before the next part. Each search is a file
with mode 0600 in a directory with mode 0700, not encrypted. Leave the directory out of
backups that others can read. The API's log has no search or result, but PostgreSQL logs
the values of slow statements if `log_min_duration_statement` is set.
`log_parameter_max_length = 0` turns that off.

### Rings with a sell nearby

`hotspots` with `sell_radius_ly` (0 to 1000) answers with `rings` instead of the
two lists:

```json
{"near_system": "Sol", "radius_ly": 100, "limit": 10,
	"filter": {"mineral": "platinum", "ring_classes": ["metallic"], "min_demand": 500, "sell_radius_ly": 40}}
```

Each ring with hotspots of the mineral is one row:

- `hotspot_count`: hotspots of the mineral on this ring. `min_count` and
  `ring_classes` apply to each ring, not to the body.
- `other_hotspots` and `other_hotspot_count`: hotspots of other minerals reported
  on the same ring. The reports don't say where in the ring they are, so this
  doesn't mean that they overlap.
- `ring` with `ordinal`, `name`, `class` and `signals_at`, the body's `reserve`,
  `arrival_ls`, `body_signals_at` and `scanned_at`, the `system` and `distance_ly`.
  A ring class or reserve that nobody reported is null.
  `name` is null only if the name of the body is unknown too.
- `sell`: the best result of the sell side of `markets` within `sell_radius_ly`
  of the ring's system, with the same `min_demand`, `max_market_age_hours` and
  `station`. `best` has the `station`, `sell_price`, `demand`, `distance_ly` from
  the ring's system, `market_at` and `age_hours`.

Rings rank by `hotspot_count`, then by `other_hotspot_count`, then nearest
first. `limit` counts rings after ranking, and there is no estimate that combines
price and distance. Rings with the same system share one search for a buyer.
The searches for buyers share the time that the rings leave, and `sell.status`
says what each one found:

- `found`: the whole sell radius was searched, and `best` is the best price.
- `no_sell_in_range`: the whole sell radius was searched, and no market buys
  enough.
- `partial`: time ran out after `searched_radius_ly`. `best`, if any, is the best
  within it, and a better one may be farther.
- `timeout`: time ran out before the search covered any of the sell radius.

`sell_coverage` counts the systems by status, and `complete` says whether every
system was searched completely. `search_complete` and `searched_radius_ly` at
the top are about the rings. A hotspot count is a signal, not a yield.

### Guardian and Human technology brokers

The `technology_broker` service only says that a station has a broker. Guardian
and Human brokers offer different catalogs, and a generic match does not tell
you which one is there.

The only recorded input that shows the kind of broker is the `BrokerType` field
of a `TechnologyBroker` journal event. The game writes that event, with
`MarketID` and `ItemsUnlocked`, only when a commander unlocks something there.
A catalog seen in the game without an unlock is not recorded anywhere. None of
the following counts as evidence:

- economy or allegiance
- the generic service
- modules for sale after an unlock
- a label copied from another listing

Station dumps and EDDN `Docked` events report only the service, so the galaxy
tables never hold a kind. The API keeps a private index of the commander's own
`TechnologyBroker` events in memory, beside its other journal read models. The
[event table](JOURNAL-EVENT-SUPPORT.md) lists it as the `technology brokers`
reader.

- It is rebuilt from the processed journal and forgets everything at
  `ClearSavedGame` or `NewCommander`.
- It is bounded: 1,000 stations, and for each the newest 16 reports and 64
  unlocked items.
- Nothing from it is written to any table. A search for a kind of broker sends
  only the IDs of the verified stations to PostgreSQL, as one bound array.
  Those IDs show where the commander unlocked something. They appear in server
  logs only if the database logs statement parameters, for example with
  `log_statement` or `auto_explain` set to log them.
- A request can't give reports of its own. `broker_reports` and any other
  unknown field are refused.
- The API reads the index before it takes a galaxy connection. If the index
  isn't current, a search for a kind of broker fails with 503 and can be
  retried. With PostgreSQL journal storage that happens while the index
  catches up with newly processed lines, for example after a restart. Other
  station searches go on, and their answer says `"status": "unavailable"` in
  `technology_broker_reports`.

A station row that reports the service, or that the index names, has a
`technology_broker` object:

```json
{"type": "guardian", "status": "verified", "observed_at": "2026-05-10T00:00:00Z",
 "contradicted": false,
 "evidence": [{"type": "guardian", "source": "journal_unlock", "observed_at": "2026-05-10T00:00:00Z"}],
 "observed_unlocks": [{"item": "Int_GuardianFSDBooster_Size1", "name": "Guardian FSD Booster",
   "observed_at": "2026-05-10T00:00:00Z"}]}
```

`status` is one of these values:

- `verified`: the newest report gives `type`. No report from the same time
  disagrees.
- `unknown`: nobody has reported the kind of broker.
- `stale`: the newest report is older than `max_broker_evidence_age_hours`.
- `conflicting`: reports from the same time disagree, so `type` is null.

`contradicted` is true when an older report named the other kind. The newest
report still decides `type`, and the older one stays in `evidence`, newest
first. A strict search for the newest kind keeps such a station, so check
`contradicted` before relying on it. If the bound of 16 reports drops an older
report, `contradicted` can no longer see it, and `reports_may_be_missing` says so.

When there is a report, `technology_broker.age_hours` gives the age of the newest
observation at search time. It is absent for an unknown broker.
Use `max_broker_evidence_age_hours` to limit the age of broker reports. It
accepts nonnegative values. By default there is no age limit for those reports.
`max_age_hours` applies to station timestamps (`updated_at`, and `docked_at`
when filtering by `services`).

`observed_unlocks` lists what the commander unlocked there and when. It is kept
apart from Outfitting stock. It doesn't say what the broker offers now or what
Outfitting will sell.

`technology_broker_type` keeps only stations whose broker is `verified` as that
kind, within `radius_ly`. The condition is part of every query before the
nearest are taken, both while the map is walked and when the verified stations
are read by ID. So a nearer broker of unknown, stale or conflicting kind never
pushes a verified one out of the `limit`.

The `markets`, `trades`, `hotspots` and `materials` searches accept it in
`station` too:

- Market rows in `markets` and `hotspots.markets`, and both stations in each
  `trades` pair, get a short `technology_broker` with `type`, `status`, `observed_at`, `age_hours` when known and
  `contradicted`. They don't repeat `evidence` and `observed_unlocks`. Ask
  `stations` with the same `technology_broker_type`, and the station's `name`
  if needed, for those.
- In `materials`, each `raw_material_trader.station` comes from a station
  search and has the full object.
- These rows describe brokers only when `technology_broker_type` is given.

The answer's `technology_broker_reports` gives the coverage of the index:

- `processed_through` and `received_through`
- `transport_gap`
- `reports_may_be_missing`, after a gap, an unreadable or invalid line, or a
  station the bounds left out
- omitted counts and limits

Brokers where the commander unlocked nothing stay `unknown`. A strict search
with no rows says only that no broker is verified within the radius, not that
none exists. For those, search `services: ["technology_broker"]`, compare the
`docked_at` times, and check the catalog in the game.

### Bodies the commander has finished

`bodies` with `"hide_completed": true` leaves out bodies where the commander has
analyzed every genus that public surface scans list for the body:

```json
{"signals": [{"name": "stratum"}], "landable": true, "hide_completed": true}
```

The filter is off by default. Only a request that sets it reads the analysis index.
The analyses come from the commander's own `ScanOrganic` journal events with
`ScanType` `Analyse`. The API keeps them in a private index in memory, beside
its other journal read models. The [event table](JOURNAL-EVENT-SUPPORT.md) lists
it as the `analyzed organics` reader.

- An analysis counts on the body that the event names, by system address and
  body ID. `Log` and `Sample` don't count, so a body sampled once or twice stays
  in.
- An analysis counts whether its data was later sold or lost. Selling data, or
  dying with it, doesn't undo an analysis.
- A body is left out only when it lists at least one genus and every listed
  genus was analyzed there. A body without a reported genus, such as one with
  only a biological signal count from a scan of the whole system, always stays
  in. So does a body that lists one more genus than the commander analyzed.
- A genus nobody has reported can still be on a body that is left out. The list
  comes from other players' surface scans.
- The index forgets everything at `ClearSavedGame` or `NewCommander`. It keeps
  50,000 bodies.
- Nothing from it is written to any table. The search sends the analyzed bodies
  and genus codes to PostgreSQL as bound arrays. They show where the commander
  analyzed organisms, and appear in server logs only if the database logs
  statement parameters.
- A request can't give analyses of its own. `analyzed_genera` and any other
  unknown field are refused. The `systems` search refuses `hide_completed` in
  `bodies.like`, because only the `bodies` search reads the index.
- The condition is part of the query before the nearest or best are taken. A
  finished body never pushes another out of the `limit`.
- If the index is unavailable or behind the processed journal, the search
  fails with 503 and can be retried.

The answer's `analyzed_genera_reports` gives the coverage of the index:

- `bodies`, the number of bodies with an analysis
- `processed_through`, `received_through` and `transport_gap`
- `analyses_may_be_missing`, while received records await processing or after
  a gap, an unreadable or invalid line, an unknown genus, or a body the bound
  left out
- omitted counts and limits

When analyses may be missing, some finished bodies may still be in the rows. A
missing analysis never leaves a body out.

## Material farming

`materials` with `"farming": true` ranks bodies for farming the first material.
The dashboard's **Search → Material farming** and the MCP tool
`galaxy_materials` send the same search parameters to the same API route.
The API supplies the order and explanations. Omitting `farming` preserves the
original search and response.

```json
{"near_system": "Sol", "radius_ly": 200,
	"filter": {"materials": [{"name": "selenium"}], "farming": true}}
```

The answer keeps two kinds of evidence apart:

- `documented_farms` are places that players reported: body, latitude and
  longitude, landmark and headings where given, what to shoot, the reported
  yield, and the source with its date and game version.
  Eddington has not checked them (`verified_by_eddington: false`). A farm whose
  system the catalog doesn't know has `distance_ly: null` and is listed anyway;
  others outside `radius_ly` are left out. The list is in
  [`farming.rs`](../edd-galaxy-search/src/farming.rs) and starts with selenium
  brain-tree patches. If the time budget runs out, `farm_lookup_complete: false`
  means some reports may be missing.
- `rows` are catalog candidates: landable bodies whose public scans report the
  material. Each has `farming` with the collection `method`, `geological_sites`
  (`reported`, `unknown` or `none_reported`) and their count, `surface_percent`,
  `pool_share_percent`, `competing_materials` and `reasons`.

The default `farming_order: "rank"` ranks selenium candidates **before** the
result limit. Reported geological signals come first, followed by unknown
geology and scans with no geological signals. Within each group, higher
estimated pool shares come first, unknown shares last. Distance breaks ties.
Other materials use surface abundance until a collection method is documented.
Use `farming_order: "distance"` for the nearest bodies instead. The dashboard
shows the ages of the composition and signal scans separately.

For selenium, the [historical Selenium Finder model](https://www.reddit.com/r/EliteMiners/comments/gkye2i)
divides selenium abundance by the sum of the reported abundances of arsenic,
chromium, germanium, manganese, selenium, vanadium, zinc and zirconium.
For example, a body with 1.5% selenium and 1.5% zinc in this pool scores 50%.
One with 4% selenium, 6% zinc and 6% chromium scores 25%. Missing competitors
can inflate this estimate. With no reported competitor the estimate is unknown.
Only bodies with reported geological signals show a collection method.

[EDTools](https://www.edtools.cc/) marks its geological selenium tool obsolete
in Odyssey. Treat the share as a historical comparison of reported composition.
It cannot establish node density, current drop probability, drops per hour or
guaranteed yield. The brain-tree reports have their own coordinates and sources.

## Systems to colonize

`colonies` ranks every system within the radius that could be claimed: nobody is known to
live there, it has no known station, and an inhabited system is within 15 light-years. In
the dashboard it is **Search → Colonization**.

```json
{"near_system": "Sol", "radius_ly": 150, "filter": {
	"weights": {"supplies": 10, "room": 5, "special": 1, "location": 3},
	"must_have": ["landable_rocky"], "claim_faction": "Example Guild"}}
```

| Filter | Meaning |
| --- | --- |
| `weights` | How much each of the four scores counts, 0 to 10. 5 if left out. |
| `must_have` | *Every* one of `landable_rocky`, `landable_metal`, `earth_like`, `water_world`, `terraformable`, `life`, `pristine_rings`, `black_hole_or_neutron_star`, `full_scan` |
| `min_landable` | Least number of landable planets and moons |
| `home_system` | A home or supply system. The location then counts the distance to it, not to the start. |
| `claim_faction`, `claim_allegiance` | Who owns the station with the System Colonisation contact, within 15 light-years |
| `departure_faction`, `departure_power` | Who controls the system with that station. The contact must have been reported there. |
| `acquisition_power` | The power that must reach the system: a Fortified system within 20 light-years or a Stronghold within 30 |

### How the scores work

Each score is a sum of points, at most 100. The total is the mean of the four by their
weights. Points are only added for what somebody reported, so a scan can raise a score and
never lower it. The table is in `edd-galaxy-search/src/colony/points.rs`.

| Score | What counts | First | Each more | Most |
| --- | --- | --- | --- | --- |
| `supplies` | Landable rocky worlds | 45 | 5 | 65 |
| | One of them within 2,000 ls of the star | 10 | | 10 |
| | A landable rocky ice world | 10 | | 10 |
| | Landable high metal content or metal-rich worlds | 14 | 2 | 20 |
| | A metallic, metal-rich or rocky ring or belt | 5 | | 5 |
| `room` | Landable planets and moons | 5 | 5 | 60 |
| | Those within 5,000 ls of the star | 4 | 2 | 20 |
| | All planets and moons | 1 | 1 | 20 |
| `special` | Earth-like worlds | 40 | 10 | 60 |
| | Water worlds | 20 | 5 | 30 |
| | An ammonia world | 10 | | 10 |
| | Terraformable worlds | 5 | 2 | 15 |
| | Worlds with life | 4 | 2 | 10 |
| | Worlds with pristine rings | 5 | 5 | 15 |
| | Hotspots | 2 | 2 | 10 |
| | Black holes | 25 | 5 | 30 |
| | Neutron stars | 15 | 5 | 20 |
| `location` | Distance to the home system, or else to the start | 40 at 0 ly, 0 at 100 ly | | 40 |
| | Distance to a system with a million people and a refinery, extraction or industrial economy | 30 at 0 ly, 0 at 30 ly | | 30 |
| | Inhabited systems within 15 light-years | 2 | 2 | 10 |
| | A power that reaches the system | 20 | | 20 |

These points are a judgment, not a rule of the game. Change the weights to rank by what
matters to you. In the dashboard the presets **Self-sufficient**, **Sprawling**, **Showpiece**
and **Frontline** each set the four weights. The others fill in who owns the claim station and
which power is near, and leave the weights as they are. They are for those that the commander
[supports](STANCES.md#what-uses-it).

### What a row says

- `total`, and `scores` with the `score` of each aspect and its `reasons`: the `fact`, how
  many (`count`) or how far (`distance_ly`), and its `points`.
- `scan` with a `state`: `complete`, `partial`, `unknown_total` if nobody reported how many
  bodies there are, or `none`. A low score of a system without a complete scan says little.
  Even a complete one can lack life, hotspots and ring reserves, which other scans report.
- `bodies` with the number of stars, planets and landable ones, and of each class. `rings`
  with their class, the reserves and the hotspots. `refinery_world` is the landable rocky
  world nearest to the star.
- `port_economies`: which economies the bodies give a port, by the
  [notes of the game](COLONISATION.md#economies-by-body), and how many bodies each. How
  strong they get is player research.
- `claim_station`: the nearest station with the contact that fits the filters, its owner
  and when it was last seen (`docked_at`). Null means that nobody reported one.
- `nearest_inhabited`, `supply_hub` and `power_support` with their distance.
- `distance_ly` from the start, and `home_distance_ly` from the home system.
- `warnings`: what can mean that the system is taken after all, each with its `kind`, the
  `name` of a station and when it was last reported (`seen_at`).

| Warning | Meaning |
| --- | --- |
| `unknown_population` | Nobody reported whether people live there. |
| `unknown_station` | A station was reported there without its type. It can be a port, or a carrier that is gone. |
| `construction_site` | A construction site was there, and its claim has probably ended. |
| `colonization_beacon` | Somebody saw a colonization beacon, or the place to deploy one. It belongs to a claim, which may have ended since. |

A claim ends if its first port is not finished in four weeks. A system with a construction
site is therefore left out, unless a complete report of the system says that nobody lives
there more than five weeks after the site was last reported. Without such a report an ended
claim still hides its system.

If the time ends before the facts of the best systems are read, those rows have
`details_missing: true`. Their scores are complete.

**What no report shows.** Claims by others, permits that a system needs, free building
sites, an orbital site for the first port and what a port will produce are only visible in
the game.

**How it reads.** It walks outward like the other searches, but reads each map cell only
once. It compares inhabited systems in memory and counts the bodies of about 500 systems at
a time, nearest first. If the time is up, it says how far it got, everything that was
counted by then is in the answer, and it can [go on](#continue-a-partial-search). How far it
gets depends on how many systems are known there and how much of them is in the memory of
the server.

## Exploration pockets and influence

Under **Search → Systems**, choose a preset or fill in the fields, and submit.
Presets keep the center and radius, using 200 ly for a blank radius. They fill in whom the
commander [supports](STANCES.md#what-uses-it), or ask for the name.

- **Influence of my faction** uses `faction` on populated targets. Compare the faction's
  reported influence, active and pending states with the system controller.
  A pending expansion doesn't establish which system it will reach.
- **Systems my power can acquire** combines `min_population: 1`,
  `power_states: ["unoccupied"]` and an `acquisition_power` such as `"edmund_mahon"`.
  Check the dates of both Powerplay reports and confirm available actions
  in the current [Powerplay cycle](https://newp.io/powerplay).

Older links from Systems with `colonizable` open Colonization, which names the filters that
it doesn't have. Other links stay in Systems. The API still has all of the filters for
`systems`, for example to find pockets of first-footfall leads that can be claimed. There
`colonizable` leaves out every system with a construction site or a station of an unknown
type, because its rows have no warnings:

```json
{
	"radius_ly": 200,
	"limit": 100,
	"filter": {
		"survey": "footfall",
		"max_population": 0,
		"colonizable": true,
		"claim_faction": "Example Guild",
		"departure_faction": "Example Guild",
		"departure_power": "edmund_mahon",
		"acquisition_power": "edmund_mahon",
		"bodies": [
			{"like": {"classes": ["rocky"], "landable": true}},
			{"like": {"no_footfall": true}, "min_count": 3}
		]
	}
}
```

- `survey: "footfall"` includes partly mapped systems. The dashboard ranks
  the nearest returned matches by their total leads within 30 ly. The API
  preserves distance order. Each total includes the row itself, overlaps
  other pockets and covers only this response. Check the radius reached
  and limit before treating a small count as meaningful.
- `scanned_only` requires zero reported population, a matching count of
  classified stars and planets, at least one planet, explicit unmapped
  reports for all planets, known landability and explicit negative footfall
  reports for every landable body. `no_activity_reported` admits gaps. Both
  reject reported mapping, surface scans with genera data, organic samples
  and positive footfalls. Neither identifies how many commanders passed by.
- `survey` on each result includes classified and high metal content counts,
  planets with missing flags, the oldest claim report, landable rocky worlds
  and the nearest one's designation and arrival distance where known.
  `value_cr` sums indexed high-value estimates only. First-footfall leads
  use the 180-day reporting window even in a strict survey.
- `claim_faction` and `claim_allegiance` require the same fixed station with
  a reported System Colonisation contact. The nearest matching origin returns
  `departure.claim_station`, preferring the largest pad then the shortest
  arrival distance there. Check the [station owner](https://newp.io/colonisation)
  before claiming. That faction can differ from the system controller.
- The nearest inhabited `departure` must be **under** 15 ly away and satisfy
  both requested controlling identities. Faction or power presence alone
  is insufficient. Clear the departure power to allow a different local
  Power while retaining the faction requirement. Independent `support` checks
  [Powerplay acquisition range](https://edfieldmanual.com/wiki/PP2) from
  a Fortified system within 20 ly or Stronghold within 30 ly.
- Check claims, available orbital and surface sites, the System Colonisation
  contact and Powerplay eligibility in game. A rocky world is a lead for a
  [surface Refinery market](COLONISATION.md#economy-mixture-and-construction-supply).
  A System Architect still needs to plan for outfitting, verify local supply
  and pursue Powerplay acquisition separately.

## Gaps in the catalog

Use `catalog` to find systems without dated visits, systems without a reported
body count, or bodies that were counted but never identified. In the
dashboard, open **Search → Systems**, choose one or more
options under **Gaps in the catalog**, set the center and radius, and submit.

```json
{"near_system": "Sol", "radius_ly": 200, "filter": {"catalog": ["missing_bodies", "no_total"]}}
```

Every system is in exactly one state. `catalog` accepts any of those it lists:

| State | What the reports say | What could help |
| --- | --- | --- |
| `undated` | No report has a time at which somebody was in the system. | A honk (discovery scan) gives a date and the total |
| `no_total` | Somebody was there, and nobody reported how many bodies there are. | A honk gives the total |
| `missing_bodies` | The reported total is above the number of cataloged stars, planets and moons. | FSS scans identify bodies |
| `zero_total` | The reported total is 0, and nothing is cataloged. Every system has a star at which ships arrive, so doubt the total. | A honk can correct it |
| `inconsistent` | More stars and planets are cataloged than the reported total. | A honk can correct it |
| `count_matches` | The total equals the number of cataloged stars and planets. | See `lacking_detail` |

The [exploration potential](EXPLORATION-POTENTIAL.md#what-counts-as-a-star-without-a-scan) on the galaxy map shows the
systems with `reported_total` null and `cataloged` 0. Those are the `undated` and `no_total` ones without a known star or planet.

Mapping is a separate opportunity, whatever the state. A gap doesn't mean that
nobody has been there: people explore without sending reports. So neither an
undated system nor a missing body promises a discovery.

With the filter, each result has `catalog`:

- `state` and `reported_total`, the same number as `body_count`. The game counts
  stars, planets and moons in it. Belt clusters, rings and barycenters are not
  bodies here and never close a gap.
- `cataloged`, split into `stars` and `planets` with moons. A body counts once per
  body ID, also if it is known only because something orbits it.
- `gap` is `reported_total` less `cataloged`. It is null in every state but
  `missing_bodies`. A total of 37 with six known stars and planets has a gap of 31.
- `lacking_detail` counts cataloged bodies without a class or a complete scan.
  They are known, so they are not part of the gap.
- `unknown_kind` counts records with signals of which nobody said whether they are
  a star or a planet. They are not in `cataloged`, but can be bodies of the gap.
  `no_record_at_least` is how much of the gap is left if they all are.
- `route_only` is true if nothing but plotted routes names the system. An undated
  system can also have a carrier that was reported there and may have moved. Then
  it is false.
- `newest_scan_at` and `oldest_scan_at` are about the cataloged stars and planets.
  `updated_at` of the result says when the system was last seen. **The total has
  no time of its own**, so it can be older than `updated_at`.
- `unmapped`, `footfalls` and `oldest_claim_at` say the same as in `survey`:
  planets that a scan reported as unmapped, and landable bodies without footfall
  in a scan of the last 180 days. `footfalls` is null in an inhabited system.

`catalog` works with every other filter. `survey` additionally requires a
classified planet and no known population, so leave it out to find systems with
only a star, or with nothing known. An undated system never matches
`min_age_hours` or `max_age_hours`.

Read `search_complete` before concluding that an area has no gaps. If it is
false, nothing is known beyond `searched_radius_ly`. The numbers of each result
are always whole, because one statement reads all bodies of its system.

This compares what everybody has reported. What the commander has scanned in the
current system is private, and has [its own answer](SYSTEM-SURVEY.md).

## What to know about some answers

- **Landing pads.** `largest_pad`, which `min_pad` compares, comes from the
  reported `pads`. If nobody reported them, it is the pad that every station of
  the type has, and the numbers in `pads` are null. Types without such a pad,
  like settlements, then have no `largest_pad`.
- **Carriers** count only with `include_carriers`, or if `types` or `name` asks
  for them. A station of an unknown type is a carrier if it reports who may dock.
- **Markets** count only in the system where they were reported. After a carrier
  or megaship has moved, its market is left out until somebody reports it there.
- **On-foot materials** are what the bar of a fleet carrier trades. Its list comes
  without the place of the carrier. `materials_at` says when somebody saw the
  list, and `placed_at` when the carrier was last seen in the system of the row.
- **`min_quantity`** is 1 if left out. With 0 the search of markets also finds stations that
  trade the commodity but have nothing left to sell, or need no more of it.
- **Clocks.** `docked_at` belongs to services, pads and everything else that only
  a visit tells, `market_at`, `modules_at` and `ships_at` to what is for sale.
  `updated_at` is the newest report of any kind, also from a distance.
  `max_age_hours` goes by `updated_at`, and by the clocks of the services, modules
  and ships that the search asks for.
- **Clocks of a body.** `scanned_at` belongs to the scan, `signals_at` to the signals on the surface and
  `genera_at` to the genera. Each entry of `rings` has a `signals_at` of its own for its hotspots.
- **Material traders.** No source says what a trader exchanges. The search goes
  by the economy of the station.
- **Names of systems.** If at most 1,000 systems have a name that starts with
  `name_prefix`, in any letter case, all of them are found however far away. With
  more, the search goes outwards from the point like any other.
- **Ages of systems.** `max_age_hours` finds systems from which somebody reported
  something within so many hours, and `min_age_hours` those from which nobody has
  for so long. A system known only from plotted routes matches neither.
- **Star classes** have no number, so `K` finds K0 to K9. Giants and white dwarfs
  have classes of their own, such as `K_giant` and `DA`.
- **Colonizable** means uninhabited, without a station, and within 15 light-years
  of an inhabited system. A claim by somebody else may not be reported yet.
- **Signal sources** have the time when somebody last saw them. An old one may be
  gone.
- **No footfall** (`no_footfall`) is what a scan of the last 180 days said, and
  not a promise. The search leaves out a body once any scan has reported a
  footfall or anybody has sampled an organism on it, and all bodies in inhabited
  systems, because the game doesn't report footfall reliably there. A system whose
  population nobody reported counts as uninhabited.
- **Value** (`value_cr`) is an estimate for scanning and mapping a body that
  others have already discovered and mapped, without the bonus for using few
  probes. Only bodies worth more than 300,000 credits have one, so `min_value_cr: 0`
  finds all of them, and `order: "value"` leaves the others out.
- **Biology.** `signals` with `biological` finds bodies with biological signals or
  a reported genus. The name of a genus finds only bodies where a surface scan
  reported it. With `include_unconfirmed` it also finds bodies with biological
  signals whose genera nobody has reported, which may not have it. In the answer
  a genus has no `count`, and `genera_at` says when the genera were reported,
  which can be long before `signals_at`. `hide_completed` leaves out bodies
  that the commander has finished; see
  [bodies the commander has finished](#bodies-the-commander-has-finished).
- **`max_age_hours`** of `bodies` is about what the search asks for: the report of
  no footfall with `no_footfall`, the signals with `signals`, and otherwise the
  scan.
- **Trade pairs** compare the nearest 1500 markets. With a large radius, set
  `station` filters so that the markets far away count too.

## Systems by name or area

`GET /v1/galaxy/systems` is the directory behind the search field and the map of
the dashboard. It takes one of two questions, and `limit` up to 50:

- `?q=wregoe aa` finds systems whose names start with a text, in any letter case.
  They are in the order of their names.
- `?x0=&z0=&x1=&z1=` finds systems in an area of the map at any height, with
  `x0 < x1` and `z0 < z1`. Its edges belong to it. The first is the one nearest to
  the center of the area on the plane of the galaxy.

```json
{"systems": [{"address": "10477373803", "name": "Sol", "position_ly": [0, 0, 0],
	"updated_at": "2026-01-02T00:00:00+00:00"}], "search_complete": true}
```

With `search_complete: false` more systems match than the limit, or the search took
longer than a second. If more match than the limit, these can be any of them, and
more of the name or a smaller area gives the others.

The game generates most names from the address, and those are
[not stored](design/GALAXY-STORAGE.md). The search reads stored names from an index.
For the others the start of a name says which sectors or regions it can be in, and
when it goes on, in which cubes. It first looks up the lowest system numbers of
those cubes, and then reads that part of the map. Names in regions such as
`Col 285 Sector` need the index `system_region` of migration 0077, which
`eddington galaxy-store install` builds beside running work. Until then, a search for the
name of a region can end without them.

## Stations and bodies by name

`POST /v1/dashboard/search/galaxy/names` is behind the
[search bar](../apps/edd-ui/README.md#search-bar) of the dashboard. It is not an MCP tool, and
`/v1/galaxy/search/` does not have it.

```json
{"prefix": "jameson", "limit": 5}
```

`prefix` is the start of a name in any letter case, from 2 characters to 256 bytes, and
`limit` is 1 to 20 of each kind, or 8 if left out. The answer has `stations`, with their `id`,
`name`, `type`, `system` and `updated_at`, and `bodies`, with their `body_id`, `class`, `name` and
`system`, both in the order of their names. A carrier's name is its call sign.

Bodies are found by a name of their own, and by their designation after the full name of
their system, as in `Sol 3 a`. The lookup reads only indexes, takes no center, and has a second.
`search_complete: false` means that more match, or that the time was up. A body of the request
has at most 1024 bytes. The route has two request slots of its own, so that typing
does not keep a search from running. It answers with public facts only, and needs the same
credential as the other searches.

## One system, or many

`read-systems` takes up to 100 names or addresses. An entry of the answer is null if
nobody reported the system. With `bodies` or `stations`, each system has the first 40
of them, and `known_bodies` and `known_stations` say how many there are. Ask again
with `offset` for the next ones, or with a higher `limit`.

```json
{"systems": ["Sol"], "bodies": true, "stations": true, "offset": 40}
```

Two systems can have one name. The answer is then the one with more inhabitants, and
`same_name` lists the others with their addresses.

`GET /v1/galaxy/system/{address}` gives the same facts about one system with its
bodies and stations, up to 1000 of each, and 404 `system_not_found` if nobody reported
it. It is behind the system page of the dashboard and takes the same credential as the
directory. `body_count` is how many stars, planets and moons the game counts. `bodies`
also has barycenters, whose `kind` says so.

Bodies have their orbits: `parent_id`, the elements, and either `mean_anomaly_at` or
`mean_anomaly_by` for the time at which they were at that place.
[Orbits of a system](design/GALAXY-ORBITS.md) says what the numbers mean and how to get
a position from them.

Each faction has its `allegiance` and `government`, and those are null until somebody
reports them.

### Influence over time

`history` with a `system` returns the changes of influence of each faction for the last
`days`, and the value before them. Only changes are stored, so a value holds until the next
one, and a faction that has not changed has none. An `influence_percent` of 0 means that the
faction left.

- `influence_since` is the first change stored for any faction of the system, whatever
  `days` is. Nothing is known about earlier times. It is null if none was stored.
- `factions_at` is when somebody last reported the factions. After that the last value is
  an assumption.

`POST /v1/galaxy/systems:batch` gives a few facts about up to 256 systems, for
example to annotate a route:

```json
{"addresses": ["10477373803", "1"], "include": ["body_signals", "high_value_bodies"]}
```

`systems` has one entry for each address, in the order of the request, with `status`
`found` or `unknown`. A found one has `name`, `position_ly`, `star_class`,
`body_count`, `updated_at` and `stations`. A fact that nobody reported is left out.
`include` adds two lists, which are empty if nothing is known:

- `body_signals`: the bodies with signals or genera. Those in a ring have its number
  as `ring`.
- `high_value_bodies`: the bodies that are worth a detour to scan and map, the most
  valuable first, with `value_cr`.

Everything in an answer is from one moment. A request has at most 8 KiB and no
address twice. If the answer would be larger than 1 MiB, the status is 422: ask for
fewer systems.

## Errors

| Status | `error` | Meaning |
| --- | --- | --- |
| 400 | `refused` | `detail` says what is wrong with the request |
| 409 | `center_unavailable` | There is no confirmed place of the commander |
| 410 | `search_continuation_gone` | The token was used, has expired, belongs to another caller, or is not one. Start the search again |
| 409 | `search_continuation_stale` | The data changed since the search began. Start it again |
| 409 | `search_continuation_running` | Another request goes on with this search right now |
| 409 | `search_continuation_other_commander` | The search was for another commander |
| 409 | `search_continuation_work_limit` | The search had all the requests that one may take |
| 400 | `invalid_deep_search`, `deep_search_unsupported` | The request can't be read or is too long, or this search can't go on in the background |
| 403 | `owner_unverified`, `admin_required` | Searches in the background need the session of an administrator |
| 404 | `deep_search_not_found`, `deep_searches_disabled` | There is no such search of this account, or the server has none at all |
| 409 | `deep_search_storage_full` | Delete an earlier search first |
| 409 | `deep_search_cannot_resume` | It is too late, or the search ended for good. Run it again |
| 429 | `deep_search_queue_full` | Five searches wait already |
| 503 | `deep_searches_unavailable` | The files could not be written |
| 400 | `invalid_system_query`, `invalid_system_limit` | The directory takes either `q` or all four edges of an area, and a limit above 0 |
| 400 | `invalid_galaxy_batch` | The batch has no address, too many, or one that is not a number |
| 404 | `system_not_found` | Nobody reported the system |
| 422 | `galaxy_batch_response_too_large` | Ask for fewer systems or lists |
| 503 | `galaxy_directory_unavailable` | The directory, the system or the batch could not be read |
| 503 | `typed_galaxy_unavailable` | No galaxy database is configured, the schema is missing, or its indexes are not built yet |
| 503 | `galaxy_query_timeout`, `galaxy_query_busy` | Try a smaller search, or again later |

### Library search errors

Every search of the Rust library that can refuse a request returns
`SearchError`. Match `SearchError::Refused(Refused(detail))` to guide the caller
toward a valid request, or `SearchError::Execution(cause)` to diagnose or retry
a failed operation. The execution cause retains contextual errors and
the database error chain. The HTTP adapter maps those to safe status
codes, without returning the diagnostic text to the requester. A search
that simply runs out of its budget still returns a successful answer
with incomplete coverage, not a terminal error. Checks that read nothing, such
as `Near::new`, return `Refused` itself, and a function that returns another
error never refuses.

Don't look for `Refused` in an `anyhow::Error`: a plain `?` puts the whole
`SearchError` there. `SearchError::from` finds a refusal in one again.

## A login of its own

The API needs a role that can read the schema:

```sql
GRANT USAGE ON SCHEMA galaxy TO galaxy_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO galaxy_reader;
```

They cover the tables that exist at the time, so repeat them after a migration
that adds one. The schema's own migrations grant the same to the bound
`public_reader`, and `edd_galaxy::grant_reader` to any role that it is given.

The dashboard's storage page needs no more than a login. Its maintenance needs the
owner of the tables.
