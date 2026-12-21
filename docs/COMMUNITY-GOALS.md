# Community goals

`GET /v1/commander/community-goals` and the MCP tool `get_community_goals`
answer these questions from the commander's own journal: which community goals
the commander joined, with their place, contribution, percentile band, tier and
bonus, and what became of the goals that ended, with the reward paid. The private
reader credential authorizes both, as for other commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

The fields are those of the
[journal documentation](https://elite-journal.readthedocs.io/en/latest/Station%20Services.html).

| Event | Effect |
| --- | --- |
| `CommunityGoal` | Every goal the commander is subscribed to, under `CurrentGoals`. Replaces the numbers of each listed goal. A joined goal that the list leaves out ends as `not_listed`. |
| `CommunityGoalJoin` | Starts a fresh subscription with `Name` and `System`. Its numbers are `null` until the next list, even after rejoining. |
| `CommunityGoalDiscard` | Ends one goal as `discarded`. Its last numbers stay. |
| `CommunityGoalReward` | Ends one goal as `rewarded` with `Reward` in credits. Its last numbers stay. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

- The game writes a list when the goals it fetched have changed. Other players
  keep contributing, so each goal's numbers are as old as `listed.observed_at`,
  the time of the list that gave them.
- A listed goal has `tier_reached` and `bonus` only after it reaches its first
  tier, and `top_rank_size` and `player_in_top_rank` only when its top rank has
  a fixed size. Otherwise they are `null`.
- `null` is unknown, never zero. A contribution of zero in a list is `0`.
- `not_listed` means that a later list left the goal out. The journal doesn't
  say why: the goal may have ended, or the commander left it without a captured
  discard. A later list that has it, or a join, reopens it.
- A reward ends a goal for good. A later list can update its numbers. A
  discard keeps the reward. A conflicting join is rejected as malformed.
  A reward or discard for an unseen goal adds it as ended, with only what
  the event names.
- `reward` is the latest `CommunityGoalReward`. `null` means that none was
  captured. The goal may not have paid yet, or its record was missed.
- A `not_listed` goal has `end_may_be_missed: true` if a record was missed
  after its last list entry or join. A later list can settle membership
  without recovering a missing reward or discard. A captured reward or
  discard clears that goal's warning.

## Request and response

```text
GET /v1/commander/community-goals
```

The read takes no query: any query is refused with HTTP 400.

| Field | Meaning |
| --- | --- |
| `as_of` | The server's clock |
| `joined` | Joined goals by `expiry`, soonest first. Goals with no known deadline come last |
| `ended` | Ended goals, the one that ended last first |
| `last_list` | The latest `CommunityGoal`, or `null` |

Each goal has `cgid` as a decimal string, `status` (`joined`, `discarded`,
`rewarded` or `not_listed`), `title`, `system`, `market`, `expiry`,
`is_complete`, `current_total`, `player_contribution`, `contributors`,
`percentile_band`, `top_rank_size`, `player_in_top_rank`, `tier_reached`,
`bonus`, `top_tier` (`name` and `bonus`, both text as the game writes them),
`reward`, `unreadable_fields` and `past_deadline`. `past_deadline` compares
`expiry` with `as_of` and is `null` when the deadline is unknown.

`listed`, `joined` and `ended` are the sources of a goal's numbers, its latest
join and its end. Each has the `event`, its `sequence` as a decimal string, and
the game's time in `observed_at`. A missing or invalid time is `null`.

`coverage` has `processed_through`, `received_through`, `transport_gap` and
`may_be_outdated`:

- `may_be_outdated` is true before the first list, during a transport gap,
  while processing trails receipt, and after an unreadable line or a malformed
  event of a kind read here. The next `CommunityGoal` ends it. A join, discard
  or reward is not a complete statement and ends nothing.
- `omitted` counts `invalid_events`, `unreadable_lines` and `ended_dropped`
  since the last commander reset. A malformed event changes nothing.

## Bounds and malformed events

A list holds at most 16 goals, and at most 16 goals are joined at once. At most
32 ended goals are kept; the one that ended first is dropped and counted in
`ended_dropped`.

These make an event malformed: a list without a `CurrentGoals` array, a goal or
event without a whole-number `CGID`, the same `CGID` twice in a list, a longer
list or one join too many, and a reward without a whole-number `Reward`.

A single detail that is there but unusable, such as a text longer than 256
bytes, a time that is not RFC 3339 or a number that is not a whole one, is
`null` and named by its game field name in `unreadable_fields`. The rest of the
goal is kept. Coverage stays marked `may_be_outdated` until a list with
readable details arrives.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
