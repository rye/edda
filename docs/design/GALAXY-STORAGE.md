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

Heap-only updates are rare because every `entity` index is an expression over
the one `data` column. PostgreSQL sees any change to `data` as a change to an
indexed column and writes a new entry in every matching index. A single
changed field on a system updates five indexes.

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
| `station` | One station or carrier | Market id, system address and searched fields as typed columns; the complete merged station record, including services, market, shipyard and outfitting |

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
| TOAST row and index overhead, payload out of line | 5 |
| Typed columns, about 140 bytes per row | 6 |
| Primary key on an 8-byte address, two name indexes, X/Z index | 8 |
| Stations and their indexes | 8 |
| **Total** | **about 63, against 96 today** |

This assumes zstd level 9 everywhere. Level 19 would save about 5 GiB, but
compressing 47.4 million systems at 5.4 ms each takes 71 core-hours, against
about 2.4 at level 9. At level 9, compressing for EDDN takes about 1% of one
core.

An EDDN message rewrites one payload of about 3.9 KB, or about 6 GB a day, and
about 2 GB if the worker merges each burst once. When only the payload changes,
no indexed column changes and the update can stay heap-only. Market updates cost
about what they do today, because station rows already hold the market.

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
   catalog.
2. **One read path.** System and body reads merge both stores by the
   newest-observation rule in one function. This is option C, and it fixes the
   interface that later steps reimplement.
3. **Remove the X/Y index** after all searches use X/Z: 3 GiB, and one fifth of
   the index writes for each system update.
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
   backup to undo. Wait at least one full import cycle after step 6.

### Open questions

- Whether `evidence` can become a plain receipt log that expires by age. With
  a source and a time in every field stamp, reference counts may not be needed.
- Where observations from Legacy and unknown game versions go. Only Live
  observations belong in `system`.
- Whether the opt-in [tiered layout](../GALAXY-TIERED-RESIDENCY.md) is still
  needed. It solves the same problem with spatial packing and could be retired
  instead of kept as a third layout.
