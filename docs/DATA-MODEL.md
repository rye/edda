# Data model and processing map

Updated 2026-11-09 for consolidation into main. Follow linked code and
subsequent migrations for exact constraints. Tiered V1 code is included here;
its opt-in implementation is distinct from an installed or activated schema.

## Prepared public material catalog

Spansh/EDSM input → `edda-sources` normalization → `edda-importer` prepared
manifest/JSONL → `edda-ingestion` registration/leased import → `edda-catalog`
observations → `edda-search` → API/MCP. `edda-cache` handles interest, retention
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

## Retained public galaxy and market store

`edda-galaxy-sync` owns immutable acquisition, bounded Rust streaming, scope
selection, imports and the independent EDDN SQLite capture spool. Its parser
runs blocking decompression; async SQL ingestion commits before progress is
published. `scripts/galaxy-bootstrap.py` is supervision, not the bulk JSON parser.
EDDN capture can advance while projection is deferred. See
[sync](GALAXY-SYNC.md) for ACK/replay/quarantine rules.

`edda-galaxy` owns migrations 0036–0038 and reconciliation:

- `edda_galaxy.system_record_chunk`: bounded gzip `bytea` payload, hash, size, entry
  and reference counts; EXTERNAL storage avoids recompression by PostgreSQL.
- `system_record_location`: lossless decimal address → chunk hash and ordinal. These
  source-order batches are not spatial octree cells. Retained bodies remain
  inside the compressed records rather than becoming one entity row per body.
- `entity`: world/kind/key identity, JSONB facts and compact field provenance.
  `evidence` retains source, observed time, receipt time and references.
- The current system spatial index uses XY point GiST with Z/exact-distance
  filtering in queries. This differs from the material catalog's cube index.

Missing/null updates preserve known facts; independent nested observation times
and deterministic equal-time tie rules govern reconciliation. Inspect
`edda-galaxy/src/{lib,chunks}.rs` before changing those semantics.
`find_commodity` uses this store's station/market projection and does not read
private companion history. Market identity survives carrier moves; stock must
belong to a consistent station position/time. Unknown stock is not observed zero.
Read [the galaxy crate](../edda-galaxy/README.md) and
[galaxy query contract](GALAXY-QUERY.md). `find_station` uses the same live
system and station identity projection. It reads the winning capability
fields and their individual observation clocks.

## Private commander pipeline

Windows `edda-collector` → unchanged journal lines / companion snapshots →
authenticated `edda-ingest-api` → archive plus commander reducer / `edda-files`
→ bounded reader API/MCP. The server owns parsing and authoritative reduction;
the collector is transport, not an alternate source of calculated inventory.

Raw archive authority, optional SQL metadata/mirror and active commander state
are distinct. `edda-commander-state` is pure reduction; `edda-journal-archive`
owns format/codec, while workflow callers own storage and publication policy.
See [crate boundaries](CRATE-BOUNDARIES.md),
[private projection](PRIVATE-JOURNAL-PROJECTION.md) and
[commander checkpoints](COMMANDER-CHECKPOINTS.md).

Companion latest state is latest received, not necessarily latest game-observed.
Immutable `Market.json` history is digest keyed and indexed by stable market ID
and original game timestamp. Query it with `list_market_snapshots` then
`get_game_file` by snapshot ID. Depot reports are another private historical
projection, not a public stock source. Source age, receipt age, sequence continuity
and parser recognition answer different questions.

## Tiered V1 implementation and activation boundary

`edda-galaxy-contract/{CONTRACT.md,SOURCE-MAPPINGS.md}` govern this
implementation. Building it does not execute its migrations or activate tiered
reads.

The recorded direction separates a dump-wide permanent world/address/name/XYZ
directory, mutable metadata, spatial packed/unpacked regional details and market
storage with its own lifecycle. Initial details select region 18. Region18-only
indexing is a proposed capacity alternative, not the implemented dump-wide index
policy. All normalized
market observations use one reconciliation/query path, including companion market
facts, with one 1 GiB pool. Raw commander envelopes retain their authorization.
Reconciliation precedes stock filtering and limiting, so newer zero stock cannot
be hidden behind an older positive-stock candidate.

Index and detail coverage stay separate; the global directory must not widen the
old EDDN admission resolver. Existing committed winners and source evidence must
survive representation transitions under a consistent read snapshot. Full-scale
capacity, operational backup/cutover and live activation require their own evidence.
See [agent context](AGENT-CONTEXT.md) and [datasets](DATASETS.md) before planning
an import or interpreting a scan as loaded data.
