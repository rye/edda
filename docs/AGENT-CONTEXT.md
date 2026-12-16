# Agent context

This is the small entry point for this checkout, updated on 2026-11-09 for
consolidation into main. It routes to maintained contracts rather than replacing
them.
The [dataset inventory](DATASETS.md) records dated local evidence; the
[scaffolding analysis](AGENT-SCAFFOLDING.md) explains the conversation findings.

The user's durable [HIP 76875 system plan](plans/HIP-76875.md) records station
selections, reserved sites and current development priorities. Read it before
recommending further colony construction. Transient observations remain in
ignored `.edda/plans/`.

## Choose the relevant context

| Task | Start with | Implementation owner |
| --- | --- | --- |
| Current commander, inventory, body context | [private reads](PRIVATE-READ-CONTRACTS.md), [freshness](PRIVATE-FRESHNESS.md) | `edda-commander`, `edda-commander-state`, `edda-body-context` |
| Unsold scans and samples, exploration sales | [unsold data](UNSOLD-DATA.md) | `edda-commander-state`, `edda-ingest-api` |
| Owned ships, loadouts, stored modules | [owned ships](OWNED-SHIPS.md) | `edda-commander-state`, `edda-ingest-api` |
| Open and recently ended missions | [missions](MISSIONS.md) | `edda-commander-state`, `edda-ingest-api` |
| What a journal event kind is used for | [event table](JOURNAL-EVENT-SUPPORT.md) | `edda-commander-state` |
| Commodity buying, cargo, construction | [galaxy searches](GALAXY-SEARCH.md), [companion files](COMPANION-FILES.md), [construction](CONSTRUCTION-QUERIES.md) | `edda-galaxy`, `edda-files`, `edda-ingest-api` |
| Colony build order, links, outfitting, self-supply | [colonisation mechanics](COLONISATION.md), [planning skill](../.agents/skills/edda-colonisation/SKILL.md); personal state in ignored `.edda/plans/` | Research plus Edda observations; no exact production simulator |
| Local PvE, rings and colony security | [bounty hunting](BOUNTY-HUNTING.md), [HIP 76875 objectives](plans/HIP-76875.md) | Distinguish observed RES, system security and market-link effects |
| System/body/material catalog | [catalog sample](CATALOG-SAMPLE.md), [material queries](MATERIAL-QUERY.md), [body reconciliation](BODY-RECONCILIATION.md) | `edda-catalog`, `edda-search`, `edda-sources` |
| Full dumps, EDDN, spool/replay | [galaxy sync](GALAXY-SYNC.md), [galaxy crate](../edda-galaxy/README.md) | `edda-galaxy-sync`, `edda-galaxy` |
| Slow queries, locks, unused indexes | [query performance](QUERY-PERFORMANCE.md) | `edda-galaxy-sync` |
| Tiered V1 system residency | [residency runbook](GALAXY-TIERED-RESIDENCY.md) | `edda-galaxy`, `edda-galaxy-sync` |
| Bounded prepared imports/hydration | [source contract](SOURCE-CONTRACT.md), [prepared format](PREPARED-SOURCE-FORMAT.md), [BroadScan](BROAD-SCAN.md), [cache](CACHE-CONTROLLER.md) | `edda-importer`, `edda-ingestion`, `edda-cache` |
| API/MCP behavior and authorization | [MCP bridge](MCP-BRIDGE.md), [reader scope](READER-SCOPE.md), [crate boundaries](CRATE-BOUNDARIES.md) | `edda-ingest-api`, `edda-mcp-server` |

## Three storage contexts

**Material catalog, implemented here:** `edda_catalog` has permanent system/body
identities, a separate XYZ positions table with a 3D cube GiST index, retained
source observations/materials and explicit coverage/tier state. Prepared imports
and cache hydration feed it. Its coverage is independent of the galaxy store.

**Retained galaxy store, implemented here:** `edda_galaxy` retains selected whole
systems in gzip `bytea` batches, with address-to-chunk membership and an independent
JSONB entity/evidence projection for EDDN. Sync admission
uses an immutable inclusive axis-aligned box or an explicit galaxy-wide scope.
Searches of markets and stations read the typed schema instead, and do not join
the private `Market.json` history. [Galaxy storage](design/GALAXY-STORAGE.md) says what each table
holds and describes the typed schema that replaces them. The
[model crate](../edda-galaxy-model) has its names, codes and units, and
[reads both sources](design/GALAXY-SOURCES.md) into them. The
[store crate](../edda-galaxy-store) creates, loads and merges the typed tables in
the PostgreSQL schema `galaxy`, and the [search crate](../edda-galaxy-search)
[answers questions](design/GALAXY-STORAGE.md#searches) from them. A sync root
[writes to one of the two](GALAXY-SYNC.md#choose-the-tables), and `configure-store`
changes which.

**Tiered V1, integrated opt-in implementation:** consult
[operator preparation](GALAXY-TIERED-V1-OPERATIONS.md) and the local
[contract](../edda-galaxy-contract/CONTRACT.md) and
[source mappings](../edda-galaxy-contract/SOURCE-MAPPINGS.md).
Code integration does not install schemas, load data or change the running
service. Legacy storage remains the default; tiered migration and reader selection
are explicit operations.

The recorded target is a dump-wide narrow world/system identity/name/XYZ index,
region-18 (Inner Orion Spur) details in spatial packed/unpacked storage, and a
single reconciled market query/store across dump, EDDN and normalized companion
market observations. Its recorded market pool is 1 GiB within the
236,990,713,146-byte overall ceiling. Region18-only indexing and full details were
subsequently discussed as a capacity alternative; that narrower indexing policy
is not implemented yet. These are design decisions, not evidence of a live load
or cutover. The market decision does not expose commander location, credentials
or arbitrary private companion envelopes. Existing EDDN admission
must not silently widen when a global directory is added.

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
`git diff --check`; no application restart is needed.

Rust changes: run `cargo fmt --all`, focused tests and scoped Clippy. The checked-in
`scripts/verify.py` defines `boundaries`, `fast`, `process`, `postgres` and `platform`
lanes. Inspect a lane before running it: ordinary MCP proofs also launch fixture
servers; the process/PostgreSQL lanes start owned children/clusters. Follow the
server ownership rule and task-specific consent. Never select `edda-dev` as an
integration-test scratch database. See [Rust verification](RUST-VERIFICATION.md).

When handing off, state checkout/commit, changed behavior, verification and its
limits, and any remaining operator restart/migration. Do not copy stale process
IDs, approval grants or task-specific agent coordination into durable instructions.
