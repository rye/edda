# Powerplay

`GET /v1/commander/powerplay` and the MCP tool `get_powerplay` answer these
questions from the commander's own journal: which power the commander is pledged
to, at what rank, with how many merits and for how long, and when recent merits
were gained. The private reader credential authorizes both, as for other
commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

The dashboard asks whether to add the power to [the ones that the commander supports](STANCES.md#the-pledge-in-the-journal).
It never does so by itself.

## Where the facts come from

See the journal reference for [startup statements](https://elite-journal.readthedocs.io/en/latest/Startup.html#powerplay)
and [pledge changes](https://elite-journal.readthedocs.io/en/latest/Powerplay.html).

| Event | Effect |
| --- | --- |
| `Powerplay` | The statement at game start: `Power`, `Rank`, `Merits` and `TimePledged` in seconds. Replaces all four. |
| `PowerplayJoin` | Starts a pledge to `Power`. Rank, merits and time pledged are `null` until stated. |
| `PowerplayDefect` | Starts a pledge to `ToPower`, the same way. |
| `PowerplayLeave` | Ends the pledge. `status` is `not_pledged` and `departure` names the power. |
| `PowerplayMerits` | One gain: `MeritsGained` and the new `TotalMerits`. |
| `PowerplayRank` | The new `Rank`. |
| `Location`, `FSDJump`, `CarrierJump` | The system the commander is in, for the gains that follow. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

- `status` is `unknown` until one of these events names the pledge. The read
  never infers that the commander is not pledged from a missing `Powerplay`
  statement.
- A merit or rank event for another power than the current pledge starts a new
  pledge to that power, without a `began` source, because the change was not
  captured.
- `null` is unknown, never zero. Zero is a stated amount. `PowerplayJoin` and
  `PowerplayDefect` do not state that rank or merits start at zero.
- `PowerplayCollect` and `PowerplayDeliver` are not read.

## Where merits came from

`PowerplayMerits` names no activity, and the journal does not tie a gain to the
event before it. The read therefore gives each gain with its time and the system
the commander was in when the journal recorded it. It doesn't guess an activity
from the events nearby. `system` is `null` when no arrival was seen, or when a
record was missed since the arrival.

## Checking totals

Every stated total, from `Powerplay` or `PowerplayMerits`, is compared with the
previous total of the same pledge plus every gain since. The comparison uses
running sums, so it also counts gains that are no longer in the kept list.

- `difference` is the stated total minus the expected one. A gain has the
  difference of its own `TotalMerits`.
- `difference` is `null` when it can't be known: there is no previous total, a
  gain had no readable amount, a new pledge began, or a record was missed since
  the previous total.
- `last_check` is the latest comparison and `discrepancies` keeps the latest
  ones whose difference is not zero.

## Request and response

```text
GET /v1/commander/powerplay
```

The read takes no query: any query is refused with HTTP 400.

| Field | Meaning |
| --- | --- |
| `status` | `pledged`, `not_pledged` or `unknown` |
| `pledge` | `power`, `power_source`, `began`, and `rank`, `merits` and `time_pledged_seconds`, each `{value, source}` or `null`; `unreadable_fields` |
| `departure` | `power` and `source` of the `PowerplayLeave`, or `null` |
| `settled_by` | The latest event that named the pledge or its end |
| `gains` | The latest first: `power`, `merits_gained`, `total_merits`, `difference`, `system`, `source`, `unreadable_fields` |
| `last_check` | `power`, `statement`, `stated`, `previous`, `gains`, `merits_gained`, `expected`, `difference` |
| `discrepancies` | The latest checks whose difference is not zero, in the same form |

Each source has the `event`, its `sequence` as a decimal string, and the game's
time in `observed_at`. A missing or invalid time is `null`. A value is as old as
its source: `time_pledged_seconds` in particular is written only at game start.
`system_address` is a decimal string.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`may_be_outdated` and one flag for each part:

- `pledge_may_be_outdated`, `rank_may_be_outdated` and `merits_may_be_outdated`
  are true before the first event that states that part, during a transport gap,
  while processing trails receipt, and after an unreadable line or a malformed
  event of a kind read here. The next event that states the part ends it: any
  event above that names the power for the pledge, `Powerplay` or
  `PowerplayRank` for the rank, and `Powerplay` or `PowerplayMerits` with a
  readable total for the merits. The rank and merits flags are also true while
  the pledge flag is.
- `time_pledged_may_be_outdated` stays true if the current pledge has no
  reported duration or a record was missed after its source. Only a new
  startup statement supplies the duration. Rank and merit updates cannot
  confirm it. A confirmed departure clears the pledge and its warnings.
- `omitted` counts `invalid_events`, `unreadable_lines`, `gains_dropped` and
  `discrepancies_dropped` since the last commander reset. A malformed event
  changes nothing.

The read keeps at most 64 gains and 16 discrepancies; a text holds at most 256
bytes. An event without a usable power, a `PowerplayRank` without a whole rank
and a `PowerplayMerits` with neither a usable amount nor a usable total are
malformed. Another unusable amount is `null` and named in `unreadable_fields`.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
