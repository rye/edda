# Eddington — original galaxy intelligence technical specification
> Historical design input. The current [Eddington architectural boundary specification](specs/architecture/SPEC.md)
> and [component specs](specs/README.md) supersede conflicting initial scope and
> boundary decisions here. In particular, stations, markets, Powerplay and
> farming-site evidence/confirmation are deferred. Search may request bounded
> background hydration, while MCP retains read-only catalog SQL access.

## Technical design specification — v0.3

**Prepared:** 24 October 2026  
**Revised:** 24 October 2026 — compact coordinate index, commander-prioritized ingestion, hierarchical catalog and lifecycle policies  
**Status:** Proposed architecture; suitable for implementation planning  
**Primary stack:** Rust, PostgreSQL, Tokio, Axum, SQLx, `rmcp`  
**Deployment:** Windows journal collector; self-hosted PostgreSQL; remotely reachable MCP endpoint  
**First use case:** Find nearby, high-yield Grade 4 raw-material farming candidates, including Polonium, using both planetary data and the commander's live position.

### Revision notes (v0.3)

This revision supersedes v0.2 and commits to a **commander-first, multi-user-ready** architecture. It separates the immutable, narrow `system_positions` table and minimal `system_catalog` identity records from optional, evictable system/body/station details. It introduces a proper body tree; distinct station identity, location, state, and market observations; a two-window importer (source freshness vs geographic detail coverage); persistent priority work queues; and tier-specific expiration/eviction. The MVP's priority provider uses the **one configured commander's most recent confirmed position**, with interfaces and tenant keys designed for eventual aggregate demand from multiple commanders. Do not implement billing, multi-user fairness, or multi-tenant login for MVP.

Source caveat: Spansh bulk gzip is geo-**referenced** but not documented as geo-**seekable**. Initial extraction therefore uses a sequential scan; priority means **which parsed systems get expensive detail hydration and in what order staged work is executed**, not that the importer can jump past arbitrary gzip bytes. The derived spatial archive remains optional and must justify its size/cost.

---

## 1. Purpose and product definition

Build a personal, queryable *Elite Dangerous* galaxy data service that AI assistants and ordinary SQL clients can use. The application should combine:

1. **Public galaxy catalog:** discovered star systems, their galactic coordinates, known stars and bodies, surface properties, raw-material composition, and signals where reported.
2. **Curated observation catalog:** evidence-backed sites for crystalline shards, brain trees, and other material collection methods, including confidence, coordinates, material produced, and source URLs.
3. **Private commander context:** current system, ship/location context, plotted route where available, and engineering-material inventory, maintained by a Windows journal collector.
4. **Agent query interface:** read-only MCP tools for proximity searches, inspection, comparison, and safe, bounded analytical SQL.

The user should be able to ask:

- “Find landable planets with Polonium within 200 light-years of my current system.”
- “Among those, which have biological signals, volcanism, and low temperatures?”
- “Show *confirmed* Polonium crystalline-shard sites, not just candidate planets.”
- “Compare the environmental characteristics of confirmed crystalline-shard worlds.”
- “How much Polonium do I have, and which lower-grade raw materials could I get by trading it down?”
- “Find a group of nearby systems where I can collect several Grade 4 raw materials with minimal travel.”

The service provides **facts, candidates, and provenance**, not unsupported guarantees of material yield.

### 1.1 Non-goals for the first release

- Generating accurate jump routes or travel-time predictions; 3-D straight-line distance is not a substitute for a route planner.
- Discovering every actual star or planet in the game's procedurally generated galaxy. Only **publicly observed / reported** entities can be indexed.
- Automating ship flight, injecting game input, or modifying game files.
- Hosting a broad, multi-user social/community service.
- Providing an unrestricted SQL execution endpoint on the public Internet.
- Assuming that a biological signal means crystalline shards, or that planetary material percentage predicts crystalline-shard density.

### 1.2 Design principles

- Rust end to end; PostgreSQL as the queryable source of truth.
- Query **systems by galactic 3-D position** and join to bodies. A planet generally inherits the system's galactic position; surface latitude/longitude is a separate location system.
- Preserve **unknown**, **observed absent**, **candidate**, and **confirmed** as separate states.
- Keep every data record tied to a source and observation/import timestamp; distinguish observation time, ingestion time, refresh time, and usage time.
- Put the galactic GiST index on a **narrow positions-only relation**, so rebuilding it does not require scanning wide body/station/market tables.
- Treat permanent catalog identity, geographic coverage, mutable entity state, and high-volume historical observations as separate retention tiers.
- Initially prioritize a single configured commander; make priority calculation pluggable so future commanders share one galactic cache.
- Import data idempotently and incrementally; never require the entire dump in RAM.
- Pay the cost of scanning a compressed full dump **once per selected baseline/extraction job**, not once per user query. All interactive spatial filtering uses PostgreSQL indexes.
- Report **catalog coverage** independently from query results: absence of an imported body is not evidence that a body does not exist.
- Make SQL useful to the developer while exposing task-oriented MCP tools to agents.
- Minimize collection and transmission of personal journal data.

---

## 2. Verified external interfaces and key constraints

| Interface | Verified behavior / implication |
|---|---|
| **Spansh galaxy dumps** | `galaxy.json.gz` is an enormous all-*known*-bodies source, with 3-D coordinates per system. A documented consumer confirms it is a gzip-compressed **JSON array of system objects**, not a spatially indexed archive. Do not assume archive ordering permits geographic skipping. |
| **EDSM nightly dumps** | Includes a full coordinate-system dump, seven-day coordinate updates, and `bodies7days.json.gz`. The seven-day body dump is **not** a complete initial body catalog. The smaller coordinate catalog is useful before deciding to download Spansh's entire body-rich dump. |
| **Journal** | Windows Saved Games directory contains `Journal.*.log` as line-delimited JSON, and separately updated `Status.json`/`NavRoute.json`. Events such as `Location`, `FSDJump`, `Scan`, `MaterialCollected`, `MaterialTrade`, and `Materials` are relevant. |
| **Coordinates** | `StarPos: [x,y,z]` in light-years relative to Sol, where available. `SystemAddress`/ID64 is the primary cross-source identifier when populated. |
| **PostgreSQL** | `cube` and GiST support indexed 3-D nearest-neighbor queries with `<->` and bounding-box containment. Do **not** use `earthdistance`; galactic coordinates are not Earth surface coordinates. |
| **MCP in Rust** | Official `rmcp` SDK supports Tokio and Streamable HTTP, including Axum/Tower integration. |
| **ChatGPT connection** | The official documentation describes remote MCP server/plugin connections via the web interface, with feature permissions depending on account/workspace. Read-only tools are the target. Local-only servers need a supported tunnel or remote deployment. |

**Important sizing caveat.** Historical third-party measurements report approximately **113 GB compressed** for one source copy (not a current published guarantee), **481 GB uncompressed** and **161,064,963 star-system records** for a measured Spansh snapshot. A separate extractor reports roughly **4–5 hours** to scan a 113 GB compressed file on its hardware; a .NET parser benchmark reports ~41 minutes parsing an already-uncompressed file. These are **different workloads**, not interchangeable throughput promises. Confirm the current download size, record count, available disk, and measured end-to-end Rust/SQL throughput. Full PostgreSQL storage, indexes, WAL, archive, and backup space are additional costs. See §11.2.

Sources and exact URLs are collected in §16.

---

## 3. Architecture

```mermaid
flowchart LR
    S[Spansh full/rolling dumps] --> I[galaxy-importer · Rust]
    E[EDSM daily/7-day dumps] --> I
    C[Curated shard/brain-tree observations] --> I
    I --> P[(PostgreSQL)]
    P --> K[cache-controller · Rust]
    A --> K
    K -->|bounded, ranked hydration work| I
    I -.->|optional derived per-cell archive| X[Spatially partitioned archive]
    X -.->|later regional hydration| I

    J[Elite Dangerous Journal + Status + NavRoute] --> W[journal-agent · Rust on Windows]
    W -->|HTTPS authenticated event batches| A[ingest API · Axum]
    A --> P

    Q[ChatGPT / MCP client] <-->|MCP Streamable HTTP| M[mcp-server · Rust / rmcp]
    M -->|Read-only SQL / typed queries| P
    D[Developer psql / BI / tests] -->|Read-only or admin connection| P
```

### 3.1 Rust workspace layout

```text
elite-galaxy/
  Cargo.toml                      # workspace
  crates/
    domain/                       # canonical types, IDs, units, validation
    db/                           # SQLx queries, migrations, pooling
    source-spansh/                # gzip + streaming JSON-array parser and mapper
    source-edsm/                  # EDSM stream parser and mapper
    journal/                      # journal event parser + state reducer
    site-evidence/                # source-backed farming-site records
    spatial-archive/              # optional derived cell manifests and range readers
    cache-policy/                  # TTLs, demand scoring, eviction eligibility
    importer-queue/               # durable hydration/refresh work queue
    search/                       # proximity, filtering, ranking
    mcp-tools/                    # MCP tool contracts and implementations
  apps/
    galaxy-importer/              # scheduled/manual CLI
    cache-controller/             # periodic regional priority and retention planning
    journal-agent/                # Windows background service or tray-less app
    galaxy-api/                   # authenticated ingestion HTTP API
    mcp-server/                   # MCP Streamable HTTP endpoint
  migrations/
  fixtures/                       # realistic small redacted examples
  docs/
  docker-compose.yml
```

Keep the MCP service and ingestion API logically separate even if initially deployed in one process. This permits different auth scopes and scaling strategies.

### 3.2 Suggested dependencies

