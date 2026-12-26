# Ranks and reputation

`GET /v1/commander/ranks` and the MCP tool `get_ranks` answer these questions
from the commander's own journal: what each rank is, how far it is to the next
one, and what the reputation with each superpower is. The private reader
credential authorizes both, as for other commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `Rank` | Every rank at game start. Replaces the ranks. A rank that is left out is removed. |
| `Progress` | The percent toward each next rank at game start. Replaces the progress. A rank that is left out has `progress_percent: null`. |
| `Reputation` | The reputation with each superpower at game start. Replaces the reputation. |
| `Promotion` | Changes the ranks it names. Their progress is `null` until the next `Progress`. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

- `rank` is the game's number. `name` comes from the
  [journal appendix](https://elite-journal.readthedocs.io/en/latest/Appendix.html#ranks).
  Unlisted numbers or kinds keep their number and have `name: null`. Naval
  rank zero has the literal name `"None"`. We interpret `Explore` as Exploration
  and `Soldier` as Military. Trade 1 uses the spelling `Mostly Penniless`.
- `kind` and `superpower` are the game's own field names, such as `Combat`,
  `Federation` or `Alliance`. A rank that the documentation doesn't list, for
  example one added by a later game version, is kept the same way.
- A progress stays with its rank only while a later `Rank` gives the same
  number. If the number changed without a captured `Promotion`, the progress is
  `null` until the next `Progress`.
- A `Progress` for a rank that no `Rank` gave has `rank: null`.
- `reputation` is on the game's scale of -100 to +100. `standing` is the game's
  word for it, by the [thresholds](#standing) of the journal documentation.
- `null` is unknown, never zero. Zero is a stated amount.

## Request and response

```text
GET /v1/commander/ranks
```

The read takes no query: any query is refused with HTTP 400.

| Field | Meaning |
| --- | --- |
| `ranks` | One row per rank, by `kind`: `rank`, `name`, `rank_source`, `progress_percent`, `progress_source` |
| `reputation` | One row per superpower: `superpower`, `reputation`, `standing` |
| `statements` | The latest `Rank`, `Progress` and `Reputation`, or `null` |

Each source has the `event`, its `sequence` as a decimal string, and the game's
time in `observed_at`. A missing or invalid time is `null`. `Rank`, `Progress`
and `Reputation` are written at game start, so a value can be from an earlier
session.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`may_be_outdated` and one flag for each statement kind:

- `ranks_may_be_outdated`, `progress_may_be_outdated` and
  `reputation_may_be_outdated` are true before the first statement of their kind,
  during a transport gap, while processing trails receipt, and after an unreadable
  line or a malformed event of a kind read here. The next statement of that kind
  ends it. A `Promotion` is not a complete statement and ends none.
- `omitted` counts `invalid_events` and `unreadable_lines` since the last
  commander reset. A malformed event changes nothing.

A statement holds at most 16 fields. A longer one, a field name that is not 1 to
32 ASCII letters or digits, a rank that is not a whole number, a progress above
100 and a reputation outside -100 to +100 make the event malformed.

## Standing

| Reputation | `standing` |
| --- | --- |
| below -90 | `hostile` |
| -90 to -35 | `unfriendly` |
| -35 to +4 | `neutral` |
| +4 to +35 | `cordial` |
| +35 to +90 | `friendly` |
| +90 and above | `allied` |

The [documentation](https://elite-journal.readthedocs.io/en/latest/Startup.html#reputation)
gives both ends of each range. We count a value on a threshold as the better
standing.

## Minor factions

```text
GET /v1/commander/factions
GET /v1/commander/factions?offset=50&limit=50
```

This read, its MCP tool `get_faction_reputation` and
`GET /v1/dashboard/commander/factions` list the commander's reputation with minor
factions, the latest change first. A page has up to 100 rows and 50 by default.
Follow `page.next_offset` until it is `null`.

The only source is `MyReputation` in the `Factions` of `Location`, `FSDJump` and
`CarrierJump`: the game reports a faction when the commander arrives in a system
where it is present.

- Each value is as old as its `reported` event. It can have changed since, and no
  event says so. `changed` is the first report with the same value.
- A faction that is missing has an unknown reputation, not a neutral one.
- `star_system` is the system of the latest report, not the faction's home.
- A faction without `MyReputation`, as in old journals, is skipped. One without a
  usable name or with a reputation outside -100 to +100 makes the event count in
  `omitted.invalid_events`; the other factions of that event still apply.
- `coverage.reports_may_be_missing` says that a lost, unreadable or malformed
  record may have held a report, or that a change of commander name dropped
  factions. It stays true until a commander reset.
- A `Commander` or `LoadGame` with another name, by more than its case, clears the
  factions. So does a commander reset.
- The index keeps 20,000 factions. When it is full, it drops the twentieth of them
  that was reported longest ago. `omitted.factions_dropped` counts them.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
