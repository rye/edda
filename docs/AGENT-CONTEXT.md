# Agent context

This is the small entry point for this checkout, updated on 2026-11-09 for
consolidation into main. It routes to maintained contracts rather than replacing
them.
The [dataset inventory](DATASETS.md) records dated local evidence; the
[scaffolding analysis](AGENT-SCAFFOLDING.md) explains the conversation findings.

The user's durable [HIP 76875 system plan](plans/HIP-76875.md) records station
selections, reserved sites and current development priorities. Read it before
recommending further colony construction. Transient observations remain in
ignored `.eddington/plans/`.

## Choose the relevant context

| Task | Start with | Implementation owner |
| --- | --- | --- |
| Current commander, inventory, body context | [private reads](PRIVATE-READ-CONTRACTS.md), [freshness](PRIVATE-FRESHNESS.md) | `edd-commander`, `edd-commander-state`, `edd-body-context` |
| Unsold scans and samples, exploration sales | [unsold data](UNSOLD-DATA.md) | `edd-commander-state`, `edd-ingest-api` |
| Owned ships, loadouts, stored modules | [owned ships](OWNED-SHIPS.md) | `edd-commander-state`, `edd-ingest-api` |
| Open and recently ended missions | [missions](MISSIONS.md) | `edd-commander-state`, `edd-ingest-api` |
| Bounty vouchers and combat bonds not redeemed | [vouchers](VOUCHERS.md) | `edd-commander-state`, `edd-ingest-api` |
| Fines and bounties the commander owes | [crime debts](CRIME-DEBTS.md) | `edd-commander-state`, `edd-ingest-api` |
| What trades earned and what the cargo aboard cost | [trades](TRADES.md) | `edd-commander-state`, `edd-ingest-api` |
| Commander name, credits and wealth at game starts, lifetime totals | [commander profile](COMMANDER-PROFILE.md) | `edd-commander-state`, `edd-ingest-api` |
| Ranks, rank progress and reputation, also with minor factions | [ranks](RANKS.md) | `edd-commander-state`, `edd-ingest-api` |
| Engineer progress | [engineers](ENGINEERS.md) | `edd-commander-state`, `edd-ingest-api` |
| Joined community goals and rewards | [community goals](COMMUNITY-GOALS.md) | `edd-commander-state`, `edd-ingest-api` |
| Powerplay pledge, rank and merit gains | [Powerplay](POWERPLAY.md) | `edd-commander-state`, `edd-ingest-api` |
| How much of the current system is surveyed | [system survey](SYSTEM-SURVEY.md) | `edd-commander-state`, `edd-ingest-api` |
| What a journal event kind is used for | [event table](JOURNAL-EVENT-SUPPORT.md) | `edd-commander-state` |
| Commodity buying, cargo, construction | [galaxy searches](GALAXY-SEARCH.md), [companion files](COMPANION-FILES.md), [construction](CONSTRUCTION-QUERIES.md) | `edd-galaxy-search`, `edd-files`, `edd-ingest-api` |
| Colony build order, links, outfitting, self-supply | [colonisation mechanics](COLONISATION.md), [planning skill](../.agents/skills/edd-colonisation/SKILL.md); personal state in ignored `.eddington/plans/` | Research plus Eddington observations; no exact production simulator |
| Helping or hindering powers and minor factions | [politics](POLITICS.md), [the pledge](POWERPLAY.md) | `edd-galaxy-search`, `apps/edd-ui` |
| Colonies section of the dashboard, its rules and their sources | [colony planner](COLONY-PLANNER.md) | Estimates from community numbers; plans belong to one account, or stay in the browser without accounts |
| Local PvE, rings and colony security | [bounty hunting](BOUNTY-HUNTING.md), [HIP 76875 objectives](plans/HIP-76875.md) | Distinguish observed RES, system security and market-link effects |
| System/body/material catalog | [catalog sample](CATALOG-SAMPLE.md), [material queries](MATERIAL-QUERY.md), [body reconciliation](BODY-RECONCILIATION.md) | `edd-catalog`, `edd-search`, `edd-sources` |
| Full dumps, EDDN, spool/replay | [galaxy sync](GALAXY-SYNC.md), [what rolling dumps add](SPANSH-CONTRIBUTIONS.md), [galaxy storage](design/GALAXY-STORAGE.md) | `edd-galaxy-sync`, `edd-galaxy-store` |
| Orbits and positions of bodies, orrery | [orbits of a system](design/GALAXY-ORBITS.md) | `edd-galaxy-search`, `apps/edd-ui` |
| Stations in space, ports on the ground, and the planet of a station | [where ports are](design/STATION-HOSTS.md) | `edd-galaxy-search`, `edd-galaxy-store`, `apps/edd-ui` |
| Systems missing from the records | [boxel gaps](BOXEL-GAPS.md) | `edd-galaxy-search` |
| Routes for a ship between two systems | [plot a route](ROUTES.md) | `edd-galaxy-search` |
| Slow queries, locks, unused indexes | [query performance](QUERY-PERFORMANCE.md) | `edd-galaxy-sync` |
| How often searches answer in full | [search requests](SEARCH-REQUESTS.md) | `edd-galaxy-search`, `edd-ingest-api` |
| Searches in the background and what is kept of them | [galaxy searches](GALAXY-SEARCH.md#search-in-the-background) | `edd-ingest-api`, `apps/edd-ui` |
| Which searches are known to be quick | [search qualification](SEARCH-QUALIFICATION.md) | `edd-galaxy-search` |
| Which searches people without an account may run | [public search](PUBLIC-SEARCH.md) | `edd-ingest-api` |
| Bounded prepared imports/hydration | [source contract](SOURCE-CONTRACT.md), [prepared format](PREPARED-SOURCE-FORMAT.md), [BroadScan](BROAD-SCAN.md), [cache](CACHE-CONTROLLER.md) | `edd-importer`, `edd-ingestion`, `edd-cache` |
| Stars without a scan on the map | [exploration potential](EXPLORATION-POTENTIAL.md) | `edd-galaxy`, `edd-galaxy-sync`, `apps/edd-ui` |
| Estimates of missing systems, boxel by boxel | [boxel estimates](BOXEL-ESTIMATES.md), [on the map](EXPLORATION-POTENTIAL.md) | `edd-galaxy-search`, `apps/edd-ui` |
| Tours for the time that a player has | [Grand Tour](GRAND-TOUR.md) | `edd-galaxy-search`, `edd-ingest-api`, `apps/edd-ui` |
| Trips through known survey targets | [expedition planner](EXPEDITION-PLANNER.md) | `apps/edd-ui` |
| Aims, trail and progress of a trip, and what it added to the public records | [expedition progress](EXPEDITION-PROGRESS.md) | `edd-commander-state`, `edd-ingest-api`, `apps/edd-ui` |
| API/MCP behavior and authorization | [Several commanders](COMMANDERS.md), [in one database](COMMANDER-DATABASE.md), [MCP bridge](MCP-BRIDGE.md), [reader scope](READER-SCOPE.md), [crate boundaries](CRATE-BOUNDARIES.md) | `edd-ingest-api`, `edd-mcp-server` |
| Bookmarks of a player | [bookmarks](BOOKMARKS.md) | `edd-accounts`, `edd-ingest-api`, `apps/edd-ui` |
| Whom a commander supports and opposes | [the list](STANCES.md) | `edd-accounts`, `edd-ingest-api`, `apps/edd-ui` |
| Saved colony plans | [colony planner](COLONY-PLANNER.md#who-sees-a-plan-and-where-it-is-kept) | `edd-accounts`, `edd-ingest-api`, `apps/edd-ui` |
| Accounts, passkeys and sessions | [accounts](ACCOUNTS.md) | `edd-accounts`, `edd-ingest-api`, `edd-ui` |

## Two storage contexts

**Material catalog, implemented here:** `edda_catalog` has permanent system/body
identities, a separate XYZ positions table with a 3D cube GiST index, retained
source observations/materials and explicit coverage/tier state. Prepared imports
and cache hydration feed it. Its coverage is independent of the galaxy store.

**Galaxy:** the PostgreSQL schema `galaxy` holds everything public that dumps and
EDDN messages report, in typed tables with one set of rules for a merge.
[Galaxy storage](design/GALAXY-STORAGE.md) describes them. The
[model crate](../edd-galaxy-model) has the names, codes and units, and
[reads both sources](design/GALAXY-SOURCES.md) into them. The
[store crate](../edd-galaxy-store) is the only writer, and the
[search crate](../edd-galaxy-search)
[answers questions](design/GALAXY-STORAGE.md#searches). None of them reads the
private `Market.json` history. The schema `edda_galaxy` beside it has only the
[state of the programs](../edd-galaxy/README.md): import progress, coverage,
worker status, query performance and the map tiles.

## Evidence discipline

Use source observation time for age; receipt, import, access and artifact download
times answer different questions. Keep missing, unknown, explicit empty and
observed zero distinct. Use world plus lossless game identity; a body ID is scoped
to its system and names may be ambiguous. Do not cast u64 addresses through signed
integers or JavaScript numbers.

Code and migrations establish implemented behavior; focused tests establish what
was verified; receipts establish recorded progress; bounded live reads establish
what the selected running service currently returns. When they disagree, report
the mismatch and its scope. Old specs contain historical statements; read their
dates and component scope before applying them.
No result is evidence of a complete galaxy, guaranteed stock or a confirmed farm.

## Verification

Documentation/skill changes: validate local links, skill frontmatter and
`git diff --check`; no application restart is needed. For Rustdoc, follow the
[human Rustdoc review checklist](HUMAN-RUSTDOC-REVIEW.md), one crate or module at
a time.

Rust changes: run `cargo fmt --all`, focused tests and scoped Clippy. The checked-in
`scripts/verify.py` defines `boundaries`, `fast`, `database`, `roles` and `platform`
lanes. Inspect a lane before running it: ordinary MCP proofs also launch fixture
servers; the database lane starts owned children/clusters. Follow the
server ownership rule and task-specific consent. Never select `edda-dev` as an
integration-test scratch database. See [Rust verification](RUST-VERIFICATION.md).

When handing off, state checkout/commit, changed behavior, verification and its
limits, and any remaining operator restart/migration. Do not copy stale process
IDs, approval grants or task-specific agent coordination into durable instructions.