- Async/runtime: `tokio`, `futures`.
- HTTP: `axum`, `tower`, `reqwest`, `rustls`.
- DB: `sqlx` (Postgres pool and compile-time checked queries when possible).
- Serialization: `serde`, `serde_json`; decompression: `async-compression` or `flate2`.
- Import streaming: `BufReader` + gzip decoder + a **streaming JSON-array element visitor**, not `serde_json::from_reader` into an in-memory `Vec` for an entire galaxy dump. JSON Lines adapters are separate and used only when a source actually has that format. Keep buffers/batch sizes bounded.
- File watching: `notify`, plus periodic polling/rescan for correctness.
- MCP: `rmcp` official SDK with Streamable HTTP server feature.
- Diagnostics: `tracing`, `tracing-subscriber`, `metrics` or OpenTelemetry as warranted.
- CLI/config: `clap`, `config`/environment, `secrecy` for credentials.

Pin supported crate versions in `Cargo.lock`; source JSON schemas are versioned independently.

---

## 4. Data-model design

### 4.1 Catalog entities and lifecycle boundaries

A **position row is not a detailed system row**. Catalog identity and coordinates persist; descriptive and volatile records can be evicted without removing the point. Model these as normalized relations, not a single large JSON document.

| Entity | Identity and relationships | Lifetime / purpose |
|---|---|---|
| `system_catalog` | Small canonical `system_id` PK, optional unique game `SystemAddress`/ID64, canonical name and aliases | Permanent keyspace; stable lookup, even when details are evicted |
| `system_positions` | **One** `system_id` FK/PK + `x_ly`,`y_ly`,`z_ly`; no body/station fields | Permanent minimal Cartesian coordinates, GiST expression index |
| `system_details` | `system_id` FK/PK | Optional mutable exploration, political and system-level details; evictable |
| `bodies` | `body_id` PK + `system_id`, optional `parent_body_id`; unique `(system_id,game_body_id)` where known | Hydrated tree of stars, planets, moons and their attributes; keep parent references within same system |
| `body_materials`, `body_signals` | Body FK + material/feature keys | Stable-ish planetary observations; detail tier |
| `stations` | Persistent station identity key, optional `MarketID`, current system FK, optional orbiting body FK | Keep inexpensive identity/last-known location separate from changing station state; supports moving carriers |
| `station_state` | `station_id` FK/PK | Services, faction/control, economy and other observed state; evictable independently |
| `markets` | Stable `market_id` PK, station FK, external market key if available | Small location/identity link, not a copy of coordinates per commodity |
| `market_current`, `market_history` | Market FK + commodity; history additionally observation timestamp | Volatile current values and optional date-partitioned observations with short TTLs |
| `powerplay_state`, `faction_state` | System/faction, cycle/time, provenance | Source/cycle-specific state; independently expirable |
| `surface_sites` | UUID + body FK, material, surface lat/lon, evidence | Evidence-backed candidate/confirmed farming locations, with source and status |
| `source`, `source_snapshot`, `import_batch` | Provider and immutable artifact IDs | Provenance and reproducibility |
| `catalog_coverage` | Geographic region + detail tier + source/version | Proves what was actually hydrated; must not imply undiscovered bodies don't exist |
| `import_work_queue`, `data_tier_policy`, `detail_access_rollup` | System+tier, policy ID, coarse entity/activity key | Operational prioritization, retention, and cost observability |

**Naming convention:** SQL examples use plural `bodies` and `stations` but singular `system_catalog`/`system_positions`. Source-specific identifiers live in a separate alias mapping when a provider lacks ID64 or game BodyID. For a body-tree, validate parent belongs to the same system. An orbiting station may have `body_id = NULL`; it still belongs to its last-known system. Do not conflate `MarketID`, station identity, and body ID.

**Station/carrier movement:** A station identity is not defined by its system or name; if it moves (fleet carrier), update the *current location* and optionally append a movement observation. Historical market snapshots remain associated with the market's identity and observation time, not incorrectly reinterpreted as observations at its new location. For location-sensitive history queries, persist the system at observation time in the historical record or a validity-ranged station-location history.

### 4.2 Commander entities and cache interests

| Entity | Fields / design intent |
|---|---|
| `commander` | Internal stable ID, configured pseudonym, private account owner/credential scope |
| `commander_state` | Commander FK, last **confirmed** system ID/address and `StarPos`, optional body/ship, event and receipt time, confidence/staleness |
| `commander_material_inventory` | `(commander_id, material_id)` -> count and last authoritative snapshot time |
| `commander_route` | Optional NavRoute waypoints; never treated as confirmed location |
| `journal_event`, `journal_checkpoint` | Deduped event replay / collector file state with short retention |
| `commander_cache_interest` | Commander FK, center system/coordinates, observed-at, base radius, preferred/guaranteed-detail radius, max radius, priority weight, active/stale status |

The MVP stores **one** active `commander_cache_interest`. The journal's `FSDJump`/`Location` commits update it; a stale or offline journal does not silently redirect ingest to a planned target. Keep the commander key on demand records from day one, but permit only the configured commander to influence scheduling in the MVP. Private raw journal data is not used as public market telemetry without an explicit separate policy/consent.

For future shared use, a `PriorityProvider` reads one or many interest rows and produces bounded scores for system/tier requests. Identity, catalog and cache tables remain global; account authentication, quotas, billing, fair-share admission and aggregate demand can be added later without copying a database per player.

### 4.3 Spatial semantics

- **StarPos**: Cartesian coordinates in **light-years**, relative to Sol. Store `DOUBLE PRECISION` components only in `system_positions` and use a 3-D `cube(...)` **expression** GiST index. An indexed expression avoids storing a second point representation in the heap; check query/index-expression equality and benchmark tradeoffs.
- **Distance between systems**: Euclidean 3-D separation in ly, `sqrt((x1-x2)^2 + (y1-y2)^2 + (z1-z2)^2)`; cube `<->` computes this for point cubes.
- **Distance from arrival star to planet**: a *different* field, `arrival_distance_ls`, in light-seconds. Do not confuse it with inter-system distance.
- **Surface sites**: planetographic latitude and longitude in degrees; validate `-90≤latitude≤90`, `-180≤longitude≤180`; do not use them as galaxy positions.
- **Travel cost**: initially proximity only; later add FSD jump range, scoopability, permitted routes, arrival distance, and estimated surface-collection efficiency.

### 4.4 Missing and conflicting data

`NULL` means **not observed/not supplied**, not false. A planet without a `body_signal` row is **not proven signal-free**. Distinguish:

- `unknown`: no trustworthy observation.
- `reported_absent`: an explicit scan or trusted observation reports none, with date and scan context.
- `candidate`: environmental or signal evidence suggests a site may exist.
- `confirmed`: the feature/material was independently observed and a source is recorded.
- `disputed` / `stale`: contradicting reports or obsolete coordinates/mechanics.

Do not convert “biological signals present” directly into “crystalline shards confirmed.” A confirmed biological genus/feature must have specific evidence.

### 4.5 Regional coverage, hydration, and absence semantics

A geo-filtered extract must explicitly record what was **actually indexed**, independently of which bodies are found. Recommended coverage dimensions: `scope` (`all_known`, `bounding_cube`, `sphere`, `named_systems`), `volume`/bounds in light-years when applicable, `tier` (`system_coordinates`, `body_details`, `signals`, `curated_sites`), `source_snapshot`, `status` (`queued`, `scanning`, `complete`, `failed`, `stale`), and `completed_at`. Coverage is always **relative to that provider's observed snapshot**, not the entire procedurally generated game galaxy.

For a new region, an empty body search can mean **no cataloged matches in a scanned region** or **body details never imported**. MCP tools must make this distinction machine-readable. Store permanent identity/coordinate-only systems even if `system_details`, bodies, stations, and markets are not hydrated. Eviction downgrades coverage to `unhydrated`/`evicted` for the impacted tier; a previously completed source scan is still recorded separately as an import fact. Region hydration after the first pass requires either another full compressed-dump scan, a suitably scoped external API/dataset, or the optional derived regional archive in §7.6.

### 4.6 Provenance/merge strategy

For each provider-facing attribute preserve `source`, `observed_at`, `imported_at`, provider entity ID, and optional raw record hash. For frequently contested fields (signals and site identifications), preserve source-specific observations rather than destructive overwrite. Implement a deterministic canonical projection favoring: verified observation specificity, reliable newer scans, source completeness, and documented data quality; surface conflicts to querying agents. Source priority alone must not turn older observations into absolute truth.

---

## 5. PostgreSQL schema — reference DDL

This is a **reference layout** rather than a fully deployable migration. Keep `system_positions` skinny and build only its point index in the coordinate phase. Retain permanent `system_catalog` records for names/IDs. Wide and mutable detail rows live elsewhere and can be deleted without touching the GiST index. The game's unsigned 64-bit identifiers may require `NUMERIC(20,0)`; benchmark against signed `BIGINT` only after checking actual ranges.

