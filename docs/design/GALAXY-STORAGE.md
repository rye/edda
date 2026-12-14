# Galaxy storage

Status: the first section describes current tables. The target layout and its
migration are proposed and not implemented.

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

## Options

Estimates use the measurements above, 47.4 million systems and 25 EDDN messages
per second.

### A. Merge EDDN into the 64-system chunks

`entity` becomes a slim index and no new table is needed. But each message must
read, decode, merge and rewrite a whole chunk, plus about 57 location rows,
because a chunk is addressed by its content. At the measured rate that is about
195 GB of new payload and 90 million location updates a day, before WAL. It
also puts every EDDN write behind the record write lock that imports hold.
Rejected.

### B. One `entity` row per body

Every fact becomes a row that SQL can query. 47.4 million systems with 4.5
bodies each is about 215 million more rows. At the measured 1,006 bytes per
body row and 128 bytes per primary key entry that adds about 225 GiB, which more
than triples the total. Each imported system would write about 5.5 rows instead
of one, and the widest facts would still need JSON. Queries for bodies by
property already have sparse derived tables (`body_signal`, `body_value`) that
hold a few million rows. Rejected.

### C. Keep both stores behind one read function

Nothing is rewritten, and callers stop seeing the split. Storage, the index
writes on every update and the two write paths all remain, and derived tables
still need two inputs. Necessary now, but not the end state.

### D. One row per system and one per station (recommended)

| Table | One row is | Columns |
| --- | --- | --- |
| `system` | One system | Address, name, coordinates and other searched fields as typed columns; the merged system and body record, with field stamps, as one zstd payload |
| `station` | One station or carrier | Market id, system address and searched fields as typed columns; the market in its own column; the rest of the merged record, including services, shipyard and outfitting, as a separate zstd payload |

Spansh and EDDN both merge into these rows with the existing newest-observation
rule, under a lock on that one row. `system_record_chunk`,
`system_record_location` and `entity` go away, as do chunk repacking, reference
counts and the global record write lock. Reading everything about a system is
one primary-key read plus an index read of its stations.

Stations are kept out of the system record for three reasons: they are most of
what an EDDN message would otherwise rewrite, fleet carriers move between
systems, and commodity searches need an index on markets.

Estimated size:

| Part | GiB |
| --- | ---: |
| System record payloads at 825 bytes | 36 |
| TOAST overhead, and free space in pages for heap-only updates | 5 |
| Typed columns, about 140 bytes per row | 6 |
| Primary key on an 8-byte address, two name indexes, X/Z index | 8 |
| Stations and their indexes | 8 |
| **Total** | **about 63, against 96 today** |

PostgreSQL moves a payload out of line only when the whole row exceeds about
2 KB. In the sample that is 16% of systems, which hold 70% of the payload bytes.
The other 11 GiB stay in the table, so a scan of `system` reads about 17 GiB.

This assumes zstd level 9 everywhere. Level 19 would save about 5 GiB, but
compressing 47.4 million systems at 5.4 ms each takes 71 core-hours, against
about 2.4 at level 9. At level 9, compressing for EDDN takes about 1% of one
core.

An EDDN message rewrites one payload of about 3.9 KB, or about 6 GB a day, and
about 2 GB if the worker merges each burst once. When only the payload changes,
no indexed column changes and the update can stay heap-only. Market updates cost
about what they do today: station rows already hold the market, and an update to
that column leaves the station's other payload alone.

#### What each update costs

A trial compared the two row shapes in a local PostgreSQL 18 with one million
systems. It replayed 15 minutes of system and body changes at the measured rate
(16,650 messages, one commit each, 2.8 in a row per system) after a checkpoint,
twice. Records were 3.9 KB of incompressible bytes.

| Row shape | Heap-only updates | WAL per 15 minutes | WAL per day |
| --- | ---: | ---: | ---: |
| JSONB `entity` system row with its five indexes (today) | 0% | 195–199 MB | about 19 GB |
| `system` row, written once per message | 100% | 112–129 MB | about 12 GB |
| `system` row, written once per burst | 100% | 65–79 MB | about 7 GB |

The trial covers only large system records, which are stored out of line.
Smaller records stay in the table, so their updates are heap-only only when the
page has free space; the fill factor must leave some, and step 5 should measure
it. Station, body and evidence writes come on top
in both layouts. A larger table spreads updates over more pages, so expect more
WAL for full-page images in every row.

- **Indexed columns.** Address, name and coordinates don't change once a system
  is known, so in practice only a system's first message writes index entries.
  Setting a column to the value it already has keeps the update heap-only. The
  rule that protects this: never index an observation time or any other value
  that changes with every message. Population, allegiance and similar values
  change rarely and can be indexed. The share of live messages that change an
  indexed value hasn't been measured.
- **Bloat.** Without vacuum the trial grew 69 MB in 15 minutes, or about 7 GB a
  day, almost all of it replaced payloads. After a vacuum the next window mostly
  reused that space. Payload churn is about 5 million TOAST rows a day, which
  the default 20% threshold would let build up for days. Set a scale factor near
  1% on the TOAST table so vacuum runs daily and dead space stays at a few GB.
- **Merging bursts.** The EDDN worker should group the messages of one
  acknowledged batch by system and write each system once. That removes about
  40% of the WAL and two thirds of the decode and compression work. It needs no
  delay or new state: if the batch fails, nothing is acknowledged and it is
  replayed.

#### The compression dictionary

Every payload needs the dictionary it was written with, so the dictionary is
part of the data.

- **What it saves.** Without it a record averages 1,226 bytes instead of 825,
  about 18 GiB more. That would still be smaller than today.
