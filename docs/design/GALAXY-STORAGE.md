# Galaxy storage

Two schemas hold the galaxy. `galaxy` has the facts, in the typed tables that
this page describes. `edda_galaxy` has the state of the programs: import
progress, coverage, worker status, query performance and the map tiles.

Until revision 71796ebc there were two stores of facts, and neither was complete.
Spansh records were kept compressed in batches of 64 systems, and messages were
merged into one JSONB row per system, station or body. A search had to read both.
[What was measured there](#measurements-of-the-earlier-stores) led to the typed
schema.

## The typed schema

One schema, `galaxy`, holds what Eddington knows about the galaxy in Eddington's own
names, types and units. A Spansh dump and an EDDN message are only inputs: each
is parsed into its own source types, converted, and written to the same rows.
Nothing in a row says which format it came from, and no source document is
kept once its facts are stored.

### Rules

- **Rust and SQL define it.** The [model crate](../../edd-galaxy-model) holds
  the types, vocabularies and unit conversions; the migration holds the tables.
  Other interfaces are derived from them.
- **Absent, empty and zero differ.** `NULL` means that nobody reported a value.
  An explicit "none" has its own code, and an observed zero is zero.
- **Units are in the column name.** `radius_km`, `orbital_period_days`.
- **Facts are grouped, and a group has one time and source.** A report replaces
  a group only if it carries the whole group and is newer. A partial report
  fills blanks, and does not move the group's time. The mean anomaly is an
  exception: it is only true at the time of the scan, so a partial report fills
  it only while no whole one has been read, and a newer whole report without one
  clears it. [Orbits of a system](GALAXY-ORBITS.md#the-time-of-a-mean-anomaly)
  says why. So the order in which reports arrive doesn't change the result,
  unless all reports of a group are partial and disagree.
- **Known values have names; new values are kept and flagged.** Every vocabulary
  is a list of codes in the model crate. An unfamiliar value gets a code of its
  own at run time and is marked as unknown until a release names it.
- **Unfamiliar fields are held, not dropped.** They go to `unmapped_fact` as
  JSONB with their source, subject and path. They can be listed, and replayed
  once the model has a place for them. [Reading galaxy sources](GALAXY-SOURCES.md)
  lists what is left out on purpose.
- **Derived values aren't stored** unless a search needs an index on them.
  `body_value` is one: [`edd-exploration-scoring`](../../edd-exploration-scoring)
  computes it when a body is merged.

### Tables

| Table | One row is | Holds |
| --- | --- | --- |
| `system` | One star system | Position, population, government, economies, security, controlling faction and power, body counts, main star class |
| `body` | One star, planet, moon or barycenter | Parent, class, orbit, rotation, mass, radius, gravity, temperature, pressure, atmosphere and its gases, volcanism, terraforming state, surface materials, reserve level |
| `ring` | One ring or belt of a body | Class, mass, inner and outer radius |
| `body_signal` | One kind of signal, hotspot or genus on a body or ring | Count |
| `body_value` | A body worth more than 300,000 Cr to scan and map | Estimated credits, and the position of the system |
| `body_claim`, `body_organism` | Reported discovery, mapping and footfall of a body; one species on a body | When it was first and last reported |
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

A system address is a position: the [bits](../../edd-galaxy-model/src/address.rs)
name a cube between 10 and 1,280 light-years wide and the system's number in it.
The game generates most names from the same bits, so `system.name` is stored
only where the [scheme](../../edd-galaxy-model/src/names.rs) doesn't give it.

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

The earlier stores took 96 GiB for 47 million systems, so the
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
touching an index, against 0.14% of the earlier JSONB rows.

### Searches and the indexes they need

A search near a point reads the systems of the surrounding map cells, then their
bodies or stations by primary key, so most filters need no index of their own.
Indexes should stay below a quarter of the data.

| Search | Reads |
| --- | --- |
| System by name, with everything in it | Primary keys; name index for stored names |
| Systems by the start of a name | Name index; then primary keys and map cells of the cubes that the text allows, or the region index |
| Systems in an area of the map | Map cells, from the center of the area outward |
| Routes | Map cells of `system` along the straight line, first a part of the systems of crowded ones |
| Systems near a point by population, allegiance, government, economy, power or star class | Map cell of `system` |
| Bodies near a point by class, landing, materials, atmosphere, volcanism or terraforming | Map cell, then `body` |
| Valuable bodies near a point | Map cell of `body_value`, which has the position, then `body`; [an optional index](#the-most-valuable-bodies-of-a-wide-radius) by value for a wide radius |
| Rings, hotspots and biology near a point | Map cell, then `ring` and `body_signal`; `body_signal` by signal for rare ones |
| Buy or sell a commodity near a point; trade loops | Map cell of `station`, then `market`; `market` by commodity and price for the best in the galaxy |
| Stations by service, module, ship, pad, type, owner or distance | Map cell of `station`; module and ship arrays for rare items |
| Presence of a minor faction; conflicts nearby | `system_faction` by faction; map cell, then `system_conflict` |
| Resource sites, beacons and Titans | `system_signal` by kind |
| Material traders and brokers; farming sites paired with the nearest trader | `station` by service; ranked in memory |
| Prices, influence and population over time | Primary keys of the history tables |
| Studies of all bodies | Scan of `body` |

### The most valuable bodies of a wide radius

A search for bodies by value has to see its whole radius, because the best one can be
at the edge. Beyond about 500 light-years a shell has as many map cells as one
statement may read, so a radius of 10,000 light-years needs about 6,400 statements.

At 500 light-years or more, a value-ranked search first checks for a valid
`body_value_best` B-tree on the right table with the value as its leading key
and no partial predicate. This check gets at most 100 ms or a quarter of the
budget, whichever is less. If it times out, the walk uses the remaining time.
With the index the ranking takes one more statement. It goes down the
values of the whole galaxy, passes those that are too far away or that a filter
refuses, and ends when no later value can be in the answer. Equal values rank by
distance, address and body ID, as in a walk. The statement gets half the remaining time. If
that is not enough, its rows are dropped and the walk gets the rest, so
`searched_radius_ly` never says more than the walk has seen. Searches of less than
500 light-years and those for the nearest bodies always walk.

No migration creates the index. Without it the search walks. Before opting in,
measure write overhead on a representative copy, check free space for the index
and temporary build files, and allow for extra write-ahead log. Run
[`body_value_best.sql`](../../edd-galaxy-search/sql/body_value_best.sql) as the table
owner outside a transaction. The concurrent build permits writes but consumes I/O.
Check the definition and validity afterward. An existing name makes the script
skip creation even if the index is invalid.

```sql
SELECT indisready, indisvalid, pg_get_indexdef(indexrelid)
FROM pg_index WHERE indexrelid = to_regclass('galaxy.body_value_best');
```

After confirming the index belongs to this change, use
`DROP INDEX CONCURRENTLY galaxy.body_value_best` outside a transaction to roll
back or to remove a failed build before retrying.

Measured with a limit of 20 on 300,000 generated values, of which a fifth are within 500
light-years of the center, and 1.2 million bodies. The server and the optimized
program ran on one busy laptop, with the pages in memory:

| Search | Radius, ly | Walk: statements | ms | Pages | Index: statements | ms | Pages |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Any | 100 | 5 | 11.8 | 8,511 | as the walk | | |
| Any | 500 | 11 | 234 | 457,728 | 2 | 2.4 | 531 |
| Any | 2,000 | 61 | 2,655 | 603,007 | 2 | 1.7 | 531 |
| Any | 10,000 | 79, to 2,205 ly | 4,011 | 638,993 | 2 | 1.6 | 530 |
| Earthlike, 1 in 100 | 10,000 | 81, to 2,227 ly | 4,025 | 406,527 | 2 | 5.3 | 10,389 |
| No match | 10,000 | 80, to 2,227 ly | 3,988 | 431,653 | 2 | 291 | 666,177 |
| Any, with nothing near | 500 | 11 | 18.2 | 110 | 2 | 27.3 | 1,829 |
| Any, with nothing near | 2,000 | 61 | 2,321 | 678 | 2 | 27.2 | 1,829 |

One of the statements looks for the index. The walks to 10,000 light-years ended at the
usual limit of 4 seconds. Much of a walk's time goes to its lists of map cells, also
where they are empty.

The two cases to watch are a filter that almost nothing passes and a place with
nothing near it. The first reads the body of every value in the radius, the second the
whole index, so both grow with the table. On a large one they can use up their
half of the time, up to 2 seconds, and leave the walk the other half.

The index takes 49 bytes per value, against 120 for the table with its other two
indexes. Changing 10,000 scattered values right after a checkpoint took 1,192 ms
and 55 MB of write-ahead log with it, and 141 ms and 33 MB without it. Two earlier
runs with the index took 237 and 564 ms. Timings vary with load. Most of
that log is whole pages, so changes to neighboring rows cost less. To measure again:

```sh
cargo test --release -p edd-galaxy-search --test body_value -- --ignored --nocapture manual_
```

### History

`price_history` gets a row when a buy or sell price changes, not when only
supply or demand does. `influence_history` and `population_history` work the
same way. One day of EDDN changed 63,000 prices, 11,000 influences and 1,800
populations.

Every change stays for 30 days. Of older days only the last change of a price or
an influence stays, which is the value that the next day starts with.
The program that merges the messages goes through these days one at a time, and so
does `eddington galaxy-store thin`. A late report about a day that is done can leave a
second row for it, which does no harm.

## Why not the alternatives

| Layout | Why not |
| --- | --- |
| Merge EDDN into the 64-system record chunks | Each message would rewrite 122 KB and about 57 location rows |
| One JSONB row per system, station and body | More than three times the space, no types, and every index is an expression over the document, so any change updates all of them |
| One compressed record per system, with a few typed columns | No smaller than typed columns, and a filter on anything else has to decompress it |
| Two stores behind one read function | Two write paths and two copies of the same facts |

## Searches

[`edd-galaxy-search`](../../edd-galaxy-search) only reads the typed tables. The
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
| The best systems to claim, by [points](../GALAXY-SEARCH.md#systems-to-colonize) | `find_colonies` |
| Where somebody can be helped or hindered, by the [rules](../POLITICS.md#the-rules-behind-it) of the game | `find_opportunities` |
| How they changed in one place | `read_history` |
| Numbers without a system in a boxel | `find_gaps` |
| A [route](../ROUTES.md) with few jumps, several legs, or the jumps between some stops | `plot_route`, `plot_legs`, `count_jumps` |
| One system, or the stops of a route, with everything in them | `read_systems` |
| One station with its market and outfitting | `read_station` |
| The values that a filter knows | `list_terms` |
| How many systems of a boxel [nobody reported](../BOXEL-ESTIMATES.md) | `boxel_estimate::estimate_missing` |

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

## Measurements of the earlier stores

From a store of 47.4 million systems. Figures about records come from 348 sampled
batches (19,852 systems).

| Measurement | Value |
| --- | ---: |
| Records of Spansh, with their index | 56.4 GiB |
| JSONB rows for EDDN and searches, with their indexes | 39.9 GiB |
| Average JSONB row: system / station / body | 371 / 6,430 / 1,006 bytes |
| Record of one system as JSON | 5,750 bytes mean, 942 median, 45 KB at p99 |
| Stored bytes per system: gzip, batches of 64 | 979 |
| Stored bytes per system: zstd, one each, shared 110 KB dictionary, level 19 | 749 mean, 145 median, 6.0 KB at p99 |
| Updates of a JSONB row that touched no index | 68 thousand of 50 million (0.14%) |

Updates touched every index because each was an expression over the one JSONB
column, so PostgreSQL saw any change to the document as a change to an indexed
column. Typed columns remove that cost.

Compressed records are expensive to update. EDDN reports busy systems, which have
36 stations on average:

| What one message rewrites | Mean bytes | At 18.5 such messages a second |
| --- | ---: | ---: |
| The batch of 64 systems (gzip) | 122,400 | 195 GB a day |
| The record of one system (zstd level 9) | 25,900 | 41 GB a day |
| That record without stations (zstd level 9) | 3,900 | 6 GB a day |

The sample is small: 256 consecutive messages about 68 systems.