```sql
CREATE EXTENSION IF NOT EXISTS cube;

CREATE TABLE system_catalog (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    system_address NUMERIC(20,0) UNIQUE,
    canonical_name TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX system_catalog_name_idx ON system_catalog (lower(canonical_name));

CREATE TABLE system_positions (
    system_id BIGINT PRIMARY KEY REFERENCES system_catalog(id) ON DELETE RESTRICT,
    x_ly DOUBLE PRECISION NOT NULL,
    y_ly DOUBLE PRECISION NOT NULL,
    z_ly DOUBLE PRECISION NOT NULL
);
-- Expression index: no generated cube column in the table heap.
CREATE INDEX system_positions_gist ON system_positions
    USING gist (cube(ARRAY[x_ly, y_ly, z_ly]));

-- Optional system metadata can be evicted independently of the point index.
CREATE TABLE system_details (
    system_id BIGINT PRIMARY KEY REFERENCES system_catalog(id) ON DELETE CASCADE,
    primary_star_class TEXT,
    government TEXT,
    allegiance TEXT,
    population NUMERIC(20,0),
    source_id TEXT,
    observed_at TIMESTAMPTZ,
    refreshed_at TIMESTAMPTZ,
    last_detail_access_bucket TIMESTAMPTZ
);

CREATE TABLE bodies (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    system_id BIGINT NOT NULL REFERENCES system_catalog(id),
    game_body_id INTEGER,
    name TEXT NOT NULL,
    parent_body_id BIGINT,
    body_type TEXT,
    planet_class TEXT,
    landable BOOLEAN,
    arrival_distance_ls DOUBLE PRECISION,
    surface_temperature_k DOUBLE PRECISION,
    volcanism TEXT,
    atmosphere_type TEXT,
    observed_at TIMESTAMPTZ,
    refreshed_at TIMESTAMPTZ,
    UNIQUE (id, system_id),
    UNIQUE (system_id, game_body_id),
    FOREIGN KEY (parent_body_id, system_id)
       REFERENCES bodies (id, system_id) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX bodies_by_system ON bodies(system_id);
CREATE INDEX bodies_by_parent ON bodies(system_id, parent_body_id);
CREATE INDEX bodies_candidate ON bodies(system_id, landable, surface_temperature_k);

CREATE TABLE material (
    id SMALLINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    material_key TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    category TEXT NOT NULL,
    grade SMALLINT,
    trade_family TEXT
);
CREATE TABLE body_materials (
    body_id BIGINT NOT NULL REFERENCES bodies(id) ON DELETE CASCADE,
    material_id SMALLINT NOT NULL REFERENCES material(id),
    percent DOUBLE PRECISION NOT NULL CHECK (percent BETWEEN 0 AND 100),
    observed_at TIMESTAMPTZ,
    source_id TEXT NOT NULL,
    PRIMARY KEY (body_id, material_id)
);
CREATE INDEX body_material_by_material ON body_materials(material_id, body_id);

-- Stations outlive state snapshots; carriers can change their current system.
CREATE TABLE stations (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    provider_station_key TEXT,
    display_name TEXT,
    station_type TEXT,
    current_system_id BIGINT REFERENCES system_catalog(id),
    current_body_id BIGINT REFERENCES bodies(id) ON DELETE SET NULL,
    last_location_observed_at TIMESTAMPTZ,
    UNIQUE (provider_station_key)
);
CREATE INDEX station_current_system ON stations(current_system_id);

CREATE TABLE station_state (
    station_id BIGINT PRIMARY KEY REFERENCES stations(id) ON DELETE CASCADE,
    services JSONB,
    economy TEXT,
    controlling_faction TEXT,
    source_id TEXT,
    observed_at TIMESTAMPTZ,
    refreshed_at TIMESTAMPTZ
);
CREATE TABLE markets (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    station_id BIGINT NOT NULL REFERENCES stations(id) ON DELETE CASCADE,
    game_market_id NUMERIC(20,0) UNIQUE
);
CREATE INDEX markets_station ON markets(station_id);

CREATE TABLE commodity (
    id INTEGER GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    commodity_key TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL
);
CREATE TABLE market_current (
    market_id BIGINT NOT NULL REFERENCES markets(id) ON DELETE CASCADE,
    commodity_id INTEGER NOT NULL REFERENCES commodity(id),
    buy_price BIGINT,
    sell_price BIGINT,
    supply BIGINT,
    demand BIGINT,
    observed_at TIMESTAMPTZ NOT NULL,
    refreshed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    source_id TEXT NOT NULL,
    PRIMARY KEY (market_id, commodity_id)
);
CREATE INDEX market_current_observed ON market_current(observed_at);

-- Optional history partitioned by observation time; require time in PK.
CREATE TABLE market_history (
    market_id BIGINT NOT NULL,
    commodity_id INTEGER NOT NULL,
    observed_at TIMESTAMPTZ NOT NULL,
    system_id_at_observation BIGINT,
    buy_price BIGINT,
    sell_price BIGINT,
    supply BIGINT,
    demand BIGINT,
    source_id TEXT NOT NULL,
    PRIMARY KEY (market_id, commodity_id, observed_at)
) PARTITION BY RANGE (observed_at);
-- Create date partitions in migrations, e.g. monthly; no default partition
-- until explicit policy for late historical records is implemented.

CREATE TABLE import_work_queue (
    system_id BIGINT NOT NULL REFERENCES system_catalog(id) ON DELETE CASCADE,
    detail_tier TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN
      ('queued','leased','complete','failed','deferred')),
    priority_score DOUBLE PRECISION NOT NULL DEFAULT 0,
    priority_reason TEXT,
    source_snapshot_id TEXT,
    requested_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    lease_until TIMESTAMPTZ,
    retry_after TIMESTAMPTZ,
    last_completed_at TIMESTAMPTZ,
    PRIMARY KEY (system_id, detail_tier)
);
CREATE INDEX import_work_priority ON import_work_queue
 (priority_score DESC, requested_at) WHERE status = 'queued';
```

**Required additional migrations:** `body_signals`, `surface_sites`, `source`/`source_identifier`, `source_snapshot`, `import_batch`, `catalog_coverage`, `commander`/`commander_state`/`commander_cache_interest`, `station_location_history` (when carrier history is needed), `powerplay_state`, `faction_state`, `data_tier_policy`, and coarse `detail_access_rollup`. Define foreign keys and cascades by tier: evict body rows with their materials/signals, **but never cascade from details into `system_catalog` or `system_positions`**. Before deleting a body referenced by a surface site or station, either preserve a stable external body reference/compact stub or mark it pinned. Decide this explicitly in the eviction plan; do not let a cascading delete silently discard verified evidence.

**Market interpretation:** `market_current` is one current projection per `(market,commodity)`, not a history log. Snapshot replacement must handle missing commodities **only when** the upstream message is explicitly a complete market snapshot; partial observations must not erase unseen entries. `market_history` is optional and append-only by source observation, with dedup/version policy. Partition retention drops completed old partitions; dropping partitions is not the same as dropping market/station identities. Market searches join `markets → stations → system_positions`; do not copy the 3-D point into every commodity row. Cross-system carrier moves require `system_id_at_observation` for spatial historical analysis.

## 6. Nearby-search query design

### 6.1 Why `cube` + GiST

Perform 3-D proximity pruning over the **narrow `system_positions` table** before joining mutable details. The GiST index is built on the exact `cube(ARRAY[x_ly,y_ly,z_ly])` expression. No body or station row is read while rebuilding that index.

**Example: nearby landable Polonium-bearing bodies** (SQLx parameters, using a point CTE to avoid mismatched query expressions):

```sql
WITH p AS MATERIALIZED (
  SELECT sp.system_id,
         cube(ARRAY[sp.x_ly,sp.y_ly,sp.z_ly]) AS point,
         cube(ARRAY[sp.x_ly,sp.y_ly,sp.z_ly]) <->
             cube(ARRAY[$1::float8,$2::float8,$3::float8]) AS distance_ly
  FROM system_positions sp
  WHERE cube(ARRAY[sp.x_ly,sp.y_ly,sp.z_ly]) <@
        cube_enlarge(cube(ARRAY[$1::float8,$2::float8,$3::float8]),
                     $4::float8, 3)
)
SELECT sc.canonical_name AS system_name, b.name AS body_name,
       p.distance_ly, bm.percent AS polonium_percent,
       b.surface_temperature_k, b.volcanism, b.arrival_distance_ls
FROM p
JOIN system_catalog sc ON sc.id = p.system_id
JOIN bodies b ON b.system_id = p.system_id
JOIN body_materials bm ON bm.body_id = b.id
JOIN material m ON m.id = bm.material_id
WHERE p.distance_ly <= $4::float8
  AND b.landable IS TRUE
  AND m.material_key = 'polonium'
ORDER BY p.distance_ly, bm.percent DESC
LIMIT 50;
```

The bounding cube is indexed; the exact spherical radius check removes false positives. `EXPLAIN (ANALYZE, BUFFERS)` must prove GiST usage on realistic catalogs. This CTE is illustrative; PostgreSQL may choose different plans, and a material-first plan can be faster for some selectivities. KNN uses `ORDER BY cube(ARRAY[x_ly,y_ly,z_ly]) <-> constant_point LIMIT n`; do not assume that an aliased CTE-computed value automatically retains index KNN optimization. Material and station searches share the same narrow point relation.

### 6.2 Query capabilities

- `radius_ly`, material, min_percent, landable, temperature range, volcanism present/type, atmospheric properties, minimum/maximum arrival distance, signal category, confirmed-site requirement, confidence threshold.
- `center`: explicit system/address/coordinates OR private current commander state. An explicit center overrides current position.
- Return distance, observed material percentage, site status, last observed, provider, and data coverage flag.
- Default radius: configurable, e.g. 100 ly; hard upper bound for interactive searches unless user opts into extensive analysis.
- Separate **candidate search** from **confirmed site search**; avoid a combined result that implies evidence not present.
- Stable pagination/cursors, bounded result counts, typed filters, and normalized units.
- For exploratory correlation queries, expose aggregated observations and sample counts, with explicit selection bias: community-reported sites are not a randomized sample of all planets.

### 6.3 Ranking policy

Do **not** score “best Polonium location” using material percentage alone. Suggested configurable ranking:

1. Confirmed site that yields the target material.
2. Evidence freshness/reliability, known harvesting ease and quantity where measured.
3. Total travel effort: jumps/system distance + arrival-star supercruise distance + expected surface time.
4. Presence of additional desired Grade 4 materials/sites in nearby systems.
5. If no confirmed site, candidate habitat/signal evidence, then conventional prospecting percentage.

Every ranking result should carry `reason_codes`, a textual explanation, and a `confidence`/coverage indicator. **Estimated yield/hour** must remain unavailable until supported by recorded collection observations or a calibrated model.

---

## 7. Public-data ingestion and spatial indexing

### 7.1 Source data is geo-referenced, not spatially seekable

Spansh includes star-system Cartesian galactic positions (`coords.x/y/z`, measured in light-years, where available) and system/body identity. Individual bodies can therefore be **located** through their parent system. This is distinct from how the download itself is organized:

- `galaxy.json.gz` is documented by a third-party parser as a gzip-compressed **single JSON array** with a star-system object per element (not JSON Lines). The parser consumes consecutive objects without materializing the entire array.
- **No supported source-file spatial index, geographic sort-order guarantee, or random-access sidecar has been identified.** Do not design geographic seeking into this file based on an assumption of name or coordinate ordering.
- Ordinary gzip is effectively a sequential decompression stream for this workload; a compressed byte offset cannot be treated as an independent JSON record offset. Range requests alone do not solve record-level geographic seeking.
- Consequently, filtering 200 light-years around the commander directly from the source requires a **full decompression/parse pass** over the full dump *for that extraction*. Filtering happens after each system's `coords` is read.
- Once imported, **queries never rescan the dump**: `system_positions` + an expression GiST index provides spatial pruning; body, station and material predicates run against the matching systems.

This one-time (or deliberately repeated) sequential pass is a batch-ingestion cost, **not** an interactive MCP query cost.

### 7.2 Import modes and when a full scan is needed

| Mode | Source and work | Persistent result | Important limitation |
|---|---|---|---|
| **Coordinate-first MVP** | Import EDSM's smaller full coordinate dump or a documented Spansh systems-only variant | Galaxy-wide known-system IDs/names/positions, GiST index | Bodies/materials are not universally available; results must show partial coverage |
| **Regional body extract** | Stream one full Spansh `galaxy.json.gz` and keep body records only inside selected spherical/cubic regions or explicit IDs | Normalized bodies/materials for selected regions | One full download/decompression/scan may still be necessary to select a small region |
| **Full known-body baseline** | Stream full Spansh and retain all fields we actually need | Queryable all-known-bodies catalog at snapshot time | Potentially hundreds of GB, heavy WAL/index/backup costs |
| **Rolling refresh** | Consume appropriate Spansh period slices (e.g. `galaxy_1month` if currently offered), EDSM 7-day data, or later EDDN feed | Idempotent updates to existing keys and new reported systems/bodies | A rolling time-window dump is **not automatically CDC** and may not enumerate deletes |
| **Later region expansion** | Prefer a prebuilt archive (§7.6), documented scoped provider API, or another deliberate full-pass extract | Additional regions marked hydrated | Cannot cheaply seek a previously unindexed sector inside plain full `.gz` |

**Default recommendation:** Coordinate-first MVP plus a commander-centered regional body catalog. Importing all reported coordinates is different from retaining expensive body and market details. Select all known high-interest regions in the same full pass; track source window and geographic hydration window **independently**. The configured commander drives priority initially, but work-queue schema remains global.

### 7.3 Streaming Rust importer — execution plan and priority semantics

A sequentially compressed JSON array cannot be traversed in order of distance from the commander. Distinguish the **source-read order** (forced sequential) from the **work-execution order** (our ranked durable queue). The importer cannot defer parsing the outer system wrapper based on unknown coordinates; it can avoid costly normalization and database hydration after it reads the coordinates.

```text
Pinned full or rolling Spansh / EDSM artifact
    -> bounded HTTP/file reader and gzip decompressor
    -> one-system-at-a-time JSON-array parser
    -> normalize stable IDs + 3-D coordinates
       -> bulk COPY/upsert system_catalog + system_positions (permanent)
       -> evaluate active priority windows for that snapshot
            -> near/pinned: bounded detail staging or immediate bulk hydration
            -> far/low priority: discard expensive detail after inspection
            -> optional: archive selected compressed regional records by cell
    -> durable import_work_queue (system_id, detail_tier, priority, source)
    -> detail workers order eligible staged work by priority and capacity
    -> FK-safe bulk merge to system_details, bodies, stations and states
    -> mark coverage/observations at their appropriate source snapshot
```

**Two independently moving windows:**

1. **Source freshness window** (`source_snapshot`/`import_batch`): last successful full baseline, overlapping rolling provider updates (7-day, one-month or actual published schedules), and the *high-water mark* of observations incorporated. Source updates may modify any region. Their cadence is a provider capability, not necessarily a game-week cycle.
2. **Geographic detail window** (`commander_cache_interest`, `catalog_coverage`): radius and falloff around the journal-confirmed commander, plus explicit pins. It shifts when the commander moves. Nearby systems have stronger hydration/retention priority; coordinate identity remains galaxy-wide. Coverage status is tracked per tier and per source snapshot.

**Ingestion profiles:**

- **MVP, low disk:** Use one-pass streaming filtering: persist all available coordinates, hydrate detailed records near the frozen commander center(s), and discard other parsed detail. Priority is an **admission filter**, not deferred processing of inaccessible source records. Expansion later requires a scoped provider query, a new full scan, or a derived archive.
- **Higher-throughput:** Stage selected candidate records in a bounded disk spool keyed by `(snapshot_id, system_id)`; write compact queue metadata and process staged near/far work by decreasing score. Cap spool size and refuse to pretend un-staged far records can be loaded from already-consumed gzip.
- **Optional geographically seekable archive:** After a full scan, write per-cell compressed shards and a cell manifest. Then the queue can hydrate arbitrary regions without another full Spansh pass. Archive storage competes with PostgreSQL and backups; enable only after measuring its value.

**Import procedure:**

1. Record immutable source filename, URL, date/window, digest, schema revision, processing parameters and all geographic windows selected for the run. Freeze a consistent priority snapshot for the source pass, or change only at documented batch checkpoints; update future queue scores as the commander moves.
2. Stream the gzip JSON array with a Serde element visitor. Avoid `Vec<EntireGalaxy>` and uncompressed temp copies. Support per-system bounded memory, graceful oversized-record handling and provider-specific JSON schemas.
3. For every valid-position system, `COPY`/upsert stable identities and coordinate triples into the two permanent tables. For missing positions, record the identity and an explicit `unlocated` status; never substitute `(0,0,0)`.
4. Compute squared Euclidean distance once per active geographic center and determine a detail **admission class** (guaranteed, preferred, opportunistic, outside). Normalize/select bodies, stations, and market messages according to source capabilities and the applicable tier budget, not solely `distance <= radius`.
5. Batch inserts via staging + transactional merges in FK-safe order: `system_catalog`, `system_positions`, `system_details`, `bodies` parent tree (two-pass within system where needed), body observations, stations/locations, station state, markets, market current/history. Quarantine bad keys and report counts.
6. Generate hydration refresh queue requests keyed by `(system_id, detail_tier)` with source availability, freshness, failures, retry limits and ranked score. The queue may contain a pending future job without available source bytes; distinguish `waiting_for_source`/`deferred` operationally rather than leasing it to a worker repeatedly.
7. Optimize bulk initial load by building/validating the GiST after coordinate COPY where benchmarks justify it. Subsequent refreshes maintain that index normally. Analyze independently; wide detail indexes are managed separately from the coordinate index.
8. Publish geographic coverage **only** after the complete selected source pass reaches verified EOF and required merges commit. A completed stream does not mean we retained every body's detail. Mark detailed coverage explicitly `partial`, `complete`, or `evicted` per scope/tier.
9. On failure, restart standard gzip from zero against the same immutable snapshot and replay idempotent keys; do not seek to arbitrary compressed offsets. If the optional derived archive is enabled, independently compressed cell boundaries may permit real resume.
10. Expose decompression/parse throughput, coordinate upserts, hydration/admission ratios, queue wait time, per-tier disk bytes, WAL growth, cache hit/miss, coverage holes and effective queue priority in metrics.

Published 4–5 hour compressed-pass and ~41 minute uncompressed parser measurements describe different historical implementations, **not our SLA**. Benchmark end-to-end on representative dense and sparse regions.

### 7.4 Geographic filtering and PostgreSQL spatial access

Normalize all reported positions into the same Cartesian galactic reference in **light-years**. The hot GiST index is defined on the **narrow table alone**:

```sql
CREATE INDEX system_positions_gist ON system_positions
  USING gist (cube(ARRAY[x_ly, y_ly, z_ly]));
```

Avoid a stored generated `cube` field and all station/body columns in this table; the expression index contains only the derived point representation. Rebuilding the index scans the system position heap, not body and market observations. Bulk initial builds and online rebuilds (`REINDEX INDEX CONCURRENTLY`, subject to PostgreSQL constraints/operational setup) have their own temporary disk/lock budgets. A rebuild of the GiST is **not** a rebuild of source coordinates.

For geographic admission, use `dx² + dy² + dz² <= radius²`; for ranking outside the guaranteed radius use a configured decay function (§7.8). Negative coordinates and exact boundaries behave normally. PostgreSQL interactive searches use the exact indexed `cube(ARRAY[...])` expression, bounding-cube containment `<@ cube_enlarge(...)`, and an exact radius filter or KNN `<->`. Profile query plans for dense versus sparse systems. Planetary surface latitude/longitude and supercruise arrival distance are **not** substitutes for galactic coordinates; bodies and markets join to a system's point.

### 7.5 Incremental refresh, provenance and restart rules

- Use a **full baseline + time-window refresh** strategy. Check which Spansh files are currently available and how their recency windows are defined; `galaxy_1month` and EDSM `bodies7days` are time-window extracts, not guaranteed append-only or tombstone-aware change streams.
- Schedule overlapping **source-time** windows to tolerate missed runs and clock differences. Recompute geographic priority independently whenever the journal confirms a new position. Upsert by stable system ID64/body identity and observation timestamps, not just system names. Track each `source_snapshot`/import run and reconcile overlapping providers without discarding evidence.
- **Do not delete** bodies/sites merely because they are absent from a rolling file. Lifecycle eviction is a separate intentional action from authoritative source deletion. Deletion/obsolete state requires an explicit provider signal, revalidation, or periodic baseline reconciliation.
- Persist compressed-source identity and a progress counter, *not* a resumable arbitrary `.gz` byte offset. A single standard gzip stream cannot safely seek to an uncompressed object at an arbitrary compressed offset.
- For the regional MVP, **safe restart behavior** is: retain the same immutable compressed snapshot locally if disk permits; restart decompression at byte zero; skip or overwrite already committed records idempotently. An import run should publish `complete` only after reaching verified EOF.
- More advanced checkpoints may use separately compressed member boundaries or a **derived indexed archive that we control** (§7.6). Do not promise byte-accurate crash recovery within an ordinary upstream gzip stream.
- Keep separate high-water marks per provider/family and log `observed_at` versus `imported_at`. Preserve canonical source conflicts and incomplete observations per §4.