- **Where it lives.** In a `record_dictionary` table (version, bytes, SHA-256)
  and as a file in the repository that the binary embeds. Either copy can
  restore the other. A dictionary is about 110 KB of public Spansh text.
- **Versions.** Rows are only ever added. Each payload starts with a format byte
  and its dictionary version, and version 0 means no dictionary. A retrained
  dictionary gets a new version, and old payloads stay valid until something
  rewrites them. Migrations refuse to remove a version.
- **Backups.** The table belongs to the same backup component as `system` and is
  restored first. Restore checks the SHA-256 and then decodes a sample of each
  version.
- **If both copies are lost,** payloads of that version can't be decoded. Typed
  columns and stations are unaffected. Spansh facts return with a full dump
  import, and EDDN facts only as far back as the message archives are replayed.

#### Observation times and the original record

Each payload keeps the time and source of every field, in the form chunks use
today: one shared stamp per object plus the exceptions. The measured sizes
include them; they cost about 34 bytes per system. Merging compares each field
with its own stamp, so an older dump can't overwrite a newer EDDN value, and the
other way round. Equal times keep the existing rule: a directly observed
value beats a backfilled one, and otherwise a hash of the value decides.

Two things must be settled before both sources share a record:

- Spansh and EDDN name or scale some fields differently (for example signal
  lists, radius and gravity). Each needs one canonical name and unit. Where no
  exact conversion exists, both stay under separate names.
- The stamp keeps the source, so a bad source can be found. But a merged field
  has only its newest value; the value it replaced is gone.

**Proposed decision:** don't keep the original Spansh record. Today's chunks
don't either: they hold merged facts from every dump imported so far. Removing a
bad source means deleting its fields and importing a dump again. `system` keeps
the source digest that lets an unchanged dump record be skipped, and that repair
must clear it, or the import would skip the system.

#### Derived tables and indexes

| Today | With `system` and `station` |
| --- | --- |
| `body_signal`, `body_value` and any later table of body facts | Keep their shape and keys. They are filled from one merged record instead of two stores, which removes the rule for choosing between them. |
| Any narrow station search table | Keeps its shape, filled from `station`. |
| Partial indexes on `entity` system fields | Plain indexes on typed columns. Each build scans about 17 GiB instead of 24 and parses no JSON. |
| Explorer tiles, coverage and the density map, which scan every system in `entity` | Read typed columns: coordinates, population, allegiance, economy and the time of the newest observation. That time changes with every message, so it must not be indexed. |
| Partial indexes on `entity` station fields | Indexes on typed `station` columns. The commodity index is an expression over the market column. |

Derived tables key systems by decimal text. They can join through a cast until
they are rebuilt with the 8-byte key. Any index a search relies on has to exist
on the new tables before step 6 switches readers.

### Comparison

| | Total size | EDDN write per system or body message | Import write per system | Read a whole system | Rollback |
| --- | ---: | --- | --- | --- | --- |
| Today | 96 GiB | 1 to 3 JSONB rows and all their indexes | Share of a chunk, 1 location row, 1 entity row | Merge two stores | — |
| A | about 75 GiB | 122 KB chunk and 57 location rows | As today | One chunk | Restore the projection |
| B | about 320 GiB | 1 to 3 rows and all their indexes | 5.5 rows | Many rows | Drop the body rows |
| C | 96 GiB | As today | As today | Merge two stores in one place | Revert code |
| **D** | **about 63 GiB** | One 3.9 KB payload | One row and its stations | One row and its stations | Switch readers back |

## Plan

Each step can ship alone, and each before the last can be undone without a
restore.

1. **Name things for what they hold, and describe them.** The record tables were
   called `baseline_chunk` and `baseline_system`. Renames change only the
   catalog, but programs that use the old names need a restart.
2. **One read path.** System and body reads merge both stores by the
   newest-observation rule in one function. This is option C, and it fixes the
   interface that later steps reimplement.
3. **Remove the X/Y index** now that all searches use X/Z: 3 GiB, and one fifth
   of the index writes for each system update. Migration 0064 does this.
4. **Add `system` and `station`, and write both layouts.** Imports and EDDN write
   the new rows in the same transaction as the old ones, and the EDDN worker
   merges each burst about one system once. The dictionary is stored in the
   database with a version, and each payload names its version.
   Undo: stop the second write and drop the tables.
5. **Backfill.** The resumable record walk fills `system` and `station`, merging
   the matching `entity` rows under a row lock. The existing walk reads and
   decodes about 3,300 systems a second, so reading alone takes about 4 hours
   for 47.4 million systems. Writing about 55 GiB of rows, plus WAL, will take longer;
   measure it on a bounded range first. Both layouts need about 160 GiB
   together until step 7.
6. **Switch readers.** Compare sampled systems between the two read paths, then
   change the read function. Undo: switch it back; both layouts are current.
7. **Stop writing the old tables and drop them.** This is the only step that needs a
   backup to undo. Wait at least one full import cycle after step 6. Before the
   drop:
   - Copy the Legacy and unknown-version rows of `entity` to a small table of the
     same shape. `system` and `station` hold only Live observations, and nothing
     else can rebuild those rows.
   - Check that no query still reads the old tables, including explorer tiles,
     coverage and the density map.
   - Remove or repoint the `edda_galaxy_v1.legacy_overlay` view where the tiered
     layout is installed, because it selects from `entity`.

### Open questions

- Whether `evidence` can become a plain receipt log that expires by age. With
  a source and a time in every field stamp, reference counts may not be needed.
- Whether the opt-in [tiered layout](../GALAXY-TIERED-RESIDENCY.md) is still
  needed. It solves the same problem with spatial packing and could be retired
  instead of kept as a third layout.
