# Galaxy storage

Status: the first three sections describe the tables in use. The typed schema
is the target; "Plan" says which parts exist.

## Is everything in one store?

No. Public facts about a system are split between two stores, and neither has
all of them:

| Store | Has | Lacks |
| --- | --- | --- |
| System records (`system_record_chunk`, found through `system_record_location`) | The complete Spansh record of each system: every body, ring, station, shipyard and outfitting list, with a time and source per field | Everything learned from EDDN |
| `entity` | One JSONB row per system, station or body, with the newest value of each projected field from Spansh **and** EDDN | Spansh bodies, and most Spansh system and station fields |

The record store is larger because it has far more in it, even though it is
compressed. A sampled system averages 5,750 bytes of record JSON and 4.5
bodies, stored in 979 bytes. An `entity` system row usually has a name and
coordinates and little else.

A reader that wants everything known about a system must merge both stores
field by field and keep the newest observation.

## What each table is for

"Authority" means no other table can rebuild it.

| Table | One row is | Role |
| --- | --- | --- |
| `system_record_chunk` | Up to 64 complete system records in one gzip payload | Authority for Spansh facts |
| `system_record_location` | One system's chunk and position in it, with a digest of its source record | Locator |
| `entity` | The newest projected fields of one system, station or body | Authority for EDDN facts; search projection for Spansh names, positions, stations and markets |
| `evidence` | One accepted observation batch and its source | Duplicate detection and field provenance |
| `body_signal` | Signals and genera of one body or ring | Derived from both stores |
| `body_value` | Estimated scan value of one valuable body | Derived from both stores |
| `body_footfall` | Latest reported footfall flags of one landable body, or proof of a visit | Authority for those flags: `entity` does not keep them |
| `body_organic` | One species reported on one body, with the first and last time | Authority: no other table keeps species |
| `station_stock` | Newest reported modules or ships for sale at one station, or materials that one fleet carrier sells or buys, with prices | Authority for the lists from EDDN |
| `explorer_tile`, `explorer_generation` | One map tile, and one complete set of tiles | Derived from `entity` |

The remaining tables hold import progress, coverage, worker status, backfill
cursors and timing. They carry no galaxy facts.

## Measurements

Sizes come from one store that covers about 47.4 million systems. Record
figures come from 348 randomly sampled chunks (19,852 systems).

| Measurement | Value |
| --- | ---: |
| `system_record_chunk` | 47.3 GiB |
| `system_record_location`, with indexes | 9.1 GiB |
| `entity` table and TOAST | 23.6 GiB |
| `entity` indexes | 16.3 GiB |
| Total for these tables | 96.3 GiB |
| Entity rows, by sample | 98% systems, 2% stations, 0.2% bodies |
| Average entity row: system / station / body | 371 / 6,430 / 1,006 bytes |
| Bodies per system record | 4.5 |
| Body JSON without stations | 750 bytes mean |
| System record JSON, with field stamps | 5,750 bytes mean, 942 median, 45 KB at p99 |
| Stored bytes per system: gzip batches of 64 (today) | 979 |
| Stored bytes per system: one gzip payload each | 1,386 |
| Stored bytes per system: one zstd payload each, shared 110 KB dictionary, level 19 | 749 mean, 145 median, 6.0 KB at p99 |
| The same at level 9 / level 3 | 866 / 951 |
| zstd time per system: level 19 / 9 / 3 / decompress | 5,400 / 180 / 80 / 6 µs |
| Station record JSON, with shipyard, outfitting and market | 28 KB mean |
| Stored bytes per station record: zstd, shared dictionary, level 9 | 1,881 |
| EDDN messages applied | 88,000 an hour, about 25 a second |
| Entity updates that stayed heap-only (HOT) | 68 thousand of 50 million (0.14%) |
| Read and decode rate of one record backfill | about 3,300 systems/s |

