# Follow an expedition

An expedition is a trip that follows your journal. It shows where to go next, keeps the trail of where you
really went, and says what you found there and what it is worth. Its aim can change on the way.

## Use it

1. Press the flag in the toolbar of the galaxy map, or **Commander → Travel → Expedition**. Both open the
   **Expedition** panel. `/explorer?trip=open` does the same on a second screen or a phone.
2. Choose an aim to start from where you are, without any stop. Or plan a [Grand Tour](GRAND-TOUR.md) or a
   [survey](EXPEDITION-PLANNER.md), and start that. One expedition can be active at a time.
3. Fly. The panel and the map follow the journal by themselves while the collector runs. The next stop is on
   top, with its name to copy, what to do there and what comes after it.
4. **Change aim** begins a new leg where you are. **Add a stop** takes the system that is selected on the
   map, as the next stop or the last one. **Skip** leaves a stop out, and you can take that back.
5. **Back the way I came** makes the trail in reverse your stops: up to 64 systems, each once. Detours that you
   flew out and back are left out. On a longer trail, press it again at the last of them to go on toward the start.
6. Press **Finish**. **Resume** goes on later, and what you did in between does not count.

An active expedition shows on the map, folded to its next stop, whenever you open the galaxy explorer. Earlier
ones are at the end of the panel, with their trails.

## Aims and legs

| Aim | For |
| --- | --- |
| Payday | Out and back for credits |
| First Light | Unscanned systems and ground that nobody walked on |
| Scenic Route | On the way somewhere, with detours |
| Survey | Gaps in the public records, stop by stop |
| Free flight | No goal, just the trail |

The aim is a name for what you want. It changes no rule of what counts.

A new aim ends the leg and begins the next. All that you did stays: the stops that you reached with their
comparison, and the trail. Stops that are left are marked **left out**, unless you keep them for the new aim. A
plan that you make on the way becomes the next leg.

Up to 64 stops can lie ahead of you, those for fuel included. If that is full, skip some, or change the aim without
keeping them. Done and skipped stops take none of that room, so a long trip can always go on, for up to 256 legs.

A trip keeps the details of 192 stops. If a new one needs room, the oldest go, and are only counted: first those that
were left out, then those that are done or skipped. The trail keeps all systems.

## The trail

The trail has every system that you were in, in order and with its time. It comes only from the journal, never from the
plan. Each has what you did there: the honk, bodies scanned and mapped, bodies you walked on, and samples.

On the map it is a bright line, brighter where it is recent. The plan is a broken white one. The trail is broken
where the journal has no jump, such as for a carrier. A gold dot had 1 million credits or more, a sample, or ground
without footprints. A press on a dot, or on a name in the list, opens the system.

- A body, a map, a landing and a sample count once in a trip, where they first happened.
- Values are the estimates of [unsold data](UNSOLD-DATA.md), so they are usually too low. A species that you never sold has none.
- What you had before the trip adds nothing. Neither does a scan that you repeat because you lost the first one. If you
  map a body that you scanned before the trip, the map adds what it is worth on top of the scan.
- Jumps in a taxi or in the ship of another player are on the trail, but not among your jumps.
- **Sold on the way** is what the game paid for data after the start. Only your newest 256 sales are kept, so on a trip with
  more it says "at least".
- Value per hour counts the time between loading the game and leaving it, and needs 10 minutes of it.
- **Not sold yet** is everything that you would lose now, also from before the trip.
- "Not mapped before" and "without footprints" are what the game said at that time. They promise no first.

With [accounts](ACCOUNTS.md), everyone who is signed in can read an expedition, like the rest of a
commander's pages. Only an administrator can start or change one.

## What counts for a stop

Everything is matched by system address, and by body ID within the system. Names are never compared.

| Stop | Meaning |
| --- | --- |
| Not visited | No arrival, and no captured route to it |
| Plotted only | A captured route leads there. That is no visit |
| Visited | An arrival by jump or carrier, or the trip began there |
| Honked | Visited, with a discovery scan |
| Done | All bodies found. For a stop for fuel, a waypoint or the return, visited |
| Left out | The aim changed before you got there |
| Not tracked | The plan has no address for it |

