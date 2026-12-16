# Retained public galaxy state

`edda-galaxy` owns migrations 0036, 0037 and 0038 and takes caller-supplied PostgreSQL
connections. No upstream requests, production connection defaults, regional
filtering, server lifecycle, or commander writes are implemented here. The sync
application owns inclusive ±500 Ly per-axis admission and the global disk budget.

`migrate` installs the additive schema in a transaction under an advisory lock.
Repeat calls verify the migration checksum and catalog shape (including column
storage settings). Existing untracked schemas or missing migration records are
rejected rather than adopted. Historical migrations and `edda_catalog` are untouched.

## Compressed system records

`ingest_spansh_chunk(db, systems, artifact)` accepts 1..64 systems with at most
1 MiB of serialized JSON, or one exceptional system with at most 16 MiB. The
compatibility `ingest_spansh_system` wrapper submits one system; bulk callers
should batch. Duplicate addresses in one input are rejected.

Whole admitted system facts, bodies, nested stations, shipyard, outfitting, and
unknown future fields remain in gzip JSON payloads stored as TOAST-capable bytea
with EXTERNAL storage (avoiding a second compression pass). There are **no
retained body entity rows**. A narrow index maps stable unsigned system address
to chunk hash and ordinal. Only system name/coordinates and station identity,
position, carrier access, and market facts are projected for commodity queries.
EDDN retains its field-level entity overlay, including body observations.

A chunk contains reconciled system records plus compressed timestamp/source
metadata. Metadata uses a dominant base revision and field exceptions per
object. Missing/null fields preserve known facts; omitted systems, bodies, or
stations do not imply deletion. Body/station timestamps and independently dated
signals, market, shipyard, and outfitting objects govern their own fields. Missing
source time uses a year-1 sentinel. Partial updates never refresh an inherited
field's timestamp. Equal-time conflicting values compare canonical value hashes;
equivalent values retain their first supporting source. Arrays within a fact,
including commodity snapshots, are atomic: an explicit empty list replaces that
fact, while a missing/null list preserves it. Raw member order is normalized by
stable ID; retained facts are not a byte-for-byte copy of the source artifact.

Encoded records are bounded to 64 MiB including metadata and inherited fields;
an oversized cumulative reconciliation fails atomically. Gzip decoding is capped
at the same size. Record writers serialize winner selection, index updates,
and chunk reference changes with a transaction advisory lock. EDDN writers use
ordered entity/evidence locks independently. Raw/index/projection updates commit
together, including when the API runs inside a caller transaction/savepoint.

Chunk references count selected systems. Each changed input deletes at most 100
unreferenced chunks and repacks at most two partially shadowed chunks, retaining
only their live members. Partially shadowed chunks retain their dead members
until repacked. `compact_records(db, limit, dry_run)` drains this backlog in
bounded batches (1..100 chunks). `purge_superseded` invokes bounded record
maintenance before evidence maintenance. Compaction preserves all current facts,
per-field times, and source stamps. PostgreSQL may retain freed pages for reuse;
logical deletion/repacking does not promise immediate filesystem shrinkage.

### Merged system reads