The zstd dictionary was trained on half of the sampled chunks and measured on
the other half. Compressing each system by itself with a shared dictionary
takes **less** space than batching 64 systems without one, so batching no longer
has to be the price of compression.

Heap-only updates are rare because every `entity` index other than the primary
key is an expression over the one `data` column. PostgreSQL sees any change to
`data` as a change to an indexed column and writes a new entry in every index
that covers the row. A single changed field on a system updates five indexes,
even when no indexed value changed. Typed search columns, kept apart from the
payload that changes often, remove that cost.

Of these indexes only `galaxy_system_xy` is redundant. `galaxy_station_address`
can show no scans on a store that nobody has searched yet, but regional searches
and batch reads use it for every station lookup.

### What an EDDN message would rewrite

EDDN reports busy systems, so average record sizes understate its cost. In 256
consecutive messages, 190 changed system or body facts, across 68 systems. 50 of
those systems had a Spansh record:

| Payload rewritten | Mean bytes per message | At 18.5 such messages a second |
| --- | ---: | ---: |
| The whole 64-system chunk (gzip) | 122,400 | 195 GB a day |
| One system's record, stations included (zstd level 9) | 25,900 | 41 GB a day |
| One system's record without stations (zstd level 9) | 3,900 | 6 GB a day |

These systems average 36 stations each, and their shipyards, outfitting lists
and markets are most of the record. Leaving stations out changes the galaxy-wide
average little (825 bytes per system instead of 866).

Messages also arrive in bursts about one system. Merging each system once for
this group of messages, which spanned 11 seconds, would mean 2.8 times fewer
rewrites, or about 2 GB a day. WAL adds at least as much again in every row. The
sample is small; repeat it over a longer period before building on it.

## The typed schema

One schema, `galaxy`, holds what Edda knows about the galaxy in Edda's own
names, types and units. A Spansh dump and an EDDN message are only inputs: each
is parsed into its own source types, converted, and written to the same rows.
Nothing in a row says which format it came from, and no source document is
kept once its facts are stored.

### Rules

- **Rust and SQL define it.** The [model crate](../../edda-galaxy-model) holds
  the types, vocabularies and unit conversions; the migration holds the tables.
  Other interfaces are derived from them.
- **Absent, empty and zero differ.** `NULL` means that nobody reported a value.
  An explicit "none" has its own code, and an observed zero is zero.
- **Units are in the column name.** `radius_km`, `orbital_period_days`.
- **Facts are grouped, and a group has one time and source.** A report replaces
  a group only if it carries the whole group and is newer. A partial report
  fills blanks, and does not move the group's time. So the order in which
  reports arrive doesn't change the result, unless all reports of a group are
  partial and disagree.
- **Known values have names; new values are kept and flagged.** Every vocabulary
  is a list of codes in the model crate. An unfamiliar value gets a code of its
  own at run time and is marked as unknown until a release names it.
- **Unfamiliar fields are held, not dropped.** They go to `unmapped_fact` as
  JSONB with their source, subject and path. They can be listed, and replayed
  once the model has a place for them. [Reading galaxy sources](GALAXY-SOURCES.md)
  lists what is left out on purpose.
- **Derived values aren't stored** unless a search needs an index on them.
  `body_value` is one: [`edda-exploration-scoring`](../../edda-exploration-scoring)
  computes it when a body is merged.

### Tables

