# Commander profile and wealth history

`GET /v1/commander/profile` and the MCP tool `get_commander_profile` answer
these questions from the commander's own journal: what the commander is called,
how many credits they had when the game last started, and what the game counts as
their lifetime totals. The private reader credential authorizes both, as for
other commander reads. `GET /v1/dashboard/commander/profile` is the same read for
the dashboard.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `Commander` | The name. |
| `LoadGame` | The name, credits, loan and game mode. Replaces all of them; a loan or game mode that is left out is `null`. |
| `Statistics` | The lifetime totals. Replaces all of them. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

The [game writes](https://elite-journal.readthedocs.io/en/latest/Startup.html)
all three at game start, so each fact is as old as that start.

- **Credits are not the current balance.** `credits` and `loan` are what the last
  `LoadGame` said. Later income and spending are never added, because the journal
  doesn't state every payment.
- `game_mode` is the game's word, such as `Open`, `Solo` or `Group`. This read doesn't keep
  the name of a private group.
- This read never keeps or returns the player ID (`FID`) in these events. The
  stored journal and the event feed still have it.
- A name that differs from the last one by more than its case can be another
  commander, so it drops the credits, game mode and totals until the same game
  start states them again.
- `null` is unknown, never zero. Zero is a stated amount.

## Request and response

```text
GET /v1/commander/profile
```

The read takes no query: any query is refused with HTTP 400.

| Field | Meaning |
| --- | --- |
| `name`, `name_source` | What the game calls the commander |
| `credits`, `loan`, `credits_source` | The credits and loan at the last game start |
| `game_mode`, `game_mode_source` | The mode of that game start |
| `unreadable_fields` | `Loan` or `GameMode`, if its value in that `LoadGame` was there but unusable. The other facts still apply. |
| `totals`, `totals_source` | The lifetime totals by section, or `null` without a captured `Statistics` |
| `unreadable_totals` | Totals, as `section.name`, whose value was there but unusable. They are `null`. |

Each source has the `event`, its `sequence` as a decimal string, and the game's
time in `observed_at`. A missing or invalid time is `null`.

Every total below is always listed. One that the game left out is `null`, for
example exobiology in an old journal. Every total is an amount in credits, which
can have a fraction, except distances (`_ly`), seconds (`_seconds`) and the
totals marked as counts.

| Section | Credits and measures | Counts |
| --- | --- | --- |
| `wealth` | `current_wealth`, `spent_on_ships`, `spent_on_outfitting`, `spent_on_insurance` | `insurance_claims`, `owned_ship_count` |
| `exploration` | `exploration_profits`, `highest_payout`, `hyperspace_distance_ly`, `greatest_distance_from_start_ly` | `systems_visited`, `planets_scanned_to_level_2`, `planets_scanned_to_level_3`, `efficient_scans`, `hyperspace_jumps`, `planet_footfalls`, `first_footfalls`, `settlements_visited`, `shuttle_journeys` |
| `trade` | `market_profits`, `average_profit`, `highest_single_transaction` | `markets_traded_with`, `resources_traded` |
| `mining` | `mining_profits` | `quantity_mined`, `materials_collected` |
| `combat` | `bounty_hunting_profit`, `combat_bond_profits`, `assassination_profits`, `highest_single_reward`, `on_foot_combat_bond_profits` | `bounties_claimed`, `combat_bonds`, `assassinations`, `skimmers_killed`, `on_foot_combat_bonds`, `conflict_zones`, `conflict_zone_wins`, `settlements_defended`, `settlements_conquered`, `thargoid_encounters`, `thargoids_killed` |
| `exobiology` | `organic_data_profits`, `first_logged_profits` | `organic_genus_encountered`, `organic_species_encountered`, `organic_variant_encountered`, `organic_data`, `first_logged`, `organic_systems`, `organic_planets` |
| `smuggling` | `black_market_profits`, `average_profit`, `highest_single_transaction` | `black_markets_traded_with`, `resources_smuggled` |
| `crime` | `total_fines`, `total_bounties`, `highest_bounty` | `notoriety` (a level), `bounties_received` |
| `passengers` | | `missions_accepted`, `bulk`, `vip`, `delivered`, `ejected` |
| `rescue` | `profit` | `items_traded`, `count` |
| `engineering` | | `engineers_used`, `recipes_generated`, `recipes_generated_grade_1` to `recipes_generated_grade_5`, `suit_mods_applied`, `weapon_mods_applied` |
| `material_trading` | | `trades_completed`, `materials_traded` |
| `time` | `played_seconds` | |

`Statistics` counts on-foot combat bonds apart, so `combat_bonds` doesn't include
`on_foot_combat_bonds`. On-foot kills are not read.

The names follow the fields of `Statistics`, which the journal documentation
lists without explaining.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`may_be_outdated` and one flag for each part:

- `name_may_be_outdated`, `credits_may_be_outdated` and `totals_may_be_outdated`
  are true before the first statement of their part, during a transport gap,
  while processing trails receipt, and after an unreadable line or a malformed
  event of a kind read here. The next statement of that part ends it. They say
  whether a later statement may be missing, not whether credits moved since.
- `omitted` counts `invalid_events` and `unreadable_lines` since the last
  commander reset. A malformed event changes nothing.

A `Commander` without a usable name, a `LoadGame` without a usable name or whole
credits, and a `Statistics` without any total above are malformed.

## Credits and wealth at each game start

```text
GET /v1/commander/wealth
GET /v1/commander/wealth?offset=100&limit=100
```

This read, its MCP tool `get_wealth_history` and
`GET /v1/dashboard/commander/wealth` list one row for each captured `LoadGame`,
the latest first. A page has up to 250 rows and 100 by default. Follow
`page.next_offset` until it is `null`.

| Field | Meaning |
| --- | --- |
| `credits`, `loan`, `credits_source` | What `LoadGame` stated |
| `current_wealth`, `wealth_source` | `Current_Wealth` from the `Statistics` that followed: what the game counts as everything the commander owns |

- No event states the balance between game starts, and nothing is calculated from
  income or spending.
- A `Statistics` belongs to the `LoadGame` before it. When a record between them
  was lost, unreadable or malformed, the wealth gets its own row with
  `credits: null`. So does a second `Statistics` after the same `LoadGame`.
- A game start without a captured `Statistics` has `current_wealth: null`.
- `coverage.starts_may_be_missing` says that a lost, unreadable or malformed
  record may have held a game start, or that a change of commander name dropped
  rows. It stays true until a commander reset, because no later event states an
  earlier balance.
- The index keeps the latest 10,000 rows. `omitted.starts_dropped` counts the
  others. A change of commander name or a commander reset clears it.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