`read_system(db, address: u64)` returns one JSON document for everything
retained about a system. It merges the compressed record with the entity rows
for the system, its bodies and its stations. Each field takes the newer
observation, with the same equal-time rule as ingestion.
`read_body(db, address: u64, body_id: u64)` runs the same merge for one body and
returns it exactly as `read_system` lists it. Both return `None` when neither
store knows the subject, and neither establishes completeness. The API reads
[systems from the typed tables](../docs/GALAXY-SEARCH.md#one-system-or-many) instead.

- Bodies and stations known only from observations are appended to the record's
  lists in numeric order. A station without a retained record is listed at the
  top level, not under a body.
- A station that the record lists twice, because a later dump placed it under
  another body, is returned only at its newest listing.
- A station follows its newest `position`. One that has since been seen in
  another system is not listed, wherever the record nests it. One that moved
  here is. Market reports carry only a system name. A name alone adds a station
  only while no other Live system has that name, as in commodity searches.
- Rings and belt clusters that EDDN reported as bodies are listed under
  `bodies`, because the journal gives them body IDs. So are barycentres, which
  have no name.
- `position`, `padInferredFromType` and the internal value-scan snapshot are
  not returned.

Design decision: Each field name keeps one JSON shape and unit whichever source
is newer. That shape is the dump's, because it is what system reads already
returned. Observations in another shape are converted:

| EDDN observation | Returned as |
| --- | --- |
| `StarPos` list | `coords` with `x`, `y` and `z` |
| `Factions` and `SystemFaction` | `factions` and `controllingFaction` with the dump's field and state names; a known `controllingFaction` keeps its `allegiance` and `government` |
| Body `Signals` and `Genuses` lists | `signals.signals` counts by symbol and `signals.genuses` symbols |
| `AtmosphereComposition` list | `atmosphereComposition` percentages by name |
| `Rings` list | `rings`, with belts in `belts`; known rings keep their `id64` and `signals` |
| `StationEconomies` fractions | `economies` percentages by name |
| Commodity snapshot | `market.commodities` rows with `supply`; `market.updateTime` is the report time |

A system's `signals` list comes only from EDDN `fsssignaldiscovered/1`. One scan
often arrives as several messages with the same time, so lists with equal times
are united, while a newer list replaces an older one. A station or carrier is
listed once, by name. Names that start with `$` stand for a kind of signal: an
entry is a separate signal when its USS type, threat level, faction, state or
power differs, or when one list repeats it. Such a repeat counts sites of that
kind, and across lists the highest count is kept. Of two entries for one signal,
the one with more fields wins, then the later one. The list keeps at most 2,000
entries, with the `$` names first, then by name.

An observation that cannot be converted leaves the record's value in place.
Measurements in other units keep separate names, such as `surfaceGravity` (m/s²)
beside `gravity` (g). Material names are lowercase. Text values keep the wording
of their source, so a station `type` can read `Coriolis` or `Coriolis Starport`,
and a system's `security` can read `High` or `$SYSTEM_SECURITY_high;`.
Commodity rows the record does not know have no `category` or `commodityId`.
`updateTime` on a body or station is still the time of its dump record. Only
`signals.updateTime` and `market.updateTime` advance with a newer observation.

A read takes three queries, however many bodies and stations there are: the
record, the system with its bodies, and the stations. They share one
`REPEATABLE READ` snapshot. A caller that needs its own transaction, for example
to set a local timeout, should open it with `begin_system_read`; a nested read
otherwise keeps the caller's isolation level. The record is bounded at 64 MiB
decoded, and the encoded entity rows at 64 MiB more. An invalid entity row fails
the whole read, and the error names the row.

## EDDN and commodity queries

System names follow each EDDN contract: discovery/all-bodies messages use
`SystemName`, Codex uses `System`, commodity, outfitting and shipyard use
`systemName`, and the other supported located schemas use `StarSystem`. Scope admission and projection
share that resolver. `FSSAllBodiesFound.Count` updates the public body count;
the disallowed personal discovery `Progress` field is not projected.

`navroute/1` lists the systems of a plotted route. Each hop supplies a system's
name, coordinates and main-star class, and never a body, a station or a visit.
Route fields carry a `route:` source prefix in provenance. Any other source
replaces them at any observation time, and a route fills only missing fields. A
repeat of a known system writes no entity or evidence row. If two routes report
different spellings of one value, the larger canonical value hash wins. A hop
whose name (ignoring ASCII case) or coordinates (to within 1/64 Ly, half the
game's grid) disagree with the stored system is not applied. Its address is
listed in `IngestReport::identity_conflicts`; other hops still apply. When a
visit or dump corrects the name or place that a route reported, the remaining
route fields of that system are removed.

`dockinggranted/1` and `dockingdenied/1` name a station by market ID without a
location. They update the name and type of a stored station, newest observation
first, and leave its position and position time unchanged, including for
carriers. `LandingPad` is a pad number and a denial reason describes the
requesting ship, so neither is projected. A station type of `Unknown` is ignored.
Docking for an unknown station writes
nothing. When an observation only refreshes the times of unchanged values,
`apply` updates provenance and leaves the row's stored data, including a large
market, in place.

Observation identity excludes uploader/gateway/receipt/source. Live, Legacy, and
unknown clients are separate; unknown schemas and test forms are ignored. Adapters
validate projection inputs, not the entire upstream JSON Schema. Supported journal
and dedicated schemas are enumerated in `ingest_eddn`. Scientific fields with
unverified/different units remain separately named.

Entity provenance stores a revision dictionary and base/exception field map.
`expand_provenance` and `find_commodity` return expanded public provenance.
`find_station` returns field observation times for the projected capabilities.
`find_system` finds the nearest systems by name, star class, body count,
population, allegiance or age, and reports how far it searched. See the
[system query contract](../docs/GALAXY-QUERY.md#nearest-system-queries).
`find_exploration_target` finds the nearest bodies by estimated value, by
biological signals, or landable with no footfall reported. See the
[exploration query contract](../docs/GALAXY-QUERY.md#nearest-exploration-targets).
See the [station query contract](../docs/GALAXY-QUERY.md#nearest-station-queries).
Winner evidence refs update after entity locks in hash order; cleanup only removes
zero-reference evidence. Retained winners keep their source/time/hash permanently.

Markets use stable market IDs. Known system addresses take precedence; name-only
reports require an unambiguous exact system name. Carrier position and inventory
systems must agree, and market time must be at least the latest position time.
Missing stock is unknown, never zero. Explicit empty snapshots replace earlier
availability. Search uses 3D distance, optional age/stock/carrier filters, and
returns timestamps, provenance, and explicit partial-coverage limitations.

`grant_reader` grants an existing restricted role schema USAGE and SELECT on entity,
system record, body signal, body value, body footfall, body organic, station stock and explorer tile tables,
and on every table of the typed `galaxy` schema. It skips tables that a store does not have. Migration also provisions a bound `public_reader`. No evidence
access, writes, role creation, or security-definer functions are granted. The
operator must ensure the role has no independently granted write capabilities.

Primary contracts checked:

- [Spansh models](https://raw.githubusercontent.com/spansh/elite_dangerous_schemas/main/model.openapi.json)
- [EDDN journal](https://raw.githubusercontent.com/EDCD/EDDN/live/schemas/journal-v1.0.json)
- [EDDN commodity](https://raw.githubusercontent.com/EDCD/EDDN/live/schemas/commodity-v3.0.json)
- [EDDN outfitting 2](https://raw.githubusercontent.com/EDCD/EDDN/live/schemas/outfitting-v2.0.json) and [3](https://eddn.edcd.io/schemas/outfitting-v3.0.json)
- [EDDN shipyard](https://raw.githubusercontent.com/EDCD/EDDN/live/schemas/shipyard-v2.0.json)
- [EDDN clients](https://github.com/EDCD/EDDN/blob/live/docs/Developers.md)

## Reported footfall

`edda_galaxy.body_footfall` (migration 0065) holds one row per landable planet
whose Live `Scan` carried a boolean `WasFootfalled`, or on which a Live
`scanorganic/1` message reported a species. A missing flag is unknown and writes
nothing. An exobiology scan proves a footfall. The row holds what a nearest-target search filters or ranks
by: position, arrival distance, the discovered, mapped and footfalled flags and
the observation time, keyed by text system address and numeric body ID. Names,
class, gravity and atmosphere stay in the body entity row.

`footfalled = true` is sticky in any order of arrival, because real traffic
includes a `false` after a `true` for the same body. Otherwise the newest scan
wins. A footfalled body cannot be a target again, so its row keeps only its
identity, the flag and the newest observation time. Projection runs even when
the entity receipt is a duplicate, so spool and archive replays fill the table.

Two rules bound the table. A scan in a system whose projected population is
above zero stores nothing and removes that body's row. Observations older than
180 days are refused, and each write removes up to four expired rows. Sticky
footfalls expire the same way when no scan has refreshed them.

An exobiology scan marks an existing or new row in its own transaction, at its own
observation time and under the same rules. It needs no position. It does so even
if the species was already known, because the footfall row can be older or
missing. An observation that a footfalled row already covers writes nothing.
`organic::mark_footfalls` does the same for stored species, in pages. A missing
table logs one warning and leaves the rest of the projection running.

Every writer locks its footfall row after all other rows, and one body per
transaction, so writers do not deadlock.

## Reported species

`edda_galaxy.body_organic` (migration 0067) holds one row per body and species
that a Live `scanorganic/1` message reported, with its genus, its color variant,
and the first and last time of such a report. `Log` and `Sample` are steps of one
sampling and report the same fact. `read_body_organic` returns the species of one
body.

- A row proves that somebody was on that body at those times, so its message also
  marks the body in [`body_footfall`](#reported-footfall). It says nothing about
  species that nobody reported, or about a commander's own samples. The complete
  genus list of a surface scan stays in `body_signal.genuses`, which these
  messages never change.
- The first time only moves back and the last time only moves forward. If reports
  disagree on the genus or variant of a species, the larger symbol in byte order
  wins. Every order of arrival and every repeat therefore gives the same row, and
  a message that adds nothing does not rewrite it.
- The message names and places its system under the same rules as other located
  messages. It creates no body entity, because it has no facts about the body
  except an optional name. A species on an unknown body is stored under its system
  address and body ID, and matches the body once a scan or dump supplies it.
- The message's latitude and longitude are not stored. They are one player's
  position at one scan, and senders add them from a separate status file. They do
  not say where else the species grows.
- A message is rejected as implausible if its scan type is not `Log` or `Sample`,
  its time is before the Odyssey release (2021-05-19), or its body ID or a symbol
  is missing or malformed. The published schema excludes `Analyse`, whose location
  can be wrong, and the first two steps always come before it. An archive import
  counts such a record and continues.

While the table is missing, the worker logs one warning and holds these messages
as `unsupported_schema`. An archive import stops, so that the file does not count
as read.

## Modules and ships for sale

`edda_galaxy.station_stock` (migration 0063) holds the newest list that EDDN
reported for a station: one row per market ID and `kind`, `module` from
`outfitting/2` and `outfitting/3` or `ship` from `shipyard/2`. The two
outfitting versions fill the same row and compete on observation time alone.
`symbols` is the complete list in lowercase, sorted and without repeats, with
the underscores of the game's own names. Any other character, such as a space, a
NUL or a non-ASCII letter, is removed from a symbol without being counted. A
symbol that ends up empty rejects the message. `observed_at` is when the list
was last seen, also if it was the same before.

No row means that nobody reported a list. An empty list is an observation and
replaces an older one. A message without a list updates only the station's name
and position. Of two lists with the same time, the longer wins, then the one that
sorts last, so the order of arrival does not matter. The list depends on what
the reporting commander may buy, so a newer report can lack a module that the
station still sells to others. Module prices from `outfitting/3` are not stored.

Only Live messages write here. The same transaction merges the station's name
and system into its `entity` row, newest first. The message has no system
address: when it names the stored system, the stored position keeps its address.
An older message therefore never moves a carrier back, although its list can
still be the newest one known. Without the table nothing is merged, and the
outcome is `unsupported_schema`, so the message stays held.

`read_station_stock` returns the lists of one station, and `find_stock` the
nearest stations that list a symbol, within at most 100 Ly. Both are library
functions without an API route. Spansh records have their own `outfitting` and
`shipyard` lists; `read_system` returns those, and this table does not have them
yet.

## Materials that fleet carriers trade

The bartender of a fleet carrier sells and buys on-foot materials. Live
`fcmaterials_journal/1` and `fcmaterials_capi/1` messages report both, and fill
two kinds of rows in `edda_galaxy.station_stock`: `material_sale` is what the
carrier sells, `material_purchase` what it buys. `symbols` follows the rules
above, and `items` has the price and quantity of each symbol: the stock of a
sale, or the number that the carrier still wants.

| | `fcmaterials_journal/1` | `fcmaterials_capi/1` |
| --- | --- | --- |
| Form | One list, each entry with a stock and a demand | Separate sales and purchases |
| Carrier | Market ID, callsign and display name | Market ID and callsign |
| Finished orders | Stock and demand of zero, without the side they were on | Only sales, with a stock of zero |
| Size of a purchase order | Missing | `total`, not stored |
| System or position | Missing | Missing |

Both forms compete on observation time alone, and each side has its own row. An
order with nothing left is not stored: nobody can use it, and only one form tells
which side it was on. An empty side is an observation and replaces an older list.
A side that is missing or null changes nothing. Of two lists with the same time,
the longer wins, then the one whose symbols sort last, then the one whose prices
and quantities do. A repeated list writes only its time, and a changed price
leaves the symbol index alone.

A message never creates, renames or moves a carrier, and writes no `entity` or
`evidence` row. It is deferred until something else has stored the carrier. The
callsign is the station's name already, and the display name is not stored. A
list with an impossible entry is rejected as implausible: a missing name, a
negative or fractional number, or a symbol that one side repeats.

`find_stock` with either kind returns the nearest carriers that sell or buy a
material, with the price, the quantity and the time of the list. A carrier
appears at its last reported position, and may have moved since.

## Validation and measurement

```sh
cargo test -p edda-galaxy -- --include-ignored
cargo clippy -p edda-galaxy --all-targets -- -D warnings
cargo run -p edda-galaxy --example measure-sample -- SAMPLE.jsonl 1000
```

Ignored integration tests exclusively use private disposable PostgreSQL fixtures.
They cover partial/missing/null/empty snapshots, shuffled replay, unsigned IDs,
Legacy separation, carrier relocation, exact identities, concurrency, crash and
rollback, winner refs, compact provenance, raw full facts, merged system reads,
fragment repacking, bounds, reader privileges, and schema integrity.

The example batches up to 64 systems/1 MiB and reports original JSONL bytes,
gzip-compressed original JSONL bytes, stored compressed payload bytes, decoded
record bytes, raw retained system bytes, and table heap/TOAST/index totals. The
fixture's cluster size is separately reported; its fixed costs are not record
schema bytes. Measurements are sample-only and never a full-galaxy extrapolation.
The operational limit remains local source plus database/index/overlays no more
than twice 118,495,356,573 source bytes; this crate does not claim that bound is
proved by a prefix sample or that PostgreSQL can enforce a whole-filesystem cap.

Final batched sample measurements (31 October 2026):

| Sample | JSONL bytes | Original JSONL gzip | Stored gzip payload | Total schema bytes |
| --- | ---: | ---: | ---: | ---: |
| Selected region: 7 systems, 166 bodies, 9 stations | 522,268 | 83,967 | 85,806 | 507,904 |
| Spread: 1,000 systems, 5,573 bodies, 1 station | 4,752,453 | 880,467 | 951,185 | 2,121,728 |

The regional sample used one chunk; the spread sample used sixteen. Both have
zero retained body entity rows. All schema index bytes were 163,840 and 434,176
respectively; the narrow system-to-chunk table including its index used 32,768
and 204,800 bytes. Timings were approximately 0.38 and 4.68 seconds. Per-table
heap/TOAST/index breakdowns are emitted by the example. These are finite prefix
samples and include small-table/page/index fixed costs, not a capacity forecast.

## Online indexes

`migrate` installs 0036 and audits the latest tracked schema. Upgrade explicitly
on a dedicated autocommit connection using `migrate_online`, or run:

```sh
cargo run -p edda-galaxy --example migrate-online
```

Set `DATABASE_URL` to the writer database. When it is unset, the helper uses
the usual PostgreSQL `PG*` connection variables. For the 0046 importer upgrade,
follow the [galaxy-sync operator steps](../docs/GALAXY-SYNC.md#upgrade-the-system-record-location-index).
The command also applies [migration 0064](../docs/GALAXY-SYNC.md#drop-the-xy-index-and-the-old-record-names),
which needs updated programs.

The helper rejects both SQLx transactions and literal SQL `BEGIN` before
changing session state.
It uses `lock_timeout=2s`, `statement_timeout=30min`, and concurrent index DDL;
it restores session settings when returning. Discard a connection if its future
is cancelled. Rerun the same command after a lock timeout or interruption.

0037 stores symbol strings only in a partial GIN `jsonb_ops` expression index.
The matching predicate is:

```sql
world='live' AND kind='station'
AND jsonb_path_query_array(data,
 '$.market.commodities ? (@.type() == "object").keyvalue().key'::jsonpath) ? $1
```

No commodity values or duplicate payloads are indexed. Committed migration
intent precedes concurrent DDL. Recovery checks every historical checksum and shape transition,
permits only the exact intended index, and drops an INVALID target index
concurrently before retrying. A valid completed build is finalized without
rebuilding. Untracked objects, other invalid indexes, or checksum/shape drift
fail closed. The 0036 and 0037 SQL, applied checksums, and recorded shapes stay unchanged.

0038 adds a narrow B-tree on `(data->'position'->>'systemAddress')` with the
identical `world='live' AND kind='station'` partial predicate. It supports regional
station lookups by stable system address without indexing payloads or prices.
The runner applies pending steps in order (36 → 37 → 38), preserving historical
shapes; only the latest pending step may own an incomplete index. Existing name
lookups retain their original station-system index.
