# Missions

`GET /v1/commander/missions` and the MCP tool `get_missions` answer these
questions from the commander's own journal: which missions are open, what each
one needs, when it expires and what it pays, and how recent ones ended. The
private reader credential authorizes both, as for other commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `Missions` | The full list of open missions at game start. Replaces the open set and keeps the details known so far. |
| `MissionAccepted` | Adds a mission with its details. |
| `MissionRedirected` | Changes the destination. `redirected` has the old one. |
| `CargoDepot` | Sets `cargo_progress`. The totals include other wing members. |
| `MissionCompleted`, `MissionFailed`, `MissionAbandoned` | Ends the mission. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

- `Missions` has only a name, the passenger flag and the time left. A mission
  whose acceptance was not captured has `accepted: null`. Its `null` details are
  unknown, not absent. `MissionCompleted` fills in most of them.
- The game writes no `MissionAccepted` for some missions, for example the one to
  build the first port of a claimed system. They appear at the next `Missions`.
- A redirect or depot report for an unknown mission adds it. A mission that the
  journal ended stays ended, because a wing member can still report. If the ending
  event was missed, such a report reopens the mission until the next list.
- A mission under `Complete` in the list is open with `listed_as: complete`. One
  under `Failed` is ended as failed.
- A detail that is there but unusable is `null` and named in
  `unreadable_fields`.

## What a mission still needs

- `cargo.count` is what the mission asks for. `cargo_progress.items_remaining` is
  known only after a delivery or pickup at a mission depot.
- `target.kill_count` is what the mission asks for. `Bounty` and
  `FactionKillBond` name no mission, so kills are not counted.
- A redirect usually means that the goal is met and that the new destination is
  where to report. The journal doesn't say so, and neither does the read.
- `destination.star_systems` has several systems for a sightseeing tour.

`kind`, `commodity`, `influence` and `reputation` are the game's own symbols.
`title`, `commodity_name` and the target's `name` and `type` can be in the game's
language. They are for display only.

## Expiry

`expired` compares `expires_at` with `missions.as_of`, the server's clock. It is
`null` when the expiry is unknown. An expired mission is not a failed one: the
game can keep it in the list and write the ending days later. It stays among the
open missions, after all others, until an event ends it or a list leaves it out.

A redirected mission can count as `expired` too. The game has listed such missions
as active after their expiry, so it may still accept the hand-in.

`expires_at` is `Expiry` from `MissionAccepted`. Without that, it is the time of
the latest list with a usable `Expires`, plus that value. Two values of `Expires`
differ from the
[journal documentation](https://elite-journal.readthedocs.io/en/latest/Startup.html),
which calls it the time left in seconds:

- Zero is ignored. The game writes it for expired missions, and also for a
  redirected mission with time left.
- A value of 1,000,000,000 or more is read as a Unix time. As seconds left it
  would be over 31 years. One that is more than 366 days from the list's own time
  is ignored.

## Ended missions

| `outcome` | Meaning |
| --- | --- |
| `completed`, `failed`, `abandoned` | The journal says so. |
| `expired` | A later list left it out after its expiry, by the list's own time. No ending event was captured. |
| `not_listed` | A later list left it out otherwise. No ending event was captured. |

`reward` is what the mission offered, and `reward_paid`, `donated` and `fine` are
what its ending event states. `ended` names that event or list. A mission that a
later list has again returns to the open ones.

`missions.offered_reward` adds the rewards of open missions that have not
expired. `missions_without_stated_reward` counts those without one: the mission
pays no credits, or its details are unknown.

## Request and response

```text
GET /v1/commander/missions
GET /v1/commander/missions?view=ended&limit=5
```

| View | Rows |
| --- | --- |
| `open` (default) | Open missions: the soonest expiry first, then unknown expiry, then expired |
| `ended` | Ended missions, newest first |

A page has up to 50 rows and 20 by default. Follow `page.next_offset` until it
is `null`. Mission IDs and sequences are decimal strings.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`truncated` and `omitted`. The index keeps up to 256 open missions and the latest
256 ended ones. A longer list is refused as a whole. `omitted` counts over the
whole journal what did not fit, unreadable lines and malformed events. A
malformed event changes nothing.

- `missions_may_be_outdated` is true during a transport gap, before the first
  `Missions`, and after an unreadable line, a malformed event or an open mission
  that did not fit. The next `Missions` ends the last three. False means that
  nothing known is missing; a mission without an acceptance event can still be
  absent until the next list.
- `truncated` is true when an open mission did not fit since the last list.
- `may_be_outdated` on an open mission is true during a transport gap, and when a
  record was missed after the mission was first seen. A redirect or delivery may
  be missing. No list repeats those, so it stays until the mission ends.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