| Table | One row is | Holds |
| --- | --- | --- |
| `system` | One star system | Position, population, government, economies, security, controlling faction and power, body counts, main star class |
| `body` | One star, planet, moon or barycenter | Parent, class, orbit, rotation, mass, radius, gravity, temperature, pressure, atmosphere and its gases, volcanism, terraforming state, surface materials, reserve level |
| `ring` | One ring or belt of a body | Class, mass, inner and outer radius |
| `body_signal` | One kind of signal, hotspot or genus on a body or ring | Count |
| `body_value` | A body worth more than 300,000 Cr to scan and map | Estimated credits, and the position of the system |
| `body_claim`, `body_organism` | Reported discovery, mapping and footfall of a body; one species on a body | As today |
| `station` | One station, settlement, megaship or carrier | Type, system, body and surface position, owner, government, economies, services, landing pads, docking access, and the modules and ships for sale |
| `market` | One commodity at one station | Buy and sell price, supply and demand |
| `codex_entry`, `codex_sighting` | One entry of the game's codex; that entry in one system or on one body | The game's symbols; the galactic region, and when it was first and last logged |
| `carrier_material` | What one carrier sells, or what it buys, at its bar | On-foot materials with their prices and quantities |
| `faction`, `system_faction` | One minor faction; its presence in one system | Allegiance and government; influence, happiness and states |
| `system_conflict`, `system_power` | A war or election; a power's progress in a contested system | Both sides, stakes and days won; progress |
| `system_signal` | One signal source in a system, such as a resource site, beacon or Titan | Kind, and when it was last seen |
| `price_history`, `population_history`, `influence_history` | One change | The value from that time on |
| `commodity`, `module`, `ship`, `onfoot_material` | One item of trade | The game's symbol and ID, name and category |
| `term` | One value of one vocabulary | Its code, its name, and whether the model knows it |
| `sector`, `region` | A named part of the galaxy | Where it starts |
| `unmapped_fact` | One fact that the model has no place for | The source's JSON |
| `held_message` | One message about a place that is [not stored yet](GALAXY-SOURCES.md#messages-that-come-before-their-place) | The message, and what it waits for |
| `progress`, `source_position`, `migration` | A finished step of the first load; how far a source is merged; an applied migration | |

Materials and gases are columns of `body`, not rows. There are 25 and 13, an
absent one costs one bit, and a filter such as "polonium above 1%" reads no
second table. Services, modules and ships are arrays of codes on `station`,
because a report always replaces the whole list. Commodities are rows, because
searches compare their prices.

### Names follow from addresses

A system address is a position: the [bits](../../edda-galaxy-model/src/address.rs)
name a cube between 10 and 1,280 light-years wide and the system's number in it.
The game generates most names from the same bits, so `system.name` is stored
only where the [scheme](../../edda-galaxy-model/src/names.rs) doesn't give it.

Checked against a dump of 203,339,502 systems:

| Check | Systems |
| --- | ---: |
| Position lies in the cube of the address | all |
| Name follows from the address and its 1,280 light-year sector | 198,039,139 |
| Name follows from the address and one of 424 hand-placed regions | 5,148,849 |
| Name is stored | 151,514 |

A generated name needs no index: it is turned into an address and read by primary
key. The start of one is turned into the cubes that it can mean, which are a part
of the map. Only the hand-placed regions have no known extent, so the systems that
they name have a small index. Stored names have one too. A body stores the part after its system's
name, or its own name.

### Size

Every 50th batch of 5,000 systems of that dump was loaded, 4,069,999 systems in
all, and then indexed. Times 50 that is:

| Part | Rows in the dump | Data, GiB | Indexes, GiB | Estimated before, GiB |
| --- | ---: | ---: | ---: | ---: |
| `body` | 686 million | 98.4 | 20.2 | 115 |
| `system` | 203 million | 14.7 | 8.2 | 22 |
| `ring` | 95 million | 6.1 | 2.8 | 8 |
| `market` | 105 million | 5.8 | 4.0 | 9 |
| `body_signal` | 42 million | 1.8 | 2.0 | 3 |
| `station` | 865 thousand | 0.3 | 0.2 | 1 |
| **Total** | | **127** | **38** | **about 160** |

The tables in use take 96 GiB for the 47 million systems they cover, so the
whole galaxy needs less than twice the space of a quarter of it. Primary keys
are 25% of the data, and all other indexes together are 5%.

Before that, a sample of 17,008 systems was used to choose between layouts.
In that sample one JSONB object per body took 3.4 times as much space as
typed columns, and one row per material and gas 2.7 times. A compressed copy of
each Spansh record was no smaller than typed columns (1,032 against 999 bytes
per system), and can't be searched.

### Speed

Measured on a laptop, with one connection that merges:

| Work | Time | Write-ahead log |
| --- | ---: | ---: |
| Load the sample above, with 6 connections, while reading the whole dump | 549 s | |
| Build its keys and indexes | 12 s | |
| Merge 35,880 large systems, 7.5 GB of dump records | 164 s | |
| Merge the 1,054,000 messages of one day into those | 355 s | 3.4 GB |

A day of messages takes six minutes, about 120 times faster than they arrive.
91% of the changed `system` rows and 78% of the `body` rows were updated without
touching an index, against 0.14% of `entity` rows.

### Searches and the indexes they need

A search near a point reads the systems of the surrounding map cells, then their
bodies or stations by primary key, so most filters need no index of their own.
Indexes should stay below a quarter of the data.

| Search | Reads |
| --- | --- |
| System by name, with everything in it | Primary keys; name index for stored names |
| Systems by the start of a name | Name index; then primary keys and map cells of the cubes that the text allows, or the region index |
| Systems in an area of the map | Map cells, from the center of the area outward |
| Systems near a point by population, allegiance, government, economy, power or star class | Map cell of `system` |
| Bodies near a point by class, landing, materials, atmosphere, volcanism or terraforming | Map cell, then `body` |
| Valuable bodies near a point | Map cell of `body_value`, which has the position, then `body` |
| Rings, hotspots and biology near a point | Map cell, then `ring` and `body_signal`; `body_signal` by signal for rare ones |
| Buy or sell a commodity near a point; trade loops | Map cell of `station`, then `market`; `market` by commodity and price for the best in the galaxy |
| Stations by service, module, ship, pad, type, owner or distance | Map cell of `station`; module and ship arrays for rare items |
| Presence of a minor faction; conflicts nearby | `system_faction` by faction; map cell, then `system_conflict` |
| Resource sites, beacons and Titans | `system_signal` by kind |
| Material traders and brokers; farming sites paired with the nearest trader | `station` by service; ranked in memory |
| Prices, influence and population over time | Primary keys of the history tables |
| Studies of all bodies | Scan of `body` |

### History

`price_history` gets a row when a buy or sell price changes, not when only
supply or demand does. `influence_history` and `population_history` work the
same way. One day of EDDN changed 63,000 prices, 11,000 influences and 1,800
populations.

Every change stays for 30 days. Of older days only the last change of a price or
an influence stays, which is the value that the next day starts with.
The program that merges the messages goes through these days one at a time, and so
does `edda-galaxy-store thin`. A late report about a day that is done can leave a
second row for it, which does no harm.

## Why not the alternatives

| Layout | Why not |
| --- | --- |
| Merge EDDN into the 64-system record chunks | Each message would rewrite 122 KB and about 57 location rows |
| One JSONB row per system, station and body | More than three times the space, no types, and every index is an expression over the document, so any change updates all of them |
| One compressed record per system, with a few typed columns | No smaller than typed columns, and a filter on anything else has to decompress it |
| Keep both stores behind one read function | Keeps both write paths and two copies; this is what reads do today |

## Searches

[`edda-galaxy-search`](../../edda-galaxy-search) only reads the typed tables. The
[search guide](../GALAXY-SEARCH.md) has its API routes, MCP tools and filters.

| Question | Function |
| --- | --- |
| Systems by name, age, population, society, power, star, factions, conflicts, signal sources, bodies, or fit to colonize | `find_systems` |
| Bodies by class, surface, materials, signals, rings, reserve level, value and footfall | `find_bodies` |
| Stations by type, place, pad, owner, services, modules and ships | `find_stations` |
| Where to buy or sell a commodity, carriers included, and who sells rare goods | `find_markets` |
| Pairs of stations with the best cargo there and back | `find_trades` |
| Hotspots of a mineral, with the best prices for it | `find_hotspots` |
| Bodies with the most of a raw material, each with the nearest trader | `find_materials` |
| Fleet carriers that sell or buy an on-foot material | `find_carrier_materials` |
| Where population, influence or prices changed | `find_changes` |
| How they changed in one place | `read_history` |
| One system, or the stops of a route, with everything in them | `read_systems` |
| One station with its market and outfitting | `read_station` |
| The values that a filter knows | `list_terms` |

A search near a point has no index for its filters. It reads the map cells around
the point in shells, from the inside out, follows the keys to the other tables,
and keeps the rows that match. With enough rows it stops, so what is common is
found at once, and what is rare costs as much as the space it has to look through.
When the time is up the search answers with what it has, `search_complete` is
false, and nothing is missing nearer than `searched_radius_ly`. A search that
ranks, for example by price, has to see the whole radius first.

A trade pair is computed and not stored: the nearest markets are read once, at
most 1,500, and compared in memory.

No source says which materials a trader exchanges. The search goes by the
economy of the station: raw at extraction and refinery, manufactured at
industrial, encoded at high tech and military.

For questions about all bodies at once, such as a statistical model, read
`galaxy.body` directly. Its columns have units in their names, and
`galaxy.term` explains the codes. With a copy of the tables on another server, a
long scan doesn't slow the searches.

## Plan

Each step ships alone. Up to step 7 the retained tables stay as they are, and the
programs that write them don't change. So each of these steps can be undone with
`DROP SCHEMA galaxy CASCADE`.

1. **Model crate.** Addresses, names, vocabularies, units, and the types of a
   report about one system. *Done.*
2. **Parsers.** Spansh and EDDN into those types, with a report of every field
   and value that has no place. *Done,* and
   [checked](GALAXY-SOURCES.md#what-was-checked) over a complete dump and a day
   of EDDN.
3. **Tables and writer.** The [store crate](../../edda-galaxy-store): the
   migrations and one way to merge a report from either source. *Done.*
4. **Load.** Copy a complete dump into the empty tables and build the indexes.
   A load can be interrupted and started again. *Done:*
   `edda-galaxy-store load` and `finish`.
5. **Follow.** One more program reads the capture spool and the dumps that
   `maintain` downloaded, and merges them. It has its own position in both, so
   the EDDN worker and the importer don't notice it. The order of steps 4 and 5
   doesn't matter to a fact, because an older report never replaces a newer one.
   Species and footfall are copied from the tables in use, which no source can
   give again. *Done:* `edda-galaxy-sync follow-galaxy` and `copy-to-galaxy`;
   [how to run them](../../ops/galaxy-import/README.md#fill-and-follow-the-typed-tables).
6. **Compare.** Read sampled systems from both layouts and count every
   difference. *Done:* `edda-galaxy-sync compare-galaxy`.
7. **Switch readers,** one search at a time.
8. **Switch writers.** `maintain` merges dumps and messages into the typed tables
   only, and the worker is no longer needed. One setting of the sync root changes
   this and changes it back. *Done:* `edda-galaxy-sync configure-store`;
   [how to change](../../ops/galaxy-import/README.md#use-only-the-typed-tables).
9. **Drop the old tables.** The only step that needs a
   [backup](../GALAXY-STATE-PLAN.md#back-up-and-restore) to undo. Before it, keep
   the observations of Legacy and unknown game versions, which the typed schema
   doesn't hold, and check that nothing reads the old tables.
   *Done:* `edda-galaxy-sync drop-retained`, which records it as migration 0082,
   because `migrate` refuses a database whose tables were changed in another way;
   [how to run it](../../ops/galaxy-import/README.md#drop-the-retained-tables).

### Open questions

- Whether the opt-in [tiered layout](../GALAXY-TIERED-RESIDENCY.md) is still
  needed. It solves the same problem with spatial packing and could be retired
  instead of kept as a third layout.