- A stop that you add on the way needs a visit after that, unless you are there. One for a survey is done if you found all its bodies earlier in the trip.
- A second arrival counts as an arrival, and not as another system.
- A body counts once, however often it was scanned.
- A scan that the game writes after the next jump belongs to the system that it names. It is no visit.
- A stop that you went past without a visit is still left, until you skip it.
- What you did in other systems is in its own column.

The [system survey](SYSTEM-SURVEY.md) says how bodies are counted. Trip and survey use the same rules.

## Who added what

Three things are kept apart:

1. **What you observed** comes from your journal.
2. **Confirmed public additions** come from comparing the public catalog before and after.
3. **What the game said** is whether a body was discovered or mapped before. It is no award of a first discovery.

The server looks up the stops when the trip starts, then every five minutes while it is active, and for seven
days after it ends. Sooner if someone is looking. The first answer is kept and never replaced. If a
[route comparison](COMPANION-FILES.md#what-the-catalog-lacked-before-a-plot) has the system from before it was plotted,
that is kept too. A system on a plotted route that was missing then is followed like a stop. Up to 192 systems that are
no stops are followed, and they take no room from the stops.

An EDDN report carries the time of the journal event behind it, and the catalog has no name of who sent it.
So something counts as confirmed only if all of this holds:

- a complete import of the catalog lacked it,
- that was at most 15 minutes before your own event, or after it, and
- the newest report when the check first found it has exactly the time of your event in that system or for that body.

For a body count, both the number and the system report time must match your honk. A later scan can
hide that match because the catalog has no separate timestamp for the count. A match confirms the
public addition. It cannot tell who sent the report or whether someone else reported it first.

| Otherwise | Meaning |
| --- | --- |
| Not in the public records yet | You observed it, and the catalog still lacks it |
| Public before the trip | The first check had it already |
| Cannot be attributed | Everything else, with the reason |

| Reason | When |
| --- | --- |
| `no_baseline` | The catalog was never checked for it, as in a system that was not planned |
| `baseline_incomplete` | It was missing from a catalog that was not known to be complete |
| `late_baseline` | The first check found it with the time of your own event |
| `route` | A plotted route added the system |
| `plot_or_visit` | A plotted route and your visit both came between two checks |
| `other_report` | The report time or body count differs from your journal |
| `no_observation` | Nothing in your journal fits, so somebody else may have added it |
| `journal_gap` | The same, but the journal is known to lack records |
| `undated` | The event or the report has no time. A body without a complete scan has none |
| `unwatched` | The last check without it was more than 15 minutes before your event |

The catalog does not store whether you mapped a body, so mappings are only in what you observed.

## The API

`GET /v1/dashboard/commander/expeditions` and, with the reader token, `GET /v1/commander/expeditions` return
the active trip as `selected`, or `null`. `?expedition=<id>` selects another. `expeditions` lists all of them, the
newest first. Answers are `no-store`.

`selected` has `legs` and `total` with what each brought, `unsold`, and the `place` where the commander was last. Values are
`null` if nothing could be valued. `progress` counts the stops of the current leg, also those whose details are gone.
`total.sold.may_lack_sales` is `true` if older sales, which are not kept, may belong to the trip.

The trail is long, so it has its own path: the same with `/trail`. It has the newest 4,096 stays in `steps`, the oldest first, and
the number of others in `omitted`. In a step, what is none or zero is left out. Read it again when `trail_through` of the trip changes,
or its legs or parts. With `?after=<through of the last answer>` only the steps that changed since then come. `first` is the place of the
first one in the whole trail, so put them there. The whole trail comes if that is not enough, as after a sale. After a change of the legs or parts,
read it without `after`.

`POST /v1/dashboard/commander/expeditions` takes JSON and returns the same view:

| `action` | Also needs |
| --- | --- |
| `start` | `aim` (`survey`, `payday`, `first_light`, `scenic_route`, `free`), `stops`, or both. A stop has a `kind` (`lead`, `fuel`, `return`, `waypoint`), `address` (a decimal string or `null`), `name`, `position_ly`, and optionally `note` |
| `change_aim` | `expedition`, `aim`, and optionally `stops` and `keep`: the stops that are left go along |
| `add_stops` | `expedition`, `stops`, and optionally `next`: before those that are left |
| `finish`, `resume`, `delete` | `expedition` |
| `skip` | `expedition`, `stop` (its index), `skipped`, and optionally `name`, which must fit the stop |

`start` with an `aim`, and `change_aim`, also take `minutes`, 10 to 1440: the time to play that the leg is planned
for. The leg has it in the answer, with its `played_seconds`, so a new plan can use what is left.

Every action also takes a `request_id`, a text of up to 64 characters that the client makes up. `store_read_timeout` or no answer
means that the change may have been made. Send it again with the same `request_id`: it is made once, and the answer shows the
trip as it is now. The server remembers the newest 64 of a commander until it restarts.

| Error | Status |
| --- | --- |
| `invalid_expedition_change`, `invalid_expedition_query` | 400 |
| `admin_required`, `dashboard_origin_refused` | 403 |
| `expedition_not_found` | 404 |
| `expedition_active`, `expedition_finished`, `expedition_resumed_too_often`, `expedition_aim_changed_too_often`, `expedition_full`, `expedition_changed` | 409 |
| `json_required` | 415 |
| `expeditions_unavailable`, `store_read_busy` (nothing was changed), `store_read_timeout` (it may have been) | 503 |

The dashboard servers refuse every change from another site, as they do for maintenance.

## Where it is kept

The stops, the legs, the parts of the trip and the comparisons are in `companion/.expeditions` of the commander: up to
32 trips and 8 MiB. The oldest finished ones go first. Deleting one loses its comparison, which cannot be made again. No
trip is written to the public catalog, the browser's storage or the address of the page.

Progress and the trail are not stored. They are worked out from the archived journal, so a restart or a changed rule gives
the same or a better answer. Up to 262,144 facts of the journal are held in memory. If a trip is longer than that, or
records were lost, the panel says that some of it may be missing.

A [backup](BACKUP-COMPANION-RECOVERY.md) has the file. A version from before expeditions refuses to back up or restore a
directory with it.

### Older versions

Files of older versions are read as they are: each trip is one survey leg. A survey that starts with stops is
still written in the old form. Once a trip has another aim, a second leg, an added stop, a waypoint or a time to
play, the whole file has fields that versions without them do not know. Such a version then

- answers `expeditions_unavailable` for all expeditions, and changes nothing in the file,
- refuses to back up or restore the directory.

A newer version reads it all again. To go back for good, delete those trips first, or restore a backup from before the update.

## Where the code is

| Part | Place |
| --- | --- |
| Visits and bodies of a time span | `edd-commander-state/src/body_scans/trip.rs` |
| The trail and the finds of each stay | `edd-commander-state/src/body_scans/trail.rs` |
| The file | `edd-journal-protocol/src/expeditions.rs` |
| Requests, checks and attribution | `edd-ingest-api/src/expeditions/` |
| Panel | `progress-panel.tsx`, `trip-*.tsx` and `trail-log.tsx` in `apps/edd-ui/src/next/explorer/expedition/` |
| Trail on the map | `trail-draw.ts` there |
| Card | `apps/edd-ui/src/next/commander/expedition-card.tsx` |

The synthetic trip in `edd-ingest-api/src/expeditions/tests/fixtures.rs` writes the dashboard's fixtures. The proof with a
changing catalog needs an isolated PostgreSQL:

```sh
cargo run -p edd-test-support --example verify-postgres --offline -- \
  test --offline -p edd-ingest-api --lib expeditions -- --ignored
```