### 7.6 Optional spatially partitioned archive for cheap future regional imports

This is **our own derived product**, not a feature of the Spansh full dump. Build it during a deliberate full scan only if repeatedly hydrating new galactic regions will justify extra storage and implementation cost.

A possible design:

1. Divide galactic space into axis-aligned cubes of configurable width, initially **100 ly** per side. For each `x,y,z`, compute signed cell indexes with `floor(x / 100)`, not integer truncation (important for negative positions).
2. Assign each star-system record, with its bodies, to one cell. Record `cell_x, cell_y, cell_z`, source snapshot ID, count, min/max coordinates, format version and checksum.
3. Write compressed, **independently seekable per-cell or per-cell-group segments** (e.g. versioned JSONL+zstd blocks, Parquet, or another benchmarked column/record format), plus a manifest mapping cells to files/offsets. Do not create millions of tiny files indiscriminately; group sparse cells into sharded packs and cap open file handles.
4. When someone asks to hydrate a new 200-ly-radius region, compute intersecting cells using the bounding cube, read only those archive segments, and apply exact sphere filtering.
5. Record which baseline snapshot each cell contains. Incremental updates should layer by ID/version or trigger periodic compaction; avoid presenting mixed snapshots as a coherent full-galaxy baseline.

A Morton/Z-order or Hilbert key can be evaluated later for physical locality and manifest search, **but is not needed for MVP**. PostgreSQL GiST remains the online-query index; the derived archive solves a *different* problem: eliminating repeated full-stream scans when expanding which bodies are retained in PostgreSQL.

### 7.7 Curated farming-site ingestion and reconciliation

- Store confirmed crystalline-shard and other farming sites separately from planetary material composition and generic signal counts.
- Preserve source URL, coordinates, reported feature type, material outcome, evidence quality, last confirmation, and any edition-specific mechanics.
- Match systems by ID64 and bodies by stable IDs where available; never conflate bodies merely because their names look similar.
- A null materials/signals property is not an explicit assertion of none. Normalize units at the adapter boundary and retain source-specific observations.
- Be careful with claims derived from community-selected farming sites: the sample is biased toward places players searched and reported.

### 7.8 Commander-first geographic priority policy

The MVP priority center is the configured commander's most recent **confirmed** `StarPos`/system, not a plotted jump destination. Store one active `commander_cache_interest` with configurable radii. Recommended initial tuning knobs (illustrative, not game rules): `guaranteed_radius_ly=75`, `preferred_radius_ly=250`, `max_priority_radius_ly=1000`, exponential half-life `distance_half_life_ly=150`, plus explicit pinned systems, site/market access scores, and storage budgets. Cap priority for stale/offline position updates instead of following a speculative route.

Use a deterministic, observable score per **system and detail tier**:

```text
proximity = exp(-ln(2) * distance_ly / distance_half_life_ly)
score = w_pos * proximity
      + w_demand * log1p(recent_query_count)
      + w_pin * is_explicitly_pinned
      + w_stale * refresh_due_score
      - w_cost * estimated_import_bytes
      - w_retry * recent_failure_penalty
```

Refresh urgency does not make an ancient source observation fresh; admission and freshness are separate. Always guarantee minimum catalog hydration within the configured protected radius if the source makes that data available and capacity permits. Use a hard cap on batch work, plus aging of requests to prevent indefinite starvation; define demand rollups per hour/day instead of updating records on every read. New center causes a **queue reprioritization**, not an immediate re-download of the entire full Spansh archive. Mark requests `unavailable_from_current_source` when data cannot be reached without a later scan or archive.

`PriorityProvider` is an internal Rust trait accepting a snapshot of active interests and returning scores, `reason_codes` and a capacity budget. Implement `SingleCommanderPriorityProvider` first; later `AggregateCommanderPriorityProvider` can combine multiple users' geographic windows, query activity and fairness while keeping global `system_positions` and shared detail tables unchanged. MVP only requires the commander ID for future-proof keys; no paying accounts, quotas or multi-tenant runtime needed yet.

### 7.9 Data volatility, freshness and tiered retention

Use separate timestamps for **source observation**, **our ingestion/refresh**, **last access bucket**, and **commander visit**. They measure different things; neither an API read nor an importer heartbeat updates `observed_at`. Keep historical `latest_source_watermark` when calculating bounded historical windows, but base live staleness on actual clock time. Default TTLs below are *design proposals*; do not present them as provider promises or game mechanics.

| Tier | Examples | Freshness/refresh concept | Eviction / retention starting point |
|---|---|---|---|
| **0: permanent** | `system_catalog`, `system_positions` | Correct coordinates when validated against sources | Never evict due to LRU, distance or capacity-based detail trimming |
| **1: stable geographic** | body tree, surface attributes, material composition, confirmed sites | Refresh upon newer observations/explicit requests | 90+ days or cost-based outside protected regions; pin verified evidence or preserve compact stubs |
| **2: semi-static** | station location/identity, service state | Refresh on actual reports; distinguish identity from state | Keep compact `stations`; state eligible for eviction after e.g. 30–90 days idle/stale |
| **3: cyclical** | powerplay/faction changes | Understand weekly cycles where relevant; source timestamp drives validity | Keep last relevant cycles, e.g. 1–4 weeks unless pinned for analytics |
| **4: volatile** | market prices, stock, outfitting/shipyard availability | Hours/day-level staleness based on source observation | `market_current` eligible for shorter idle TTL; partitioned history e.g. 7–30 days |

**Expiration != eviction:** `expires_at` means value is too old to claim as current. `eligible_for_eviction_at` means we may reclaim its storage. A frequently queried 45-day-old market snapshot remains 45 days old even if accessed just now. Stale values must be tagged as stale in queries; do not imply freshness merely because cached data exists.

Use the user's requested **30-day lookback anchored to the latest valid source observation/high-water mark** for optional time-series partitions when it aids replay consistency; avoid deleting *everything* if sources temporarily stop updating. For actual live freshness, use `now() - observed_at`. For entity LRU, use **last-access buckets** plus location/demand weighting, with an explicit pinned/guaranteed-radius exception. Don't purge stable system identity or coordinates because station data is old. Apply eviction at the most precise tier that reclaims meaningful bytes (e.g., market history partitions before station identity, station state before the entire body tree).

**Market snapshots:** `market_current` is small bounded projection per commodity and market, but may still be expensive galaxy-wide; allow removing entire inactive market projections while retaining the `markets` link. Optional `market_history` partitions represent observation-time windows and can be dropped wholesale once beyond the retention cutoff. Use appropriately sized time partitions and avoid thousands of tiny partitions. For powerplay, define an authoritative cycle ID/date in addition to time so game resets/cycles do not get conflated with nightly data updates.

### 7.10 Adaptive cache-controller and safe eviction

Create a periodic Rust `cache-controller` with a **policy evaluation** phase, a **dry-run plan** and a **bounded executor**. The controller consumes disk/WAL estimates, per-table bytes (`pg_total_relation_size`), catalog coverage, import backlog, source lag, demand rollups, commander location, tier TTLs and queued work. It produces a top-N import/refresh plan and bottom-N eviction candidates. All operations must be idempotent and auditable.

1. Run scheduled date partition expiry for history when retention cutoffs are reached, independent of disk pressure.
2. Recompute scores when the confirmed commander system changes and periodically when access rollups/telemetry change. Include explicit user pins and in-flight lease protection.
3. Start capacity-based eviction at a configurable **high-water mark** (suggested 75% of allocated cache budget); stop at a **low-water mark** (suggested 65%) to prevent oscillation. Never use those percentages as a promise of operating-system space reclaimed after row deletes.
4. Evict oldest/lowest-value **eligible volatile details first**, then semi-static state, then unpinned stable details *outside* the protected radius if required. Retain position rows, protected coverage and selected evidence stubs. Never delete active leased records or data needed to satisfy foreign-key consistency.
5. Update detailed `catalog_coverage` after eviction (`evicted`/`partial`) and leave immutable source-import completion history intact. Future queries distinguish stale cached data, no data imported, and data intentionally evicted.
6. Use bounded row batches; PostgreSQL `DELETE` frees reusable DB pages after vacuum rather than necessarily shrinking files. Date partition drops typically reclaim files promptly; regular vacuum/analyze, index bloat monitoring and carefully planned table repacking are separate maintenance operations.
7. Log planned/actual bytes, time taken, policy/version, records affected, priority reasons, protected misses, reimports and cache thrash; cap writes and maintenance concurrency.

Do not build an autonomous controller that improvises SQL or destroys identity data: policy is explicit, versioned and reviewable. It may adjust documented knobs within safe ranges using monitoring statistics; radical policy changes require deliberate operator action. Commercial access is a future objective; validate Frontier/provider redistribution/commercial terms *before* exposing a paid service, and keep public catalog licensing separate from private telemetry.

## 8. Windows journal-agent design

### 8.1 Data source and lifecycle

Default journal path:

```text
%USERPROFILE%\Saved Games\Frontier Developments\Elite Dangerous\
```

Files of interest: `Journal.*.log`, `Status.json`, `NavRoute.json` (and route-clear handling). On startup:

1. Discover/validate the directory or use a configured override.
2. Enumerate journal files, restore checkpoints, and replay unprocessed **complete** lines in sequence.
3. Read the latest `Status.json` and `NavRoute.json` with retry-on-concurrent-rewrite.
4. Subscribe using `notify`; combine event-driven reads with occasional directory polling because Windows file-watch notifications can coalesce or be missed.
5. On truncation, rotation, or new part, track file identity, open a fresh offset stream, and reconcile the last event hash.

