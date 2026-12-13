# Route and exploration tools: designs for #201, #202 and #200

Status: proposal, December 13, 2026. These designs choose first versions for
[#201](https://github.com/rye/edda/issues/201),
[#202](https://github.com/rye/edda/issues/202) and
[#200](https://github.com/rye/edda/issues/200). Everything under "First version"
is a proposal until the maintainer accepts it. Nothing here is implemented.

## Shared ground

**On main.** Plotted route history (#194): `GET /v1/commander/routes`,
`GET /v1/commander/routes/current` (pages of at most 64 waypoints) and MCP
`get_current_route`. A route is identified by `route_id` =
`<file timestamp>:<NavRoute.json SHA-256>`. Each waypoint has `star_system`,
`system_address` (decimal string), `star_pos` and `star_class`. The current
route's status is `active`, `cleared`, `unobserved` or `never_captured`; an
ended route has `end_reason` `replotted` or `cleared`. Also on main:
`POST /v1/galaxy/systems:batch` (#196), which takes 1–256 addresses and returns
stations with `landingPads`, `padInferredFromType`, `services` and
`distanceToArrival` (#190), plus `include` facets that report `unavailable`
until their tables exist. The body-value estimator (#192) is the crate
`edda-exploration-scoring::body_value`. The `GET /v1/commander/body-scans`
index records which `(system_address, body_id)` pairs had a `Scan`.

**Not reduced today.** The commander reducer tracks position (`Location`,
`FSDJump`, `CarrierJump`), materials and body context. It classifies
`FSDTarget`, `FuelScoop`, `Loadout`, `Died`, `Resurrect`, `RefuelAll`,
`ReservoirReplenished` and `MultiSellExplorationData` as known but ignores
them. `SellExplorationData` and `SellOrganicData` are not on that list, so they
take the unsupported-event path, which invalidates material inventory
completeness. Nothing reads fuel from `Status.json`.

**Proposed pattern for private derived state.** Add bounded in-memory journal
indexes next to the route signals and scan set in
`edda-ingest-api/src/journal_indexes.rs`. Rebuild them from the verified
processed prefix and report the same coverage fields (`processed_through`,
`received_through`, `transport_gap`, a truncation flag). Derived state then
needs no new storage and survives an archive rebuild without extra work. Only
user-authored input (the #200 target list) needs storage.

**Game facts assumed** (EDCD journal docs, plus community knowledge where
marked):

- `NavRoute.json` lists the starting system as waypoint 0, so a route of
  N waypoints has N − 1 jumps (community knowledge; test it with a fixture).
- A main star is fuel-scoopable when its class is O, B, A, F, G, K or M,
  including the giant variants (`K_OrangeGiant`, `M_RedGiant` and so on).
  Neutron stars (`N`) and white dwarfs (`D`, `DA`, `DAB`, `DB`, `DC`, `DQ`
  and the other `D*` codes) are boost stars and are not scoopable. Brown
  dwarfs (`L`, `T`, `Y`), T Tauri, Herbig Ae/Be, Wolf-Rayet, carbon stars and
  black holes are not scoopable. Any other code is `unknown`.
- Supercharging at a neutron star multiplies the next jump's range by 4, and at
  a white dwarf by 1.5; `JetConeBoost.BoostValue` reports the factor. The
  in-game plotter does not plan around boosts. External neutron plotters do,
  but the commander then plots each segment in game, so `NavRoute.json` holds
  one segment at a time.
- `FSDJump` carries `JumpDist`, `FuelUsed`, `FuelLevel` and `BoostUsed`.
  `Loadout.FuelCapacity.Main` is the main tank size. `Loadout` does not carry
  the FSD's optimal mass or maximum fuel per jump, so fuel per jump can't be
  computed from the formula without a module table; these designs use observed
  `FuelUsed` instead. `Status.json` `Fuel.FuelMain` is in tons; its Low Fuel
  flag means below 25%.
- Exploration and exobiology data are lost when the commander dies before
  selling. `SellExplorationData.Systems` and
  `MultiSellExplorationData.Discovered[].SystemName` name systems, with no
  `SystemAddress` and no body list. Sales happen per system.
- `Scan.WasDiscovered` and `WasMapped` are the only discovery evidence. Public
  data has none (#193), so public estimates assume no first-discovery or
  first-mapped bonus.

**Boundary shared by all three.** Edda reads the commander's plotted route and
never adds, removes or reorders waypoints, inserts refuel stops or plans
jumps ([README](../../README.md)). Each tool flags and annotates; the commander
re-plots in game.

---

## #201: Split the plotted route into sub-legs and annotate each stop

### Gameplay loop

On a long galaxy-map route (often 100–300 jumps), the commander wants to know
before committing: where to stop for the night, where the last scoop is before
a run of non-scoopable stars, which hops have a neutron or white dwarf boost,
which systems have a large-pad station with repair, refuel or Universal
Cartographics, and which hops hold known high-value or biological bodies.
Questions it answers:

- "Break this route into chunks of about 20 jumps, ending each where I can scoop."
- "Which stops in the next 30 jumps have a station I can repair at with a large pad?"
- "Are there known high-value bodies on the route that I haven't scanned?"

### First version (proposal)

- **HTTP:** `GET /v1/commander/routes/current/annotations?offset=&limit=&leg_jumps=&split=`,
  served by the ingest API, which already holds the route read model and the
  galaxy pool. This aligns with #194's path rather than the issue's
  `/route/annotations`.
- **MCP:** `annotate_route` with the same arguments, through the existing
  authenticated HTTP bridge.
- **Arguments:** `leg_jumps` 1–500, default 20. `split` is `none` (default) or
  `scoop`. `limit` is 1–64 hops per page (default 32), matching the
  current-route page bound. The issue's 256 risks the batch read's 1 MiB
  response cap once stations and both facets are included.

**Sub-legs are computed over the whole route from the route file alone, with no
galaxy reads.** A leg runs from hop `a` to hop `b` (inclusive; hop 0 is the
start). Each leg ends after `leg_jumps` jumps or at the final hop. With
`split=scoop`, a leg that would end on or inside a run of at least 3 consecutive
non-scoopable or unknown hops ends instead at the last scoopable hop before that
run, provided that leaves at least one jump in the leg. Each leg reports
`index`, `first_hop`, `last_hop`, `jumps`, `straight_line_ly` and
`ends_at_scoopable`. Legs are returned in full (a few hundred rows at most) on
every page, so the dashboard can draw them without paging.

**Per hop on the requested page:**

| Field | Source |
| --- | --- |
| `hop`, `star_system`, `system_address`, `star_class` | route file |
| `scoopable`, `neutron`, `white_dwarf` (`true`/`false`/`unknown`) | `star_class` table above |
| `leg` | computed |
| `known_to_store`, `stations[]` (name, type, `landingPads` or `padInferredFromType`, `services`, `distanceToArrival`, `observed_at`) | one `systems:batch` call for the page |
| `high_value_bodies[]`, `body_signals[]` | batch `include` facets; `facets` reports `available`/`unavailable` |
| `visited_before`, `bodies_scanned` | new private index (below) |
| `is_current` | latest confirmed position |

The response carries `route_id`, `status`, `waypoint_count`, `current_hop`
(null when the confirmed system is not on the route), `coverage: "partial"`,
the batch `observed_at` per system and the private index coverage. A cleared,
unobserved or never-captured route returns HTTP 409 with code
`no_active_route` and the route status, with no legs.

**Computed versus stored.** Everything is computed per request. New private
index: a set of visited system addresses from `Location`, `FSDJump` and
`CarrierJump`, plus per-system counts from the existing scan set. Both are
bounded like the scan index (1,000,000 keys) with a truncation flag.

**Not in the first version:** splitting at stations with given services (it
needs station reads for the whole route, up to several batch calls per request;
see the open questions), user-named route dividers (they need stored input),
and the relationship with `find_route_neutron_stars`, which keeps covering
non-main neutron stars from the material catalog.

### Prerequisites

- Ready on main: #194, #196, #190.
- Facets: #191 (PR #234, in review) fills `body_signals`; #193 (not started)
  fills `high_value_bodies`. Until they ship, the response reports those facets
  as `unavailable`, never as empty.
- No new issue is needed for the visited-system index; it is part of this work.

### Acceptance criteria

- Unit: a synthetic 61-waypoint route (60 jumps) with `leg_jumps=20` gives legs
  0–20, 20–40 and 40–60. With `split=scoop` and a non-scoopable run at hops
  18–21, the first leg ends at hop 17. Waypoint order and count are unchanged
  in every case.
- Unit: the class table maps `K`, `M_RedGiant`, `A_BlueWhiteSuperGiant` to
  scoopable; `N` to neutron; `DA`, `DBV` to white dwarf; `TTS`, `L`, `H` to not
  scoopable; an unrecognized code to `unknown`.
- IsolatedPostgres: a page of hops where one system is absent from the store
  reports `known_to_store: false` with no `stations` field, distinct from a
  known system with `stations: []`. Station pads, services and `observed_at`
  come back from fixtures. Facets without tables report `unavailable`.
- Private fixture journal: a previously visited hop reports
  `visited_before: true`; a transport gap turns unvisited hops to `unknown`.
- Paging: default 32, maximum 64, `next_offset` as in #194. A cleared route
  returns `no_active_route`.
- Real data (manual): annotate one real plotted route and spot-check a station's
  pads and services against the game. Not required for merge.

### Open questions

1. Default `leg_jumps` (20 proposed) and minimum non-scoopable run length for
   `split=scoop` (3 proposed).
2. Should a later version split at stations with chosen services and pad size,
   at the cost of up to `ceil(waypoints / 256)` batch reads per request?
3. Are user-named dividers wanted? They would need stored input, like the #200
   target list.

---

## #202: Track progress and fuel risk along the plotted route

### Gameplay loop

Mid-route, the commander wants to know how far along they are, when they will
arrive at the current pace, and whether a run of non-scoopable stars ahead
could leave them stranded. Running dry means calling the Fuel Rats or
self-destructing and losing unsold data. Questions:

- "How many jumps are left, and when will I arrive at this pace?"
- "Is there a stretch ahead where I'll run out of fuel if I don't scoop first?"
- "Did I leave the route?"

### First version (proposal)

- **HTTP:** `GET /v1/commander/routes/current/progress`.
- **MCP:** `get_route_progress`. No arguments beyond an optional `reserve_t`
  (tons, default open).

**New private index (bounded, rebuilt from the prefix):** the last 1,024
`FSDJump`/`CarrierJump`/`Location` records (sequence, timestamp, address,
`JumpDist`, `FuelUsed`, `FuelLevel`, `BoostUsed`); the latest `FSDTarget`
(`RemainingJumpsInRoute`); the latest `Loadout.FuelCapacity`; and the latest
fuel observations from `FuelScoop.Total`, `ReservoirReplenished.FuelMain` and
`RefuelAll`/`RefuelPartial`. `Status.json` `Fuel.FuelMain` comes from the
latest companion snapshot with its own `timestamp`.

**Progress.** Take the current route from #194. Walk `FSDJump` records after the
route's `plotted_at` in sequence order. Advance `current_hop` to the first
waypoint after the previous hop whose address matches. A jump to an address not
on the route at or after `current_hop` sets `state: "off_route"` and keeps
`last_on_route_hop`. A later jump back onto the route resumes progress. A
`CarrierJump` changes position without counting as a jump. Report
`jumps_done = current_hop`, `jumps_remaining = waypoint_count − 1 − current_hop`,
`state` (`on_route`, `off_route` or `arrived`) and `route_id`. When
`FSDTarget.RemainingJumpsInRoute` is newer than the last jump, report it beside
the computed value and set `remaining_mismatch` if they differ; never
overwrite. A re-plot produces a new `route_id`, and progress restarts on it.

**Pace.** Use intervals between consecutive on-route jumps in this route,
excluding gaps over 15 minutes (session breaks; proposal). With at least 5
intervals, report the median interval and
`eta = now + jumps_remaining × median`; otherwise `pace: "insufficient_data"`
with no ETA.

**Fuel risk.**

- `fuel_now`: the newest of the fuel observations above, with its source event
  and time.
- `fuel_per_jump`: the median and maximum `FuelUsed` over the last 20 jumps of
  this ship. Reset on `Loadout` for a different `ShipID`.
- `capacity`: `Loadout.FuelCapacity.Main`.
- For each run of consecutive hops ahead whose star is not scoopable (unknown
  counts as not scoopable), starting from the current hop: projected fuel at the
  end of the run = fuel at the run's start − run jumps × max `FuelUsed`. Fuel at
  the run's start is `fuel_now` for the first run. For later runs, assume a full
  scoop at the preceding scoopable hop (capacity); show this assumption in the
  response as `assumes_full_scoop_before: true`.
- Flag a run as `at_risk` when the projected fuel falls below the reserve.

The first run uses real fuel, so it is the one that matters most; later runs
show whether the route has a stretch longer than a full tank allows. Without
enough data (no `Loadout`, fewer than 3 jumps or no fuel observation), report
`fuel_risk: "insufficient_data"` and name what is missing.

**Computed versus stored.** All computed. No new storage, and no writes.

### Prerequisites

- Ready on main: #194.
- Reuses the #201 class table; whichever ships first owns it in a shared module.
- The `Status.json` snapshot is captured (latest only); no new collector work.
- No new issue needed.

### Acceptance criteria

- A synthetic route of 11 waypoints and a journal of 4 on-route `FSDJump`s give
  `current_hop` 4 after the fourth jump. A jump to an off-route address gives
  `off_route` with `last_on_route_hop` 4; jumping back to waypoint 5 resumes.
- A re-plot fixture switches `route_id` and restarts progress at hop 0.
- `FSDTarget.RemainingJumpsInRoute` disagreeing with the computed count sets
  `remaining_mismatch` without changing `jumps_remaining`.
- With 4 intervals there is no ETA; with 5 the ETA uses the median. A 2-hour
  gap is excluded.
- A route with 6 consecutive non-scoopable hops ahead, `fuel_now` 8 t, max
  `FuelUsed` 1.5 t and a 1 t reserve flags exactly that run. Making the fourth
  hop of the run scoopable splits it into runs of 3 and 2, and neither is
  flagged.
- A `CarrierJump` does not count as a jump or a pace interval.
- Every reported value cites its source event time; a transport gap is reported
  in `coverage`.

### Open questions

1. Default reserve: 1 t, 25% of capacity (the game's Low Fuel flag) or the
   maximum `FuelUsed` (one spare jump)?
2. Should the dashboard or narration cue an `at_risk` run (like #33's cue)?
   The first version is read-only.
3. Gap threshold for pace (15 minutes proposed).

---

## #200: Track high-value scan targets against scans and sales

### Gameplay loop

Road-to-riches exploration: find known high-value bodies (Earth-like, water and
ammonia worlds, terraformable high-metal-content worlds) near the commander,
fly to them, scan and map them with the DSS, then sell at Universal
Cartographics before dying. Commanders track which targets are done by hand.
Questions:

- "Which bodies worth more than 1 million credits mapped are within 500 ly of me,
  and which have I already scanned or sold?"
- "Of my target list, what's left to map, and what's mapped but unsold?"
- "Did I lose anything when I died?"

Public estimates assume no first-discovery or first-mapped bonus (#193), so they
err low. After a scan, the commander's own `WasDiscovered`/`WasMapped`
re-estimate the body with #192's formula, including the first-discovery ×2.6
and first-mapped multipliers. Efficiency (DSS within the probe target) adds
×1.25.

### First version (proposal)

The first version is in two steps, because Find depends on #193 and Track
depends on #199.

**Track (first).**

- MCP: `track_scan_targets` with `action` `add`, `remove` or `list`. `add` takes
  `system_address` and `body_id`, plus an optional `note` of 256 characters or
  fewer. HTTP: `GET`, `POST` and `DELETE` `/v1/commander/scan-targets`.
- **Stored:** only user input: address, body ID, `added_at`, note, and the
  estimate and source time at add time, when known. Keep at most 256 targets.
  Storage is an open question: a bounded document beside route history,
  preserved in quiesced backups like #194, or a private SQL table.
- **Computed on read:** each target's status, derived from the journal over the
  whole history (not only since `added_at`), so a body scanned before it was
  added shows as scanned. Per-body state machine, in sequence order:
  - `pending`: no evidence.
  - `system_visited`: a `Location`, `FSDJump` or `CarrierJump` reached the
    address.
  - `scanned`: a `Scan` with matching IDs and `ScanType` `Detailed` or
    `AutoScan`. Nav-beacon scans are excluded.
  - `mapped`: `SAAScanComplete` with matching IDs. Report `ProbesUsed`
    against `EfficiencyTarget`.
  - `sold`: a sale naming the system after the scan. Names map to addresses
    through the commander's own `FSDJump`/`Location` (`StarSystem`,
    `SystemAddress`). A name that maps to no address, or to more than one,
    leaves the target at its last state with `sale_match: "ambiguous"`.
  - `lost`: `Died` after the scan and before a sale. A later scan restarts at
    `scanned`.

  Each target also reports `was_discovered`, `was_mapped`, the re-estimate from
  the commander's own scan (#192) and the source time of each transition. Rows
  are ordered by the user's add order or by estimate, never into a tour.
- **New private index:** per tracked or recently scanned body, the transition
  events; a bounded system name-to-address map from travel events; and sale and
  death events. #199's unsold-data ledger needs the same sale and death
  reduction, so build it once there. Track then reads #199's per-system sold and
  lost state and adds the per-body target join.

**Find (after #193).**

- MCP: `find_high_value_bodies`. HTTP: `POST /v1/galaxy/find-high-value-bodies`.
- Input: `center` or the commander's position, `radius_ly` (proposal maximum:
  1,000), `min_value` (mapped estimate), `order` (`value` or `distance`) and
  `limit` (1–100).
- Each row has the system and body, straight-line distance, `sub_type`,
  `terraform_state`, `distance_to_arrival_ls`, `est_value_unmapped`,
  `est_value_mapped`, `observed_at`, `source` and the commander status above,
  and whether it is already a target.
- Same timeout and response cap as `find_commodity`, and `coverage: "partial"`.

**Not in the first version:** exobiology targets. `SellOrganicData` lists
species without a body or system, so a species sale can't be matched to a body.
Also deferred: target expiry, and any tour or jump ordering.

### Prerequisites

- **#199** (open): sale and death reduction (`SellExplorationData`,
  `MultiSellExplorationData`, `SellOrganicData`, `Died`) and the per-system
  unsold ledger. Track needs its exploration half. Two small additions belong
  in #199 if the maintainer agrees: classify `SellExplorationData` and
  `SellOrganicData` as material-neutral, so they stop invalidating inventory,
  and record the system name-to-address map. They don't need a new issue.
- **#193** (not started): the `edda_galaxy.body_value` table for Find. It needs
  a text or numeric `system_address` column with an index led by it (per #196).
- **#192** (estimator merged; manual payout calibration still open):
  re-estimates from the commander's scans.
- **Write authorization (possible new issue):** reader credentials are
  read-only today ([reader scope](../READER-SCOPE.md)), and #42's objective
  writes live in the event bridge, not the ingest API. Adding and removing
  targets needs a scope decision before implementation (open question 2).

### Acceptance criteria

- Track, synthetic journal: target A is added, then its system visited, scanned,
  mapped and sold in a `MultiSellExplorationData` naming its system: statuses
  step `pending → system_visited → scanned → mapped → sold`, each with its event
  time. Target B is scanned, then `Died` before a sale: `lost`. Target B is then
  scanned again: `scanned`.
- A sale naming a system that appears under two addresses in the commander's
  history leaves the target `mapped` with `sale_match: "ambiguous"`.
- A body scanned before it was added reports `scanned` on add.
- The target list survives an API restart, and derived statuses are identical
  after a rebuild from the archive. Targets survive a quiesced backup and
  restore.
- Adding a 257th target is refused; adding a duplicate is idempotent; removing
  an absent target succeeds without error.
- Find (with #193): IsolatedPostgres fixtures within the radius come back above
  `min_value`, ordered by value or distance, with the commander's status from a
  synthetic journal. No response includes a route, jump count or tour order.
- Real data (manual, not a merge gate): one real UC sale reconciles a target's
  re-estimate against the sale's `BaseValue + Bonus`, as #192 still requires.

### Open questions

1. Where targets live: a bounded private document preserved in backups (as
   #194 does for route history), or a private SQL table. Do targets expire?
2. Which credential may add and remove targets: the reader token, a new narrow
   commander-write scope, or only the local MCP bridge?
3. Should Track wait for #199, or ship its own sale and death reduction first
   and let #199 adopt it?
4. Does a death on foot or in an SRV lose ship-held exploration data the same
   way as a ship death? The first version treats every `Died` as losing all
   unsold data.
