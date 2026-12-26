# Engineers

`GET /v1/commander/engineers` and the MCP tool `get_engineers` answer how far the
commander is with each engineer, from their own journal. The private reader
credential authorizes both, as for other commander reads.
`GET /v1/dashboard/commander/engineers` is the same read for the dashboard.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `EngineerProgress` with `Engineers` | A full list at game start. Replaces every engineer. |
| `EngineerProgress` with `Engineer` | Changes that engineer. |
| `Commander`, `LoadGame` | Another name, by more than its case, removes every engineer until the game names them again. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

See the [journal reference](https://elite-journal.readthedocs.io/en/latest/Startup.html#engineerprogress).

- `progress` is the game's word: `Known`, `Invited`, `Acquainted`, `Unlocked` or
  `Barred`. A word that a later game version adds is kept as it is.
- An update can leave the word out, as after a new grade. An engineer who was
  `Unlocked` stays so. Otherwise `progress` is `null` until the game states it.
- `grade` is the grade that the engineer gives access to (`Rank`), and
  `next_grade_percent` the way to the next one (`RankProgress`). `null` is unknown
  or not stated, never zero.
- An engineer that is missing was not named by the game. The read doesn't say
  that the commander has not discovered them.

What was given to an engineer to unlock them, the blueprints they offer and where
they are is not part of this read.

## Response

The read takes no query: any query is refused with HTTP 400.

| Field | Meaning |
| --- | --- |
| `engineers` | One row per engineer, by name: `name`, `engineer_id`, `progress`, `grade`, `next_grade_percent`, `source`, `unreadable_fields` |
| `last_listed` | The latest full list, or `null` |

`unreadable_fields` names the game fields whose value was there but unusable.
Each source has the `event`, its `sequence` as a decimal string, and the game's
time in `observed_at`.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`may_be_outdated` and `omitted`. `may_be_outdated` is true before the first full
list, during a transport gap, while processing trails receipt, and after an
unreadable line or a malformed `EngineerProgress`. The next full list ends it. An
event without a usable engineer name, or with more than 256 engineers, is
malformed and changes nothing.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