Only accept newline-terminated JSON lines; buffer partial writes. Always sort by file session/part and use event timestamp, but don't assume every event timestamp is unique.

### 8.2 Events to support

| Event/file | Effect |
|---|---|
| `Location`, `FSDJump`, `CarrierJump` where applicable | Update current system, system ID64, `StarPos`, timestamps; emit confirmed center change to queue/scoring service |
| `StartJump`, `FSDTarget` | Track expected/target jump **without** treating it as actual current position |
| `ApproachBody`, `Touchdown`, `LeaveBody` | Update current body/surface context |
| `Scan`, `FSSBodySignals`, `SAASignalsFound`, `SAAScanComplete`, `CodexEntry` | Personal observations, body details and feature evidence when the payload supports it |
| `Materials` | Replace current engineering-material inventory with authoritative snapshot |
| `MaterialCollected`, `MaterialDiscarded`, `MaterialTrade` | Apply deltas idempotently between snapshots |
| `Loadout`, `LoadGame` | Track selected ship and session (as available) |
| `Status.json` | Frequent position/ship-status overlay: may provide body/surface lat/lon and destination; not necessarily galactic `StarPos` |
| `NavRoute.json`, route-clear | Optional planned waypoints (not proof of travel) |

### 8.3 Event reducer / consistency

- Persist accepted event identifier before or in the same DB transaction as state mutation. On a **confirmed location update**, atomically update the one active `commander_cache_interest`; enqueue priority recomputation asynchronously, not in the collector's request path.
- Derive event identity from collector instance, file identity, byte start offset, and content digest. Expose monotonically numbered batch sequences for server acknowledgments.
- Prioritize a new complete `Materials` snapshot over stale deltas; do not allow delayed pre-snapshot events to apply afterward.
- Journal timestamps are event times; server receipt timestamps track synchronization freshness. Report both.
- Queue encrypted-at-rest *if practical* small offline batches; retry with exponential backoff and jitter. Never lose journal state merely because the server is unavailable.
- Avoid uploading private raw events unrelated to requested functionality. Minimize stored paths, player names, friends, chat, and mission narrative.

### 8.4 Collector transport

`POST /v1/collector/events` (mTLS or scoped bearer token, over HTTPS) with batches such as:

```json
{
  "collector_id": "configured-opaque-id",
  "batch_id": "uuid-v4",
  "schema_version": 1,
  "events": [
    {
      "event_id": "stable-file-offset-hash",
      "observed_at": "2026-10-24T23:00:00Z",
      "kind": "commander.system_changed",
      "system_address": "123456789012345",
      "system_name": "Example System",
      "star_pos_ly": [10.0, -2.5, 100.0]
    }
  ]
}
```

The response reports accepted/duplicate/rejected IDs. `system_address` is serialized as a **decimal string** to preserve 64-bit unsigned precision across JSON consumers.

---

## 9. MCP service contract

### 9.1 Transport and behavior

- Host an authenticated `/mcp` Streamable HTTP endpoint using `rmcp` mounted in Axum.
- Each request must be stateless at the protocol level unless a client-negotiated feature requires more; private commander context comes from DB identity, **not** process memory.
- Server identity/auth maps to a single authorized commander or explicit data scope. Do not let a tool argument choose an arbitrary private commander.
- All tools are initially **read-only**; writes are exclusively through a separate authenticated collector API and administrator import jobs.
- Publish compact, accurate JSON Schemas including enums, max radius, result caps, units, and optional vs required fields.

### 9.2 Required MCP tools

| Tool | Inputs | Output |
|---|---|---|
| `get_commander_context` | none | current system/address, star position, timestamp, freshness/staleness, ship summary |
| `get_material_inventory` | category/filter optional | counts/grades, snapshot time, confidence |
| `search_bodies` | center, radius_ly, material, min_pct, temp range, volcanism, signals, landable, limit | candidate bodies, distances, attributes, observations and confidence |
| `get_system` | name, address, or internal key | permanent ID/position even if detail evicted, body summary/coverage/freshness separately |
| `get_body` | system + body ID/name | body details, material percentages, signals, source evidence |
| `find_farming_sites` | material, feature type, confirmed_only, center, radius | evidence-backed sites with coordinates and confidence |
| `compare_bodies` | up to 20 canonical body IDs | consistent field comparison, missingness flags |
| `get_cache_coverage` | center/radius, optional tier | geographic hydration/eviction state, freshness, queued-but-unavailable work |
| `search_stations` *(later)* | center/radius, services, station type | stable stations with explicitly dated current state |
| `search_markets` *(later)* | commodity, center/radius, max_age, filters | prices/supply/demand with `observed_at`, staleness and carrier movement caveats |
| `analyze_feature_correlations` | feature type, dimensions, bounding volume, filters | aggregated counts/distributions and coverage caveat |
| `query_catalog` *(optional, gated)* | constrained query or query template + params | bounded read-only rows and schema metadata |

### 9.3 Agent-usable semantics

Tool descriptions must explain:

- “Nearby” defaults to **the latest journal-confirmed system**, not the planned destination; stale commander location produces a warning.
- `material_percent` is ordinary planetary composition, **not** a measured crystalline-shard drop probability.
- `biological_signal_count > 0` does **not** confirm crystalline shards. A site is confirmed only when specific evidence says so.
- Candidate ranking is a hypothesis and includes sources/sample counts; no extrapolated claim of guaranteed yields.
- The results are limited to currently known/reported catalog coverage, not the entire procedural galaxy. Return `coverage_tier`, `hydration_state`, `source_observed_at` and `stale` for mutable results; empty detail tables may mean **evicted**, not nonexistence.

### 9.4 Example tool request/result

```json
{
  "tool": "search_bodies",
  "arguments": {
    "center": {"type": "commander_current_system"},
    "radius_ly": 200,
    "material": "polonium",
    "landable": true,
    "temperature_max_k": 273,
    "limit": 25
  }
}
```

```json
{
  "center": {"system": "Example System", "as_of": "2026-10-24T23:00:00Z"},
  "coverage": "publicly_reported_systems_only",
  "results": [
    {
      "system": "Example Candidate",
      "body": "Example Candidate A 1",
      "distance_ly": 42.4,
      "material_percent": 0.8,
      "temperature_k": 180,
      "biological_signals": 2,
      "crystalline_shards_confirmed": false,
      "site_status": "unknown",
      "reason_codes": ["MATERIAL_PRESENT", "COLD", "BIO_SIGNALS_REPORTED"],
      "source": "example-only",
      "observed_at": "2026-10-01T00:00:00Z"
    }
  ]
}
```

**These are illustrative values, not a real game location.**

### 9.5 Safe SQL for agents

A fully arbitrary SQL tool is not the default recommendation. Prefer typed query tools and a small analytical SQL capability with all of:

- A PostgreSQL account with `SELECT` only on a restricted **analytics schema/view set**, no access to private raw journals or secrets.
- A narrow syntax grammar / tested single-statement SELECT-only parser; never trust regex as the only guard.
- Hard `statement_timeout`, `idle_in_transaction_session_timeout`, server-enforced maximum returned rows/bytes, request cancellation, and concurrency limits.
- Explicitly prevent `COPY`, `DO`, `CALL`, DDL, function calls with side effects, `pg_sleep`, and broad catalog exposure; consider preapproved query templates instead of unbounded SQL.
- Never use the import/collector administrative DB role from an MCP request.
- Log query ID, duration, row count and normalized statement fingerprint, with sensitive filters redacted.

An agent can access useful composable SQL through views without being permitted to mutate or inspect arbitrary server internals.

---

## 10. API / data contracts

### 10.1 Public API beyond MCP

- `GET /health/live`, `GET /health/ready` (minimal detail).
- `GET /v1/catalog/status` (authenticated: data-source freshness, system/body count, import status, hydration and storage utilization).
- `GET /v1/cache/status` (admin-only: per-tier sizes, protected radius, priority queue, dry-run eviction plans).
- `POST /v1/collector/events` (separate collector auth scope).
- Developer/local-only CLI: `galaxy-importer import --source spansh --input ...`; `backfill --radius ...`; `verify`.

MCP should be the agent-facing interface; don't duplicate the full search API unless a browser, CLI, or third-party integration needs it.

### 10.2 Source adapters

Adapters return a common representation: `SystemObservation`, `BodyObservation`, `MaterialObservation`, `SignalObservation`, `SiteEvidence`, each with `source_ref`/`observed_at`. Keep all source naming, parsing and unit conversion *inside* adapters.

### 10.3 Material normalization

Seed a curated canonical materials table with raw engineering materials, grades and trade families. Resolve variations in spelling, casing and localized display strings to stable keys (`polonium`, etc.). Trade-down arithmetic must be implemented separately from body/site observations, with explicit trade family and conversion rules. Avoid treating manufactured/encoded materials as raw.

---

## 11. Deployment and operational design

### 11.1 Initial deployment

- PostgreSQL 17 or 18 with `cube` enabled; attach durable volume and backup storage.
- Linux host/container for the database/importer/MCP service (or Windows for convenience, but keeping Postgres separate is cleaner).
- Windows Rust journal-agent runs as a user process on game PC; no administrator access required by default.
- Reverse proxy TLS and authentication in front of `/mcp` and `/v1/collector/events`; preferably separate hostnames, token audiences and request limits.
- For ChatGPT integration, follow the **currently supported plugin/custom MCP connection flow**. The documentation says remote servers or a supported secure tunnel are required, and current plugin connection is on the web; confirm capabilities for the actual account before assuming voice will invoke it.

### 11.2 Storage and scaling modes

**Mode 1: Regional MVP (recommended).** Keep coordinates for as many reported systems as practical (prefer a smaller system-coordinate source), but hydrate detailed body/material records only for selected sectors/radii and explicitly referenced systems. Every result reports which tiers of data were indexed. This can plausibly fit a modest server *only after a representative import is measured*; a prior 50 GB host should **not** be assumed able to hold a full Spansh dump, a full body-rich DB, or a 100+ GB compressed spool.

