---
name: edd-query-data
description: Answer Eddington game-data questions using local MCP/API evidence, including markets, construction, commander context and material searches. Use for choosing and reconciling observations rather than changing storage code.
---

# Query Eddington data

Resolve paths from the repository root. Read `docs/AGENT-CONTEXT.md` for store
boundaries and `docs/DATASETS.md` when coverage matters. Inspect actual available
tool schemas; documentation does not prove a tool is exposed in this session.

## Choose evidence

- Location: `get_commander_context`; retain confirmed-position evidence and gaps.
  An explicit query center is distinct from a destination or selected body.
- Buying and selling: `galaxy_markets` searches the local public galaxy tables.
  It does not query Inara or fetch upstream stock. It orders by price and leaves
  out carriers: set `order` to `distance` for the nearest, and
  `station.include_carriers` to count carriers. `min_quantity` is 1 by default;
  0 also finds markets that reported nothing left. Give `min_pad` and
  `max_arrival_ls` in `station`.
- Stations: `galaxy_stations` by services, modules (class and rating), ships,
  pads, economy or owner. `galaxy_terms` lists the values that a filter knows.
- Systems worth claiming: `galaxy_colonies`, with `weights` for what the player cares
  about. Say how completely each was scanned, repeat its `warnings` with their
  dates, and say that claims, permits and free building sites are only visible in the game.
- Helping or hindering powers, minor factions and superpowers: `galaxy_opportunities`,
  with only the names that the player gave. Say how sure and how old each report is,
  and that `outdated` ones have to be checked in the game ([rules](../../../docs/POLITICS.md)).
- Systems missing from the records: `galaxy_boxel_gaps`. Call them unverified names
  to try in the game, within the bounds of their boxel, not known systems.
- A way to a system: `galaxy_route`, with the jump range that the player gives. No
  route found is not proof that there is none. `get_current_route` is what the
  player plotted in the game.
- What to do in the time that the player has: `galaxy_grand_tour`, with the aim, the
  minutes and the jump range from the player. Its times are ranges, and a first is a chance.
- On-foot materials that fleet carriers trade: `galaxy_carrier_materials`. Report
  `placed_at` with the place, because the carrier may have left.
- Engineering materials: `galaxy_materials` and `search_bodies` for where to
  collect them, `get_material_inventory` for what the commander has.
- Captured markets: `list_market_snapshots`, filtered by exact market ID when
  known, then `get_game_file(name="Market.json", snapshot_id=...)`. The latest
  file may belong to another station; select immutable history for station-specific
  evidence. Use pagination/bounds from the actual schema. For what changed at a
  station since an earlier visit, use `diff_market_snapshots`.
- Cargo: `get_game_file` for `Cargo.json`; check source timestamp and identity.
  Depot requirements: `get_construction_depot`, with latest/history/as-of semantics.
- Construction pickup: `suggest_construction_haul` uses stated free cargo space,
  the selected depot report, and recent commander-captured market snapshots.
  Treat its load as advice and retain the report and market evidence.
- Unsold scans and samples: `get_unsold_data`. Estimates usually run low; report
  unvalued counts with them.
- Ships, outfitting and stored modules: `get_owned_ships`. Report the source time
  with a place, loadout or transfer price.
- Missions: `get_missions`. `accepted: null` means unknown details. Report an
  expired mission as expired, not failed, and no kill progress.
- Bounty vouchers and combat bonds: `get_vouchers`. Report `reasons` with a total;
  `credits: null` is unknown, not zero, and a loss is certain only when marked so.
- Fines and bounties the commander owes: `get_crime_debts`, never `get_vouchers`.
  `no_known_debt` is not a clean record. Report `reasons`, and debts that a death
  may have paid as uncertain.
- What trades earned and what the cargo aboard cost: `get_trades`, with `from` and
  `to` for a time range. Report `sales_without_price_paid` with a profit, and the
  `reasons`; `cost: null` is unknown, not zero.
- Name, credits and lifetime totals: `get_commander_profile`. Credits are those at
  the last game start; give their time and don't add later income.
- Balance over time: `get_wealth_history`, one row per game start. Don't explain a
  change between two rows; nothing states its cause.
- Reputation with a minor faction: `get_faction_reputation`. Give the time of the
  report; a missing faction is unknown, not neutral.
- Engineers: `get_engineers`. A missing engineer was not named by the game.
- Ranks and reputation: `get_ranks`. A `null` progress is unknown, as after a
  promotion; ranks are numbers, not names.
- Community goals: `get_community_goals`. Numbers are as old as `listed`; a
  `null` contribution or reward is unknown, not zero.
- Powerplay: `get_powerplay`. Gains have a time and system but no activity;
  don't attribute merits to nearby events. Report a `difference` as stated.
- Current system survey: `get_system_survey`. A `null` body count is unknown;
  report the navigation beacon apart from the commander's own scans.
- Eddington's own speed: `get_query_performance` for costly SQL and findings, then
  again with a `query_id` for its plan; `get_write_timing` for write phases.
  Check `collector.last_window_age_seconds` first.
- Bodies: `get_body_context` is private journal evidence; `get_body`/`get_system`
  are public lookups. Aggregate signals do not identify individual POIs.
- `wait_for_events` is a bounded explicit wait, not autonomous monitoring or replay.

## Market and delivery workflow

Read destination requirements and relevant cargo before planning. Separate a
projected delivery from a confirming depot report. Ask for capacity if needed and
unknown, or label the assumption; do not reuse an old chat's ship load.

For candidate markets, check relevant retained companion history as well as the
public result. Match stable market ID, system/world and original observation
time; names alone cannot resolve carrier relocation. Read snapshot commodities:
the index only establishes that a snapshot exists. Compare source times rather
than receipt times. Preserve observed zero stock; a newer zero must not be hidden
by an older positive-stock public search. `galaxy_read_station` with `market` shows
the public report of one station with its `market_at`. Missing stock is unknown. Do not assume
the proposed unified market resolver is deployed.

Identify the source and age when an observation changes a recommendation. State
unavailable evidence paths. Keep private envelopes and unrelated journal content
out of reports and tracked files. Manual comparison does not authorize copying
private snapshots into public SQL.

Report quantities and candidate stations with observation age, stock, coverage
and relevant access uncertainty. Distances are proximity, not jump-route proofs.
A limited or empty partial search does not establish the global optimum or
absence of supply. Separate planned arithmetic from observed facts.

For SQL fallback, inspect owning migrations/views, use an existing restricted
reader and a READ ONLY transaction with statement timeout and LIMIT. Do not
migrate, grant roles or download sources just to inspect a result. `search_bodies`
can submit hydration intent: use its exposed opt-out for pure reads, and never
treat a receipt as completed hydration.

For the way from a question to a typed search, with worked examples of follow-ups and
of partial, empty and timed-out answers, read "Answer a player's question" in
`docs/MCP-BRIDGE.md`.

Read `docs/GALAXY-SEARCH.md`, `docs/GALAXY-QUERY.md`, `docs/COMPANION-FILES.md`,
`docs/CONSTRUCTION-QUERIES.md` and `docs/MATERIAL-QUERY.md` as relevant.
