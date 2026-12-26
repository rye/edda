# Data model and processing map

Follow linked code and subsequent migrations for exact constraints.

## Prepared public material catalog

Spansh/EDSM input → `edd-sources` normalization → `edd-importer` prepared
manifest/JSONL → `edd-ingestion` registration/leased import → `edd-catalog`
observations → `edd-search` → API/MCP. `edd-cache` handles interest, retention
and bounded demand; a hydration receipt is intent rather than returned data.

Key relations begin in `migrations/0001_sample_catalog.sql`, with later revisions
and coverage/retention contracts applied additively:

- `edda_catalog.system_catalog`: internal identity, lossless `NUMERIC(20,0)` game
  address and name. `system_positions` stores XYZ and a 3D cube GiST index.
- `body_catalog`: internal identity and unique system-scoped `game_body_id`;
  optional unsigned body address is distinct from that ID.
- `source_artifact`, `system_source`, `body_observation` and
  `body_material_observation`: source/revision evidence and composition. Keep
  landability and materials joined to the same observation.
- `source_system_coverage`, catalog generation, detail tiers and retention state
  describe availability independently of the identity map. Inspect current Rust
  selection/read code and all later migrations before changing the winner view.

Read [source contracts](SOURCE-CONTRACT.md) for provider revisions/units and
[body reconciliation](BODY-RECONCILIATION.md) for selected observations. EDSM
public coordinates do not inherit a body wrapper's date. Spansh arrival-distance
unit uncertainty is deliberately retained as unknown by the corrected adapter.
Do not bypass revision policy to make a result appear populated.

## Public galaxy and market store

[Galaxy storage](design/GALAXY-STORAGE.md) describes the schema `galaxy`: one typed
row per system, body, ring and station, and one per commodity at a station.

- `edd-galaxy-model` reads a Spansh record or an EDDN message into one report
  about a system, in Eddington's own units and codes. What has no place in the model
  goes to `galaxy.unmapped_fact`.
- `edd-galaxy-store` merges reports. Facts come in groups with one time and
  source each, and a newer report replaces a group that it has completely. Missing
  values never erase known ones. Inspect `edd-galaxy-store/src/merge.rs` before
  changing this.
- `edd-galaxy-sync` downloads dumps, captures messages in a SQLite spool, and
  merges both. Work is committed before its progress is published. Capture goes on
  while merging waits. See [sync](GALAXY-SYNC.md) for ACK, replay and held messages.
- `edd-galaxy-search` only reads.

None of these reads private companion history. A market keeps its ID when its
carrier moves, and its stock must belong to a consistent position and time.
Unknown stock is not observed zero.

## Private commander pipeline

Windows `edd-collector` → unchanged journal lines / companion snapshots →
authenticated `edd-ingest-api` → archive plus commander reducer / `edd-files`
→ bounded reader API/MCP. The server owns parsing and authoritative reduction;
the collector is transport, not an alternate source of calculated inventory.

Raw archive authority, optional SQL metadata/mirror and active commander state
are distinct. `edd-commander-state` is pure reduction; `edd-journal-archive`
owns format/codec, while workflow callers own storage and publication policy.
See [crate boundaries](CRATE-BOUNDARIES.md),
[private projection](PRIVATE-JOURNAL-PROJECTION.md) and
[commander checkpoints](COMMANDER-CHECKPOINTS.md). In a database with
[several commanders](COMMANDER-DATABASE.md) every row of `edda_commander` has the
commander's `profile_id` in its keys, and the views under the old table names show one
commander.

Companion latest state is latest received, not necessarily latest game-observed.
Immutable `Market.json` history is digest keyed and indexed by stable market ID
and original game timestamp. Query it with `list_market_snapshots` then
`get_game_file` by snapshot ID. Depot reports are another private historical
projection, not a public stock source. Source age, receipt age, sequence continuity
and parser recognition answer different questions.