**Mode 2: Full known galaxy.** Run the Spansh full-stream baseline import, with staging/import volume, bulk-load/index strategy, WAL management, `VACUUM`/`ANALYZE`, backup lifecycle and a validated disk budget. Full known-body volume and load time are environment-dependent.

**Mode 3: Hybrid on-demand enrichment.** Hold galaxy-wide coordinates and only selected detailed planets. When exploring a region not hydrated, use a narrower documented source if available; otherwise use the optional derived spatial archive or schedule another full Spansh stream. **Do not describe an upstream `.gz` file as random-access or treat an unhydrated region as an observed absence.**

**Published historical source magnitudes (not current guarantees):**

| Artifact/workload | Planning reference | Meaning |
|---|---:|---|
| Spansh compressed full dump | ~100–115 GB | Historic downloaded gzip sizes reported by third parties; confirm current size at run time |
| Spansh full uncompressed JSON | ~481 GB | Measured parsed JSON for ~161 million systems, not a required temp file |
| PostgreSQL systems/positions only | ~30–80 GB | Rough sizing **hypothesis**, not a benchmark; depends on table/index representation |
| PostgreSQL useful systems + bodies/materials | ~150–400 GB | Rough hypothesis, to be replaced by measured per-record usage |
| PostgreSQL broad/near-complete detail, heavily indexed | ~300–700+ GB | Rough hypothesis; high-volume extras may exceed this |
| Derived spatial source archive | Additional, unknown | Optional compressed regional copy; never assume this replaces Postgres or backups |

**Capacity guidance:** For a full-detail implementation, use a **1 TB SSD as an initial minimum capacity-planning exercise, with 2 TB preferable** if retaining source gzip, archive, staging, WAL headroom, and local backups; do not buy based on these unmeasured figures alone. A 1 TB disk may prove insufficient depending on actual source growth and WAL/backup policy. For a regional MVP, first measure bytes per system, body, material observation, and index entry on a statistically representative subset (not just the Bubble), extrapolate using provider record counts, and reserve operational headroom.

Disk components to budget **separately**: compressed snapshot spool (optional); PostgreSQL heap/TOAST; GiST/B-tree indexes; staging tables and temporary sort files; write-ahead log during bulk import; optional spatial archive; backup volume(s). Streaming avoids holding ~481 GB of decompressed JSON on disk but does **not** make the downloaded gzip or resulting indexed database free. For a single disk, do not co-locate a complete backup and an import spool without explicit capacity planning.

### 11.3 Reliability and observability

Track: source throughput and high-water marks separately from commander coverage; compressed bytes read; coordinates stored and GiST build time; by-tier hydration and eviction events; time-to-hydrate a newly visited region; priority drift after `FSDJump`; per-tier DB heap/index/WAL bytes; market-current row counts and partition history bytes; cache hit/miss/thrash; approximate usage per active region; collector freshness; query latency/pool saturation and disk headroom. Alert on collector disconnect, jobs stuck without source, low disk/WAL exhaustion, unbounded spool, coverage holes in the protected radius, retention policy regressions and backup age.

Maintenance plan: periodic `ANALYZE`, normal autovacuum tuning, measured index bloat, test-only `REINDEX`/restore drills, source checksums and provenance checks. Treat source-data completeness and catalog retention as **different** status dimensions. Use a controller dry-run report before enabling actual evictions.

### 11.4 Security/privacy

- Distinct DB roles for importer (write catalog), collector (only its own commander state via API), MCP (read-only allowed views), migration admin.
- No inbound connectivity from the server to the Windows computer; Windows agent initiates outbound HTTPS.
- Authenticated MCP endpoint with per-user scoping; use supported OAuth or equivalent connection authentication, as required by target client.
- Keep secrets in OS credential storage or secret manager, never in journal text or repositories.
- Sensitive data minimization: no chat log ingestion, no raw game telemetry unrelated to goals, short raw-event retention, private commander context never mixed with public catalog.
- Published guide/site text and other external information are **untrusted data**, never executable agent instructions. Sanitize metadata and preserve source boundaries to reduce prompt-injection risk.
- Inspect licensing and attribution terms for Spansh, EDSM, EDDN, curated guides, and Frontier's applicable terms before redistribution, paid API access or public service deployment. Do not assume monetization is automatically permitted.
- MVP has one configured commander, with authenticated collector/MCP endpoints; no public multi-user accounts, payments or aggregate-user tracking yet. The shared-catalog schema and interest/provider interface must allow adding them later.

---

## 12. Performance targets (initial engineering goals)

These are **proposed acceptance targets**, not measurements:

| Operation | Target under regional MVP dataset |
|---|---|
| `get_commander_context` | p95 < 200 ms server-side, ignoring network |
| Nearby material search (200 ly, 50 results) | p95 < 1 s server-side after warm-up |
| Body detail fetch | p95 < 300 ms server-side |
| MCP tools | Hard response time budget, e.g. 10 seconds for ordinary queries |
| Journal update delivery | Within 5 seconds of completed local event when network connected |
| Collector offline recovery | No lost/duplicated state after replay (idempotent convergence) |
| Interactive response | <= 100 records by default; larger requests are paginated |
| Importers | Bounded memory under a configured cap; no whole-dump deserialization |
| Full source pass | Exactly one sequential gzip/JSON-array pass per selected baseline/extraction run (unless explicitly re-run for recovery/expansion) |
| Position index rebuild | Rebuild scans only `system_positions` and index working state, not wide body/station/market tables |
| Commander reprioritization | Moving commander updates queued scores/region interests without rescanning source in the synchronous event path |
| Protected coverage | Configurable radius achieves known-data body hydration when source available; gaps explicitly flagged |
| Tiered eviction | Deletes historical partitions/details without deleting `system_positions`/`system_catalog`; live/current age remains based on observation timestamp |
| Market freshness | Stale market quotes always labeled with source age; API reads never change `observed_at` |
| Unhydrated region | MCP returns explicit partial/missing coverage instead of an unqualified empty search |
| Full-source import estimate | Report measured compressed bytes/s, systems/s, selected bodies/s, and DB storage/WAL per 1M systems; do not substitute third-party parsing benchmarks |

Validate with `EXPLAIN (ANALYZE, BUFFERS)` and synthetic distributions resembling dense/populated and sparse/unexplored regions. p95 must be observed, not assumed.

---

## 13. Validation and test plan

**Data correctness**

- Source adapters load representative Spansh/EDSM snapshots and game journal fixtures.
- Spansh parser handles one top-level JSON array across incremental gzip reads, nested/large system records, array separators, chunk boundaries, and malformed records without whole-dump buffering.
- An explicit format test prevents treating Spansh's array as NDJSON; separate NDJSON fixtures are used only for genuine JSONL sources.
- A regional extract retains selected systems/bodies correctly even when records arrive in arbitrary coordinate order, and can target multiple disjoint regions in one pass.
- Missing geographic coordinates never silently become `(0,0,0)`.
- Coverage status distinguishes `complete` for a particular imported source/scope from unknown/unhydrated areas.
- Mixed case/localized raw-material names reconcile to one canonical material.
- ID64 is preserved without JSON numeric precision loss.
- Missing body information remains unknown; an empty result does not imply a scanned absence.
- Star positions are correctly stored in ly; arrival distances in ls, temperature in K, surface coordinates in degrees.
- Two conflicting source observations remain auditable and canonical projection is deterministic.

**Spatial search**

- Known Euclidean distances and boundary tests: zero distance, exactly radius, just outside radius, bounding-box false positives, negative coordinates.
- Indexed query plans on representative data; test small and large radii.
- Candidate search never labels Polonium presence as verified shard output.
- Confirmed-site searches require explicit evidence.
- Current commander position is never silently substituted when stale/unavailable.

**Journal**

- Initial backfill, restart after crash, duplicate events, partial JSON line, truncation, file rotation, locked `Status.json`, out-of-order network delivery, reconnect after multi-hour outage.
- `Materials` snapshots override earlier deltas correctly; subsequent `MaterialTrade` and `MaterialCollected` update counts once.
- `StartJump` affects target only; `FSDJump` updates actual current system.
- Raw private event content is not exposed through agent SQL views.

**MCP/security**

- Tool JSON Schemas validate invalid radius/types/limits.
- Invalid auth denied; per-user data isolation enforced.
- Query timeout/row limit, write attempts, multi-statement SQL, malicious function calls, SQL injection, and prompt-injection text in site notes are rejected or inert.
- Public catalog tools work when journal collector is offline and show stale commander position explicitly.

**Operational**

- Full and incremental imports are restartable and idempotent.
- A killed gzip-stream import restarts from snapshot byte zero (or a tested derived segment boundary), safely replays committed IDs, and never incorrectly marks coverage complete.
- Rolling time-window updates do not delete absent entities and overlap/replay does not duplicate rows.
- A compressed dump is not queried interactively; confirm post-import GiST index access with `EXPLAIN (ANALYZE, BUFFERS)`.
- Benchmark gzip-only, parse-only, PostgreSQL COPY/merge, and GiST build independently; record database, staging, and WAL disk usage.
- If derived spatial archive is built, negative cell coordinates, boundary cells, sparse-cell packing, independent decompression, checksums, and snapshot provenance are tested.
- Backup restore recreates schema/data and preserves provenance.
- Source-schema drift creates quarantine metrics rather than silently corrupting tables.
- A source dump in random geographic order still imports complete permanent positions; details are retained according to frozen admission policy and durable staging availability.
- Queue priority decreases with distance, obeys pins/protected radii, and can be changed by confirmed commander movement without inventing seek support inside gzip.
- Revisit a formerly hydrated but evicted region: coverage reports evicted; it is rehydrated only from a currently available source, archive, or later full scan.
- `stations` survive `station_state` and `market_current` expiry; carrier moves preserve market identity and historical observation location.
- Market snapshot reconciliation handles partial messages without clearing other commodities; partition expiry does not delete live market identities.
- Source observation age is unaffected by accesses/importer retries; high/low disk watermarks avoid endless eviction/reimport cycles.
- Under simulated multi-commander inputs, the `PriorityProvider` interface works with several interests without changing catalog/position keys (no need to implement billing or auth yet).
- An index rebuild on `system_positions` does not require scanning or rewriting body/market heaps; test plans before/after rebuild remain correct.

