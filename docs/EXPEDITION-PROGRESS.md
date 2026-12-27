# Follow an expedition

The [expedition planner](EXPEDITION-PLANNER.md) gives a list of stops. Start it as an expedition, and the
galaxy explorer shows how far you are, what you observed, and what of that is known to be new in the
public records.

## Use it

1. Make a plan, and press **Start this expedition**. One expedition can be active at a time, with up to
   64 stops, those for fuel included.
2. Fly. The panel and the map follow the journal by themselves while the collector runs.
3. **Skip** a stop that you leave out. You can take that back.
4. Press **Finish**. **Resume** goes on later, and what you did in between does not count.

An active expedition shows on the map, folded, whenever you open the explorer. **Fly to → Expedition**
opens and hides it, and has the earlier ones.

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
| Done | All bodies found. For a stop for fuel, or the return, visited |
| Not tracked | The plan has no address for it |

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
that is kept too. A system on a plotted route that was missing then is followed like a stop.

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

`POST /v1/dashboard/commander/expeditions` takes JSON and returns the same view:

| `action` | Also needs |
| --- | --- |
| `start` | `stops`: 1–64 of `kind` (`lead`, `fuel`, `return`), `address` (a decimal string or `null`), `name`, `position_ly`, and optionally `note` |
| `finish`, `resume`, `delete` | `expedition` |
| `skip` | `expedition`, `stop` (its index), `skipped` |

| Error | Status |
| --- | --- |
| `invalid_expedition_change`, `invalid_expedition_query` | 400 |
| `admin_required`, `dashboard_origin_refused` | 403 |
| `expedition_not_found` | 404 |
| `expedition_active`, `expedition_finished`, `expedition_resumed_too_often` | 409 |
| `json_required` | 415 |
| `expeditions_unavailable` | 503 |

The dashboard servers refuse every change from another site, as they do for maintenance.

## Where it is kept

The plan, the parts of the trip and the comparisons are in `companion/.expeditions` of the commander: up to
32 trips and 8 MiB. The oldest finished ones go first. Deleting one loses its comparison, which cannot be made again. No
trip is written to the public catalog, the browser's storage or the address of the page.

Progress is not stored. It is worked out from the archived journal, so a restart or a changed rule gives
the same or a better answer. Up to 262,144 facts of the journal are held in memory. If a trip is longer than that, or
records were lost, the panel says that some of it may be missing.

A [backup](BACKUP-COMPANION-RECOVERY.md) has the file. An older version refuses to back up or restore a
directory with it.

## Where the code is

| Part | Place |
| --- | --- |
| Visits and bodies of a time span | `edd-commander-state/src/body_scans/trip.rs` |
| The file | `edd-journal-protocol/src/expeditions.rs` |
| Requests, checks and attribution | `edd-ingest-api/src/expeditions/` |
| Panel and map | `apps/edd-ui/src/next/explorer/expedition/progress*` |

The synthetic trip in `edd-ingest-api/src/expeditions/tests/fixtures.rs` writes the dashboard's fixtures. The proof with a
changing catalog needs an isolated PostgreSQL:

```sh
cargo run -p edd-test-support --example verify-postgres --offline -- \
  test --offline -p edd-ingest-api --lib expeditions -- --ignored
```