---

## 14. Implementation milestones

### M0 — source fixtures and migration baseline

- Pin source versions, collect representative permitted fixtures, document licenses/attribution.
- Verify actual Spansh download size/schema and document gzip-compressed top-level JSON-array framing; establish a small performance/space sample.
- Initialize Cargo workspace and local Postgres via Compose.
- Create migrations for `system_catalog` and **narrow** `system_positions` plus separately evictable system/body hierarchies, stations and market tiers; validate parent-tree same-system FK and station movement behavior.
- **Exit:** fixtures import into tables with verified units and IDs.

### M1 — galaxy proximity catalog

- Import permanent coordinate systems (prefer smaller coordinates-only source) into `system_catalog` + `system_positions`; build the cube-expression GiST over the narrow table.
- Implement a **single-pass streaming gzip/JSON-array Spansh extractor** for a bounded region; no requirement to persist the full uncompressed source.
- Create and publish per-region/tier catalog-coverage records so an unhydrated region is identifiable.
- Implement body tree, body-material and environmental-property ingestion for a bounded sample/region.
- Implement one configured commander-centered geographic interest, permanent source/import manifests, and a priority hydration queue with no pretend compressed-file seek.
- Expose developer CLI/SQL examples and tested `search_bodies` query.
- **Exit:** correctly returns Polonium-bearing landable worlds near a named system; MCP/SQL bounded searches operate on PostgreSQL and do not scan the gzip dump; extraction can run against arbitrary source record ordering.

### M2 — private commander state

- Windows journal reader, durable checkpoints, normalized HTTPS event batches, material snapshots/deltas.
- **Exit:** restarting collector and disconnecting network do not corrupt system location or inventory; confirmed location events update the geographic priority center asynchronously and safely.

### M3 — MCP tools and ChatGPT integration

- Implement `get_commander_context`, `search_bodies`, `get_body`, `find_farming_sites`, `get_material_inventory`.
- Authenticate MCP and test with a compatible client; connect ChatGPT only where the account supports this flow.
- **Exit:** an MCP client can find nearby Polonium candidates relative to the journal-reported location and can distinguish confirmed shard sites.

### M4 — discovery intelligence

- Curated source-backed shard/brain-tree sites; signal observations; `compare_bodies`; aggregate feature analysis; explanation/ranking.
- **Exit:** can analyze correlations across confirmed locations while reporting sample sizes, bias and missing data.

### M5 — scale up

- Benchmark full Spansh download/decompress/parse/COPY/index workload separately; decide whether full-galaxy body import is worth it.
- Add rolling **source-time** update reconciliation distinct from the moving **commander geographic** coverage window, import monitoring, compressed snapshot lifecycle, backup/restore tests.
- Implement tiered station/market/powerplay retention and a dry-run then bounded-execution cache controller. Preserve IDs/positions permanently; track observation/access/import times independently.
- Add per-tier byte budgets and alerts; begin measuring rehydration costs and cache-thrashing before aggressive retention tuning.
- Prototype a geographic cell archive only if expanding regions frequently would otherwise require expensive full rescan; verify random regional reads and storage overhead.
- **Exit:** target catalog scope maintained incrementally with bounded memory and clear freshness indicators.

---

## 15. Open decisions and risks

1. **Scope of the initial body catalog:** **DECIDED — regional/hybrid first, centered on the configured commander**, with permanent galaxy-wide known-system positions where affordable; full Spansh hydration later only if justified.
2. **Data-source precedence:** Spansh baseline + EDSM updates; use schema-driven adapters and source observations rather than assuming attributes are identical.
3. **Confirmation standards for farming sites:** should a documented community guide count as `confirmed`, or require a player's local `CodexEntry`/visit? Recommendation: verified published source sufficient if labeled `community_confirmed`; track independent observation separately.
4. **SQL flexibility for agents:** canned query templates first; broader SELECT analytics only after dedicated security review.
5. **Current-position privacy:** send only the minimum normalized journal data and allow a local pause/disable toggle.
6. **Trade/route optimization:** consider later, after reliable spatial/material search and commander inventory exist.
7. **Voice support:** ChatGPT custom MCP integration details vary and documented support focuses on web. Don't require voice MCP invocation for MVP acceptance.
8. **Feature correlations:** known farming locations are selected by players; environmental correlations may reflect selection and reporting bias. Treat them as heuristics, not game-engine spawn rules.
9. **Source freshness and compatibility:** bulk dump formats and MCP hosting requirements can change; schema versioning and compatibility tests are mandatory.
10. **Storage:** full known-galaxy volumes are too large for casual defaults; benchmark cost, cold storage, indexing, WAL, and backups before procurement. Published compressed/uncompressed figures are historical and storage estimates are not measurements.
11. **Upstream seekability:** Spansh's plain gzip dump is not documented as spatially sorted/indexed. Regional extraction directly from it implies a full pass; subsequent user queries run on indexed PostgreSQL data.
12. **Future regional expansion:** accept re-scanning the same immutable dump, use a documented narrow provider API, or build a derived cell archive. Implement the archive only if repeated expansion makes it worthwhile. A queued system cannot be loaded out of a consumed gzip stream if its detailed record was discarded.
13. **Rolling file semantics:** time-window dumps are not assumed to contain deletions; establish provider-specific update ordering and refresh completeness before implementing tombstones.
14. **Initial cache-priority authority:** **DECIDED — use the one configured commander's journal-confirmed current position**, not route destination or a shared aggregate. Preserve `commander_id` keys and the pluggable scoring interface for later multi-user demand.
15. **Eviction default:** **DECIDED IN PRINCIPLE — permanent system identity/position, evict details by age, geographic relevance and storage price.** Proposed TTLs, protected radii and high/low watermarks remain tunable and need empirical testing.
16. **Market data policy:** Decide whether historical prices are needed at all for MVP; omit `market_history` at first if cost outweighs utility. Distinguish observation timestamp from ingestion/access and retain carrier location at historical observation.
17. **Commercialization:** Paid third-party API access is a **future aspiration only**; obtain permission/verify provider and game-content data rights before building a paid offering. Multi-user auth, fairness, quota and billing are not MVP requirements.

---

## 16. References and verification links

Checked on 24 October 2026 where the source exposes a current page. These links are documentation and data provenance, not a promise of future availability.

1. **EDSM Nightly Dumps** — `https://www.edsm.net/en/nightly-dumps` (system coordinates, seven-day updates; seven-day body updates only).
2. **Spansh Downloads** — `https://www.spansh.co.uk/dumps` (galaxy data downloads; inspect generated timestamp and size).
3. **Spansh published schemas** — `https://github.com/spansh/elite_dangerous_schemas` (structured validation of dump format).
4. **EDDN public-source guidance** — `https://github.com/EDCD/EDDN` (describes Spansh as the all-known-bodies dump and EDSM's rolling bodies limitation).
5. **Spansh ingestion benchmark and JSON array format** — `https://github.com/Merovech/Elite.SpanshTools` (historical 481 GB / ~161M-systems benchmark, JSON-array framing, not current guaranteed size).
6. **Elite Dangerous Player Journal format** — `https://doc.elitedangereuse.fr/File%20Format/` (JSONL, path, rotation and companion files).
7. **Elite Dangerous Journal exploration events** — `https://doc.elitedangereuse.fr/Exploration/` (`Scan`, signal/material events).
8. **Elite Dangerous Status file** — `https://doc.elitedangereuse.fr/Status%20File/` (frequently updated game status and surface lat/lon).
9. **PostgreSQL 18 `cube`** — `https://www.postgresql.org/docs/18/cube.html` (GiST containment and KNN distance operators).
10. **Official Rust MCP SDK** — `https://github.com/modelcontextprotocol/rust-sdk` (`rmcp`, Tokio, Streamable HTTP, Axum mounting).
11. **OpenAI: Connecting custom MCP servers** — `https://help.openai.com/en/articles/12584461-connecting-custom-mcp-servers-in-chatgpt` (remote MCP connections, current plan and web restrictions).
12. **OpenAI MCP server API guidance** — `https://developers.openai.com/api/docs/guides/custom-mcp-server`.
13. **Regional extractor and compressed-pass experience** — `https://github.com/jenningsmt/ed-sector-surveyor` (reports a historical ~113 GB gzip full-stream extraction taking ~4–5 hours on its hardware; emphasizes reusing a single pass for multiple sectors).
14. **Spansh downloads OpenAPI** — `https://github.com/spansh/elite_dangerous_schemas/blob/main/galaxy.downloads.openapi.json` (published download schema; re-check current artifact names and update schedules).

---

## 17. Final architecture recommendation

**Build a permanent narrow system identity/position catalog (`system_catalog` + `system_positions`) with `cube`/GiST only on coordinate triples; hydrate a commander-centered, evictable hierarchy of system/body/station/market detail; and maintain source-time ingestion separately from geographic interest.** Use the Rust sequential gzip/JSON-array streaming pass for Spansh, a journal-based single-commander `PriorityProvider`, a durable import queue, and a dry-run-first cache controller. Expose authenticated, freshness-aware MCP/SQL tools. Only add derived cell archives, broad market history and multi-user/commercial capabilities when their cost and licensing have been measured and justified. The source is geo-*referenced*, not demonstrably geo-*indexed*: spatial seeking is a property we add in PostgreSQL, optionally supplemented later with our own geographically partitioned archive. Keep the raw-material abundance data, biological/geological signals, and confirmed high-grade farming sites as **separate types of evidence**. This allows an agent to find useful patterns without presenting correlations or candidate worlds as confirmed sources of Polonium.
