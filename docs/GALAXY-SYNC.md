# Galaxy sync CLI

`edda-galaxy-sync` separates always-on EDDN capture from PostgreSQL projection,
streaming Spansh imports, archive gap fill, and manual catch-up. Use a dedicated
writer connection URL via `DATABASE_URL`. No command starts the API.

The projection scope is immutable for a given root. Choose an inclusive
axis-aligned box, at most ±500 Ly on each axis around a confirmed position, or
an explicit galaxy-wide scope. Both traverse the full compressed baseline and
pass whole selected system objects, including station and body trees, to the
galaxy crate. Coverage in either form depends on published observations.

```sh
cargo build -p edda-galaxy-sync
# In examples SYNC is the built binary, ROOT is a private operational directory.
SYNC=target/debug/edda-galaxy-sync
ROOT=.edda/galaxy-sync
"$SYNC" --root "$ROOT" init
"$SYNC" --root "$ROOT" configure-scope --center-ly "$CENTER_X" "$CENTER_Y" "$CENTER_Z" --half-extent-ly 500
"$SYNC" --root "$ROOT" status
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" migrate
```

For galaxy-wide projection, use a separate initialized root and run
`configure-scope --all` there to write `{"all":true}` to `scope.json`. The box
form stores `center_ly` and `half_extent_ly`. The two forms are mutually
exclusive. Galaxy-wide baseline imports select systems with a valid unsigned
address, name, and finite three-dimensional coordinates.

The parent/operator supplies the confirmed center; never commit private
`scope.json`, commander evidence, credentials or downloaded artifacts. Scope
configuration is immutable: repeating identical configuration is safe; a changed
scope requires a different root and explicit replay/import. Existing database
rows are not deleted by scope configuration. Use a separate database for a
separate scope when strict exclusion of previous rows matters. Import checkpoint
names and contents include the scope SHA-256. Existing box files and hashes
remain compatible. Galaxy-wide imports start their own checkpoints and use the
existing per-system reconciliation when the database already contains box data.
Raw capture has no scope filter. `status`, `preflight`, and `storage-report`
report `scope_form` as `box`, `galaxy-wide`, or `null` before configuration.

### Galaxy-wide capacity

The estimated PostgreSQL footprint is **200–300 GB**. The decoded Spansh dump
is about 620 GB, averaging about 3 KB per system. A roughly 995,000-system box
import retained about 32 GB of raw system JSON in record chunks at a 6.4×
compression ratio. That box averaged about 32 KB per system. Applying the
observed compression ratio to the full dump estimates about 100 GB for record
chunks. Per-system storage observed in the box projects to about 110 GB for
system entity rows and their indexes. A synthetic one-million-system membership
emulation measured 178.4 bytes per system before replay proofs and 212.4 bytes
with inline proofs, including indexes. Applying that growth to the previous
35 GB `system_record_location` estimate gives about 42 GB. These figures exclude the
retained dump and operational headroom.

The operator decides whether to run a galaxy-wide import. Before starting,
review the projected database and retained artifacts against the fixed
[storage ceiling](#compressed-system-record-chunks-and-the-storage-ceiling). Measure
free space and reserves on the source and PostgreSQL volumes and keep the disk
watchdog and storage budget active.

## Upgrade the system record location index

The command below applies every missing online migration. One of them
[drops what earlier programs need](#drop-the-xy-index-and-the-old-record-names), so
read that section first.

When upgrading to a build with migration 0046, stop the importer. Set
`DATABASE_URL` to the writer database and run this command from the updated
checkout.

```sh
cargo run --release -p edda-galaxy --example migrate-online
```

Restart the importer from the new build. It resumes from its checkpoint.
Older importer binaries refuse to start once version 46 is recorded.

## Rename the system record tables

Migration 0059 renames `baseline_chunk` to `system_record_chunk` and
`baseline_system` to `system_record_location`, with their indexes and
constraints. It also renames the five matching write timing phases in the
retained samples. The two record tables are not rewritten. Renaming them needs
an `ACCESS EXCLUSIVE` lock on both for a few milliseconds.

Stop the importer or maintenance, the EDDN worker, and all backfills, then run
`"$SYNC" --root "$ROOT" migrate` and start the new binaries. `listen` can keep
running: it does not read or write galaxy tables, and only samples relation
sizes when a storage budget needs them. New binaries need the new names, so
migrate before starting them. If another transaction holds either table or the
record write lock for more than 2 seconds, the migration fails without changes.
Finish that transaction and run the command again. An ordinary autovacuum gives
way by itself; one that prevents transaction ID wraparound does not, so wait for
it to finish.

The views `baseline_chunk` and `baseline_system` let processes from an earlier
build keep reading and writing records until they restart. Migration 0064
drops them. Only the `migrate` command checks the migration version. Importers,
maintenance and EDDN workers from an earlier build therefore start and work
through the views, until migration 0064 runs. `VACUUM`, `ANALYZE` and size functions do not follow a view, so
restart the API before using its table maintenance.

To roll back, first [undo migration 0064](#drop-the-xy-index-and-the-old-record-names)
if it was started. Then stop the same processes and run this in one transaction:

```sql
BEGIN;
SET LOCAL lock_timeout = '2s';
SELECT pg_advisory_xact_lock(3671360037);
DROP VIEW edda_galaxy.baseline_chunk, edda_galaxy.baseline_system;
ALTER TABLE edda_galaxy.system_record_location RENAME TO baseline_system;
ALTER TABLE edda_galaxy.system_record_chunk RENAME TO baseline_chunk;
ALTER INDEX edda_galaxy.galaxy_system_record_chunk_fragmented RENAME TO galaxy_baseline_fragmented;
ALTER INDEX edda_galaxy.galaxy_system_record_chunk_unused RENAME TO galaxy_baseline_unused;
ALTER INDEX IF EXISTS edda_galaxy.galaxy_system_record_location_chunk RENAME TO galaxy_baseline_system_chunk;
DO $$
DECLARE
	item record;
BEGIN
	FOR item IN
		SELECT c.relname, t.conname,
			regexp_replace(t.conname, '^system_record_(chunk|location)_', c.relname || '_') AS renamed
		FROM pg_constraint t JOIN pg_class c ON c.oid = t.conrelid
		WHERE c.oid IN ('edda_galaxy.baseline_chunk'::regclass, 'edda_galaxy.baseline_system'::regclass)
			AND t.conname ~ '^system_record_(chunk|location)_'
	LOOP
		EXECUTE format('ALTER TABLE edda_galaxy.%I RENAME CONSTRAINT %I TO %I',
			item.relname, item.conname, item.renamed);
	END LOOP;
END $$;
UPDATE edda_galaxy.write_timing AS new
SET phase = names.previous
FROM (VALUES
	('baseline_chunk', 'record_chunk'),
	('baseline_system', 'record_location'),
	('baseline_maintenance', 'record_maintenance'),
	('baseline_rebuild_partial', 'record_rebuild_partial'),
	('baseline_rebuild_full', 'record_rebuild_full')
) AS names(previous, renamed)
WHERE new.phase = names.renamed
	AND NOT EXISTS (
		SELECT FROM edda_galaxy.write_timing AS old
		WHERE old.window_start = new.window_start AND old.process = new.process
			AND old.source_kind = new.source_kind AND old.phase = names.previous
	);
DELETE FROM edda_galaxy.migration WHERE version = 59;
COMMIT;
```

Then start the earlier binaries.

## Index system prefixes and galaxy-plane boxes

Migration 0050 builds two partial indexes on existing live system entities.
`galaxy_system_prefix` indexes lowercase names and `galaxy_system_xz` indexes
points on the galaxy plane. The indexes use the established system observations
from Spansh and EDDN.

Set `DATABASE_URL` to the writer database. Stop the importer and other
long-running sessions on that database, as for 0046, then run this command from
the updated checkout. It also applies [migration 0064](#drop-the-xy-index-and-the-old-record-names),
which needs updated programs.

```sh
PGOPTIONS='-c statement_timeout=5h' cargo run --release -p edda-galaxy --example migrate-online
```

The migration builds each index concurrently, one statement per index. Each
statement uses the larger of 30 minutes and the connection's
`statement_timeout`; `0` does not disable the limit. A large store needs the
longer timeout above. The online migrator also sets a 2 second lock timeout. A
transaction that stays open longer than that while a build waits for older
snapshots cancels the build, and the next run rebuilds that index from the
start.

Rerun the same command after an interrupted or canceled build. A completed
index is retained and an invalid index from the recorded attempt is rebuilt.
Version 50 is recorded only after both indexes are valid. Older binaries refuse
to start once the version 50 intent or record exists.

Estimate index space as system count times the measured combined bytes per
indexed row. Estimate build time from the same row-count ratio as a lower
bound: each concurrent build scans the whole entity table, including station
and body rows, and validates in a second pass. Allow separate headroom for
temporary build files and WAL. Relation size, concurrent updates, and storage
and cache performance affect build time. The isolated fixture
prints elapsed migration time and both relation sizes.

```sh
cargo test --release -p edda-galaxy --lib directory_index_cost -- --ignored --test-threads=1 --nocapture
```

The system directory reads use the dashboard credential: the reader token, or
the trusted-device session when `dashboard_trusted_devices` is set. Use
`GET /v1/galaxy/systems?q=<prefix>&limit=<n>` for a case-insensitive literal
name prefix, or `GET /v1/galaxy/systems?x0=&z0=&x1=&z1=&limit=` for a
galaxy-plane box with `x0 < x1` and `z0 < z1`. The box includes its edges and
sorts systems by distance from its center. Both list queries return up to 50
rows, give each address as a decimal string, and report the oldest available
observation time for the name and position. Use
`GET /v1/galaxy/system/{address}` for one
[merged system](../edda-galaxy/README.md#merged-system-reads) with its bodies and
stations. All three reads use a 750 ms PostgreSQL statement timeout.

To roll back, first [undo migration 0064](#drop-the-xy-index-and-the-old-record-names)
if it was started. Then stop the online migrator and remove the indexes and migration
record atomically during a maintenance window. These transactional index
drops can block access to the entity table.
Station and commodity searches also need `galaxy_system_xz`. Without it they
scan the whole table and can time out, so roll the API back first. Online
migrations form one ordered history, so first roll back migration 0062 and any
later online migration. Otherwise the migrators refuse the store with
`unknown galaxy migration`.

```sql
BEGIN;
DROP INDEX IF EXISTS edda_galaxy.galaxy_system_prefix, edda_galaxy.galaxy_system_xz;
DELETE FROM edda_galaxy.migration WHERE version = 50;
COMMIT;
```

## Index systems by what is known about them

Migration 0062 builds two partial GiST indexes for
[system searches](GALAXY-QUERY.md#nearest-system-queries). Both index the
galaxy-plane point that `galaxy_system_xz` uses.

- `galaxy_system_settled_xz` holds systems with a positive population or an
  allegiance.
- `galaxy_system_described_xz` holds systems with a known star class, body count
  or population.

Run the same online command as for 0050, with the importer and other
long-running sessions stopped. It also applies
[migration 0064](#drop-the-xy-index-and-the-old-record-names), which needs updated
programs:

```sh
PGOPTIONS='-c statement_timeout=5h' cargo run --release -p edda-galaxy --example migrate-online
```

`CREATE INDEX CONCURRENTLY` takes a `SHARE UPDATE EXCLUSIVE` lock on the entity
table, so reads and writes continue. Each build scans the whole table twice. An
index entry takes about 70 bytes. An interrupted or canceled build resumes when
the command is run again. The search works without the indexes, but stops
sooner.

Apply 0062 before any online migration with a higher number. Once a higher one
is recorded, a build that includes 0062 refuses the store with `unknown galaxy
migration` until the higher one is rolled back. Once version 62 is recorded,
earlier builds of `migrate`, `migrate-online` and programs that use the tiered
layout refuse the store in the same way. With the legacy layout, migration 0062
alone does not affect earlier builds of the API, importer and worker.

```sh
cargo test --release -p edda-galaxy --lib system_search_index_cost -- --ignored --test-threads=1 --nocapture
```

To roll back, first [undo migration 0064](#drop-the-xy-index-and-the-old-record-names)
if it was started. Then stop the online migrator and run this in a maintenance
window. The drops wait for an exclusive lock on the entity table and then finish
at once.

```sql
BEGIN;
SET LOCAL lock_timeout = '2s';
DROP INDEX IF EXISTS edda_galaxy.galaxy_system_settled_xz, edda_galaxy.galaxy_system_described_xz;
DELETE FROM edda_galaxy.migration WHERE version = 62;
COMMIT;
```

## Drop the X/Y index and the old record names

Migration 0064 drops the index `galaxy_system_xy` and the views `baseline_chunk`
and `baseline_system`. Searches find nearby systems through `galaxy_system_xz`,
and every current program uses the new table names. Each write of a system has
one index less to update.

`migrate-online` first builds the indexes of any earlier online migration that is
missing, which can take hours. If 0062 is complete, only the drop is left, and
it finishes at once. First apply migration 0059 with the `migrate` command, if the store
does not have it. Then, **before the first attempt**, update these programs.
Nothing checks this for you:

- Deploy a build that has 0064 for `run-maintain.sh` and `run-import.sh`, then
  restart them. They run `migrate` at every start.
- Restart the API, backfills and the EDDN worker from a build that has 0059 and
  X/Z searches. A store with the tiered layout needs a build that has 0064.

A build with 0064 also works before the migration. The import runner applies
0064 itself after each completed import, so update the other programs before you
deploy it. With older programs, this happens:

- `run-maintain.sh` and `run-import.sh` from a build without 0064 keep running,
  but do not start again. This also applies to the fallback directories that
  `deploy.sh` keeps.
- Commodity searches of an API from before the X/Z searches scan the whole
  entity table and time out.
- An EDDN worker from before migration 0059 stops at the next scan of a planet
  it has to look up. It does not lose the message, but stops again at the same
  one after each restart.
- Any program from before migration 0059 that reads or writes system records
  fails with `relation "edda_galaxy.baseline_chunk" does not exist`. So does the
  storage page of such an API.
- With the tiered layout, the API, importer, ledger producer and residency
  commands audit the schema when they connect. Builds without migration 0064
  refuse the store. An API can fail later, when it opens a new connection.

`listen` uses neither and can keep running. To see when the index was last used,
run:

```sh
psql "$DATABASE_URL" -c "SELECT idx_scan, last_idx_scan FROM pg_stat_user_indexes WHERE indexrelname = 'galaxy_system_xy'"
```

Set `DATABASE_URL` to the writer database and run this from the updated
checkout. The `migrate` command does not run online migrations.

```sh
cargo run --release -p edda-galaxy --example migrate-online
```

Programs can keep reading and writing. The index drop waits for transactions
that use `entity`, and the view drop for transactions that use the views. If
either takes more than 2 seconds, the command fails with `lock timeout`. Run it
again: it continues from the recorded state. The views are dropped in the
transaction that records version 64 as complete, but **the first attempt can
already make the index unusable**, even if it fails. Once version 64 is recorded
as started, `migrate` and the schema commands of any earlier build stop with
`unknown galaxy migration`, and after it completes with `galaxy schema drift`.

To roll back, run this, then start the earlier programs. It works from a
complete or an interrupted migration. It builds the index again without blocking
writes, which reads the whole entity table, and restores the views with their
privileges. If it fails, run it again.

```sh
psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f edda-galaxy/src/rollback_0064.sql
```

## Read a batch of projected systems

Use `POST /v1/galaxy/systems:batch` with the reader bearer token to read route
annotations from the Live entity projection. The request takes 1–256 unsigned
decimal strings and optional facet names.

```json
{"addresses":["18446744073709551615","1"],"include":["body_signals","high_value_bodies"]}
```

The `systems` array preserves request order and returns each canonical decimal
`address` with `status` equal to `found` or `unknown`. A found system has a
`stations` array and any available `name`, `coords` in XYZ light years,
`mainStarClass`, `bodyCount`, and `observed_at` (the oldest available name or
coordinate observation). `mainStarClass` is a spectral class such as `K1V` from
Spansh, or the bare class such as `K` when only a plotted route has reported it.
Match the class letters rather than the whole string. For a system known only
from a route, `observed_at` is the time the route was plotted. Stations expose projected `name`, `type`,
`landingPads`, `services`, `distanceToArrival` in light seconds, and
`padInferredFromType`, a pad-size hint from the station type that is present only
when no pads were observed. Missing projected fields are omitted. Spansh ingestion projects a spectral class when
exactly one body is marked as the main star. Older retained chunks can contain
details absent from the projection.

The response's `includes` object reports `available` for requested facets with
installed tables and `unavailable` for missing tables. Available facets appear
as arrays on found systems, with an empty array when there are no projected
rows. Migration 0053 supplies the `body_signals` projection. Each body or ring
row includes its system-local ID, coordinates, available facts, counts, any
genus array and ring name, and the snapshot clocks. Availability indicates the
table is installed. Coverage depends on completed ingestion and backfill.
The galaxy reader needs SELECT on installed facet tables. Each facet table
needs a `system_address` column of type `numeric` or `text`, so addresses above
2^63 compare exactly, and an index led by that column.

The route reads projections in one read-only snapshot with a 750 ms statement
timeout and does no chunk decompression. Invalid inputs, including duplicate
numeric addresses, return HTTP 400. Requests are limited to 8 KiB. Responses
are capped at 1 MiB. An oversized result returns HTTP 422
`galaxy_batch_response_too_large` and can be retried in smaller batches or with
fewer facets.

## Capture and project independently

Start capture before baseline acquisition. Capture needs an initialized spool.
Projection runs independently as a worker and uses the same spool root.
Choose either standalone capture or capture hosted by the ingest API.

```sh
"$SYNC" --root "$ROOT" listen --queue-bytes 10737418240 --reserve-bytes 1073741824
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume --disk-reserve-bytes 10737418240 worker
# One finite drain, or replay retained records after baseline has located systems:
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" worker --once
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" worker --once --replay-from 1
# Publish the ACK more or less often (defaults: 2,000 records or 10 seconds):
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" worker \
  --checkpoint-records 500 --checkpoint-seconds 5
```

### Upgrade notes

Upgrade every binary that reads the shared `edda.toml` before adding
`[edda-ingest-api.eddn]` or `[edda-galaxy-sync]`. Older API binaries reject the
embedded capture table, and older Rust applications reject the Galaxy Sync
section. The same applies to each capture setting added later, such as
`storage_retry_seconds`. The API reads the capture table at startup. Capture is
off by default.
The API handles SIGTERM gracefully even with capture disabled.

### API-hosted capture

Run `edda-galaxy-sync --root "$ROOT" init` to initialize a new spool, then add
the following table to the shared `edda.toml`.

```toml
[edda-ingest-api.eddn]
spool_root = "path/to/galaxy-sync"
endpoint = "tcp://eddn.edcd.io:9500"
queue_bytes = 10737418240
reserve_bytes = 1073741824
max_record_bytes = 16777216
storage_retry_seconds = 300
```

`spool_root` is relative to the TOML file. The endpoint and numeric bounds
shown are defaults. `queue_bytes` bounds the spool's logical payload size,
`reserve_bytes` protects free space on the spool volume, and
`max_record_bytes` bounds individual wire frames and decompressed records.
`storage_retry_seconds` is how long capture
[waits for storage that refuses it](#storage-failures).
API-hosted capture supports local spool limits and the shared disk-floor-only
budget. Use a disk-floor-only budget when projecting from the same spool with
`worker`. Combined storage ceilings and allocation ledgers require standalone
capture with the corresponding database budget checks. The API logs capture
failures and attempts to resume capture in the background. Retries start after
one second and double up to five minutes. HTTP requests remain available.
`GET /health` reports `eddn_capture` as `null` when capture is off. When capture
is enabled, its unauthenticated snapshot includes `failed`, `restarts`,
`next_retry_at` and `storage_retrying_since`, the start of a
[storage failure](#storage-failures) that running capture is waiting out. `GET /v1/dashboard/eddn/capture` requires the reader credential
and also includes `last_error`, which can name local paths. The status keeps
the last error across restarts.

The EDDN ingest section of the Bun dashboard's Backend page
[judges whether capture is healthy](../apps/edda-ui/README.md#eddn-health) and,
under **Capture on this server**, shows the embedded capture's connection, most
recent frame, buffered bytes, loss indicators, and retry state. Both dashboards use the capture spool for the worker inspector when
`dashboard_sync_dir` is unset. The worker inspector reports acknowledged
observations from the spool.

### Standalone capture

The `listen` command reads `[edda-galaxy-sync.eddn]` from the discovered shared
file. Use `--config PATH` to choose a file explicitly, or `--no-config` to run
with flags and defaults. Explicit `--root` and `listen` flags override the table.
`worker` takes its root from `--root`, which defaults to `.edda/galaxy-sync`.
If the listener's `spool_root` differs from that default, pass its resolved
path as `--root` before the `worker` subcommand, as shown above.

Design decision: one capture per deployment, enforced by the spool lock file only.
Captures pointed at different spool roots both run. Use a filesystem that
provides reliable exclusive file locks. NFS and SMB may fail to enforce this
exclusivity. An API instance configured as a standby for the same spool retries
until the lock is released. Its rejected lock attempts leave the owner's
capture event log untouched.

### Spool and shutdown behavior

The listener timestamps each ZeroMQ message at receive and hands it to a
byte-bounded queue. A blocking processor validates framing, decompresses with a
bounded output (default 16 MiB, configurable through 256 MiB), parses JSON, and
commits ordered batches to the local `queue.sqlite` spool. It flushes at 128
records, after a 25-millisecond batching window, or when encoded payloads reach
16 MiB. Per-record processing and storage stalls can add latency. SQLite uses
WAL, `synchronous=FULL`, and macOS full-fsync settings. Raw payloads have SHA-256
checksums, sequence numbers form an integer primary key, and counters track quota
usage without enumerating files. Message publication and the next sequence update
commit together. A single capture lock prevents concurrent producers. SQLite
recovery discards incomplete transactions after a crash. The regular `queue`
format-fence file prevents older binaries from recreating the flat directory.
The worker publishes the completed contiguous ACK and diagnostic
state after 2,000 records or 10 seconds of processing, whichever comes first,
and always publishes the remaining tail when a finite drain completes or a
graceful interrupt is handled. `worker --checkpoint-records N` and
`--checkpoint-seconds S` override the thresholds; both must be at least 1.
Projection commits on the worker's connection run with
`synchronous_commit = off`, so a message does not wait for its own WAL flush.
Before each ACK publication the worker commits one transaction on the same
connection with `synchronous_commit = on` that emits a transactional logical
WAL message (`pg_logical_emit_message`, executable without superuser or
replication privilege). Its commit waits until WAL is flushed through that
record, which covers every earlier projection commit, so every acknowledged
selected observation is durable in the galaxy crate. `worker-state.json`
records the flushed position as `wal_flushed_lsn`. A worker or database crash
can lose or replay up to one window of completed records, including the
threshold record if its checkpoint publication was interrupted; restart replays
from the last ACK through canonical ingest deduplication. The worker stops on
sequence gaps, payload checksum failures and database failures.
A message whose projection fails is held in the queue and recorded as
`rejected`, so one malformed record cannot permanently block later messages. A
copy with its error goes to SQLite's `quarantine` table unless writing it would
delay capture.

Impossible data is rejected before anything is written: coordinates more than
1,000,000 ly from Sol on an axis, values nested more than 32 levels deep, and
numbers with an exponent beyond ±64 or outside the range of a double. Such data
could be stored, but would make later reads or writes fail or become slow. An
archive import skips these records and counts them as `implausible` in its
progress file.

The game can write a `Location` event before it has loaded the station the player
is docked at. Such a message is `ignored` with the reason `station_not_loaded`,
and nothing of it is stored. It must be a docked `Location` without a station
name and type, whose `MarketID` is the placeholder 18446744073709551615 or that
number rounded to 2^64. Any other message with an unusable market identity is
still `rejected`, so that it gets noticed.

A message whose own data PostgreSQL refuses is rejected too, such as a NUL in a
name, an invalid date or a name too long for an index: SQLSTATE class 22,
class 23 and 54000. Everything the message wrote is rolled back, and the held
reason starts with the SQLSTATE. Any other database error still stops the worker.

A faulty constraint or index refuses good messages in the same way. From the
first refusal on, the ACK waits until the database accepts a message. Duplicates
and messages that are not projected do not count as accepted. After 100 refusals
without an accepted message the worker stops with `the database refused
100 messages without accepting one`. It has recorded no outcome for that run, and
its messages stay unacknowledged. Their quarantine copies remain. Find out what
refuses them, fix it, then start the worker again. A `--once` drain that ends
during a shorter run records it. The ACK waits for at most 10,000 messages,
because in a narrow scope most messages are not projected at all.

`StarPos` controls live spatial selection when supplied. Otherwise the projector
uses an exact same-world stored system name and a matching SystemAddress when
present. Box mode requires one candidate with stored coordinates and selects
it if those coordinates are in the box. Galaxy-wide mode requires a unique
candidate with valid coordinates and admits supported, located EDDN traffic
across the galaxy, so the store continues growing. Commodity, outfitting and
shipyard messages name their system without its position. They can become
projectable after a baseline or located Journal observation establishes their
system. Missing or ambiguous locations are deferred and held in the queue;
out-of-box records are ignored and expire. Replay after baseline to recover
earlier deferred observations.

Plotted routes (`navroute/1`) are admitted hop by hop: galaxy-wide mode admits
every located hop, and box mode admits the hops inside the box. A message is
outside when no hop is admitted, and an empty route is accepted and writes
nothing. One impossible position anywhere in a route rejects the whole message.
A route with no applied hop and at least one contradicting hop has the
classification `identity_conflict` and expires like other handled messages;
`identity_conflicts` in the worker output lists the addresses, also when other
hops were applied. Docking messages (`dockinggranted/1`, `dockingdenied/1`) have
no system, so box mode uses the stored position of the station with that market
ID. A docking message for an unknown station is deferred and held. Messages about
carrier materials (`fcmaterials_journal/1`, `fcmaterials_capi/1`) follow the same
rule for their carrier.

Capture discards messages of EDDN's `*/test` schemas on receipt, without a
sequence or a loss event. Messages that no projector consumes are reported as
`unsupported_schema` or `unsupported_event`, and test messages that an earlier
listener stored as `test_message`. Worker output
includes sequence,
schema and scope decision; `worker-state.json` records the latest checkpointed
outcome. `ack.json` is authoritative and diagnostic state may lag if its write
fails. After each ACK publication the worker also upserts its status and
recent outcomes into the database (migration 0058) on its own connection, once
per checkpoint and at least every 15 seconds while idle. The ACK file is
published first; the next record waits for the status transaction, whose
statements are bounded by `statement_timeout`. A failed status write is logged
and retried after 15 seconds, and never stops projection. Outcomes from a
failed write are not retried, and a value the database refuses is dropped so
the status row is still written.

The published `listener` value is `listener.json` plus `capture`, a summary of
`capture-events.jsonl`: `gaps` lists up to 32 of the newest interruptions,
oldest first, each with `from`, `until` (null while open) and `cause`, the kind
of the event that opened it. `since` is the time from which that list is
complete: the first `capture_receipt`, or the end of the newest gap left out
when `truncated` is true. Older gaps are left out so the value fits its column.
Only the last 4 MiB of the log are read; when that cuts off older events,
`since` is the first receipt read and `truncated` is true. `capture` is absent
when the part read has no receipt or the log cannot be read. A listener that
exits uncleanly is recorded only at its next start, so `last_durable_at` shows
whether capture is current. The log is read
again only when its length or modification time changes. Intervals follow the
same rules as `fill-gaps` and `status`, which still read the whole log.

An interrupted finite `--once` drain exits nonzero unless its watermark
has completed, so supervisors cannot mistake interruption for completion.
`status` reports queue/pending counts, bytes, first 1,000 pending schemas, scope,
wire rejections and projector quarantine counts. Schema counts are a sample.

### Storage failures

Some storage failures can end without a restart: another process releases a
lock, or a volume answers again. Capture and the worker therefore repeat an
operation that fails with a refused permission, an interrupted or timed-out
call, a busy resource, an I/O error, or SQLite's busy, locked, permission,
authorization, I/O, cannot-open and read-only results. Apple's SQLite reports a
refused `open` as "authorization denied". They stop at once on anything else,
such as a corrupt database, an unknown format, a full disk, free space below the
reserve, or a refused budget.

While capture's storage fails:

- The socket keeps receiving, and messages wait in the byte-bounded buffer.
  They are not durable yet, so a crash or power loss then loses them.
- The failed batch is tried again after 50 milliseconds, then at doubling
  intervals of up to 2 seconds. If a commit reported an error but took effect,
  capture recognizes the batch by its sequence numbers and checksums and does
  not store it twice.
- A queue at its quota counts as a failure that can pass, because retention can
  free space. The log and `last_storage_error` then say `LOSS RISK`.
- Capture gives up after `storage_retry_seconds` (default 300, at most 86,400;
  `listen --storage-retry-seconds`) or once the buffer is 75% full. It then
  exits with the original error, and reports how many messages it abandoned on
  stderr and, if storage allows, as a `capture_loss` event. The event carries
  the receive time of the first abandoned message, so gap fill covers the whole
  loss. Standalone `listen` exits nonzero; API-hosted capture starts again with its usual delays. `0`
  turns retries off.

Design decision: a longer wait rides out longer failures, but keeps more
messages only in memory. A restart would lose those messages as well as the ones
sent until it reconnects, so waiting is the default.

When `listen` fails, its last line on stderr is `Error: EDDN capture stopped: `
followed by every cause, after the `capture_loss` and `capture_failed` lines. If
the queue stayed locked, that line contains SQLite's `database is locked` or
`database table is locked`. A supervisor may rely on this wording: it means that
another process, normally the worker, blocks the queue and should be restarted.

A `listener.json` or `capture-events.jsonl` that cannot be written never stops
capture. Events wait in memory and are written later with their original times.
If more than 1,024 wait, the oldest of the less important ones are dropped and
counted in an `events_omitted` event. Budget checks whose inputs cannot be read
are repeated for the same time, but never beyond the time a measured admission
expires.

`listener.json` describes storage with these fields:

| Field | Meaning |
| --- | --- |
| `spool_bytes`, `queue_bytes` | payload bytes in the queue at the last write attempt, and the quota |
| `storage_retries` | repeated attempts since the listener started |
| `storage_retrying_since` | start of the current failure; `null` while storage works |
| `last_storage_error`, `last_storage_error_at` | the newest failure, without local paths |

The worker repeats spool reads, quarantine copies, outcomes, `ack.json` and
`worker-state.json` in the same way, for `worker --storage-retry-seconds`
(default 300), and keeps no database transaction open meanwhile. The ACK never
passes work that is not durable. When the worker gives up it exits with the
error, and a restart continues from the last ACK. Database failures still stop
it at once. Other commands do not repeat failed operations.

#### Replaced executables

A refused permission does not pass while the running executable is missing, for
example because an upgrade deleted its directory. macOS looks up a process's
executable when it checks file access, and refuses if it cannot find it. A
restart fixes that.

After a refused permission (`EPERM`, `EACCES`, or an SQLite error or lock caused
by one) capture and the worker check whether the file they were started from
still exists. If it was deleted or another file took its place, they do not wait
for `storage_retry_seconds`. They repeat the operation at most three times within about ten
seconds and then exit, even if one of these attempts succeeds, with:

```text
the running executable was removed or replaced, so the system may refuse file
access until this process is restarted
```

Capture stores what it received if it can, and otherwise reports the abandoned
messages as above. The worker's ACK stays at durable work. API-hosted capture
also stops with this error, but starting it again inside the same API process
does not help: restart the API. A refused `listener.json` alone does not stop
capture; its warning then says that a restart is needed.

A moved or renamed executable, and a symlink that now points to another version,
do not count as long as the old file exists. The check works on macOS and Linux.
Elsewhere, and if it fails, the operation is repeated as usual.

#### Locks that are not released

The system can also refuse to release a lock. SQLite does not report that, and the
process then blocks every other writer until it closes all its connections to
the queue. Capture checks for such a lock after each write, and the worker after
each write and once a second. Either closes its connections and reopens them. If
that does not release the lock within about five seconds, the worker exits with
`this process holds a lock on the queue that it cannot release` and needs a
restart. The check needs Linux 3.15 or macOS; elsewhere
the worker closes its connections only after a reported error, or as follows.

After a refused call, SQLite can also keep reporting a lock that nobody holds,
until the process closes its connections. Capture therefore reopens the queue
after every failed write. Retention and quarantine copies give way to a locked
queue, and the worker closes its connections once that has lasted a second.

#### Upgrade notes

Keep the old executable in place until the process running from it has been
restarted. Install a new version next to it, not over it, and delete the old one
afterwards.

Restart both the listener and the worker to get this behavior, in either order.
Messages sent while the listener restarts are not captured, as with every
restart. No database migration is needed.

Supervise the worker as well as the listener, so that it starts again after it
exits. A supervisor that looks for `database is locked`, `SQLITE_BUSY` or
`database table is locked` in the last five lines of the listener's log keeps
working. Giving up for a missing executable prints none of them.

### Spool retention

Before each ACK the worker records every message's outcome in
`outcomes.sqlite` beside the queue. Keep the two together. Outcomes fall into
three groups:

| Group | Messages | Deleted |
| --- | --- | --- |
| Handled | applied, duplicate, ignored, outside the scope, test | by retention and `cleanup` |
| Held | unsupported schema or event, deferred, rejected | after a successful `replay` or retry, or by `cleanup --discard-held` |
| Untracked | acknowledged without a recorded outcome | never; see `classify-history` |

Unacknowledged messages are never deleted. A missing `outcomes.sqlite` makes
every message untracked, and the worker starts a new one. An unreadable one
stops the worker, so that damage is noticed. Capture continues. To recover:

1. Stop the worker.
2. Move `outcomes.sqlite`, `outcomes.sqlite-wal` and `outcomes.sqlite-shm` aside.
3. Start the worker again, then run `classify-history --apply`.

Held reasons are lost, and a rejected message is recognized only by its copy in
`quarantine`. The worker logs the sequence of each rejected message whose copy
it skipped. Skipped copies are not retried, because the ledger keeps the error
and holds the message; `replay --classification rejected` stores the copy of a
message that is rejected again. Without the old ledger, `classify-history` may count such a message
as handled.

The worker, retention, `cleanup`, `replay` and `classify-history` refuse a `queue.sqlite`
that ends at or before the ACK or does not contain the message the ledger last
recorded, such as an older copy restored beside newer files. Capture gives that
copy's new messages sequences that are already acknowledged. Restore
`queue.sqlite`, `ack.json` and `outcomes.sqlite` together.

A running `worker` (without `--once`) deletes handled messages, oldest first:

- at 24 hours of age (`--retention-age-seconds`, at least 3600);
- earlier while the queue's payload bytes drain from 50% to 40% of the quota.
  Messages younger than one hour are kept unless usage passes 85%, because
  capture loses messages once the queue stays full.

When held, untracked and unacknowledged messages use more than 30% of the
quota, both marks rise so that some handled history remains, up to a drain from
85% to 75%. When they alone pass 40%, the worker logs a warning with the byte
counts, because retention cannot free that space.

Set `worker --queue-bytes` to the quota capture uses (`listen --queue-bytes` or
`queue_bytes` in the capture table). The worker logs the quota and both marks
when it starts. If `listener.json` has a `queue_bytes` field, the smaller value
applies and a difference is logged. The worker also warns when capture has
stopped updating `listener.json` while usage is below the high mark, which is
what a quota larger than capture's looks like. `--no-retention` turns deletion
off. Automatic retention needs a SQLite queue. A retention failure is logged and
retried, and never stops projection. The log repeats every ten minutes while
nothing is being deleted because of errors or a lasting reason to wait.

While an insert waits for SQLite's write lock, received messages pile up in
memory. Other writers therefore never sync storage while they hold it: retention
deletes in batches sized for a 25 ms hold, backs off after a slow one, and pauses
while `listener.json` shows that capture itself is stalled. Deleted space is reused by
later messages; `queue.sqlite` does not shrink.

```sh
# Report handled, held and untracked messages; add --apply to delete handled ones.
"$SYNC" --root "$ROOT" cleanup --older-than-seconds 86400 --limit 100000
# Give up the replay of held messages as well:
"$SYNC" --root "$ROOT" cleanup --discard-held --limit 100000 --apply
```

`cleanup` can run beside the worker and capture.

`classify-history` records outcomes for messages acknowledged by a worker that
predates `outcomes.sqlite`, or that ran without it. It reads only the spool and
assumes that worker supported the same schemas and events as the installed
binary; bound the sequences with `--from` and `--through` where that does not
hold. Messages that carry their own location count as handled. Messages whose
outcome depended on the database at the time, such as commodity messages
without coordinates, are held with the reason `outcome_unknown`. So are routes,
docking, outfitting, shipyard and carrier materials messages and exobiology
scans, which older workers acknowledged without projecting. The command never
changes a recorded outcome. Sequences that an earlier cleanup deleted are
recorded without an outcome and reported as `already_deleted`. It can run beside
the worker and capture, and an interrupted run continues where it stopped.

```sh
"$SYNC" --root "$ROOT" classify-history          # dry run
"$SYNC" --root "$ROOT" classify-history --apply
```

A running `worker` (without `--once`) retries deferred messages every ten minutes
while it has nothing else to project. A docking message often arrives before the
message that stores its station, and settles this way. One run selects at most
1,000 messages and the next one continues after them. Messages whose system or
station stays unknown remain held. A failed run is logged and changes nothing
else. While a `replay --apply` runs, the retry waits for its next turn.

`replay` projects selected acknowledged messages again, and is how held messages
leave the spool. Run it after a release adds a projector for their schema or
event, or once the systems that deferred messages name are stored. It selects
held messages that match every given filter. `--schema`, `--event` and
`--classification` can be repeated, and `--from` and `--through` bound the
sequences.

```sh
# Count held messages by schema, event and reason; needs no database.
"$SYNC" --root "$ROOT" replay
# List the error of each rejected message; needs no database.
"$SYNC" --root "$ROOT" replay --errors
# Project held messages of a schema that this build supports:
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay --schema codexentry/1 --apply
# Settle messages that classify-history held because their outcome is unknown.
# Those already projected are recognized as duplicates and released.
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" \
  replay --classification deferred_unlocated_or_ambiguous --apply
# Repeat every Scan still in the spool, for a new side projection:
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" \
  replay --schema journal/1 --event Scan --include-projected --limit 10000000 --apply
```

The command prints a JSON summary. `kinds` counts the selected messages by
earlier outcome, `results` the new outcomes, and `still_held` those that stay
held. One run selects at most `--limit` messages (10,000 by default). If
`next_sequence` is not null, continue with `--from` and that sequence.
`oldest_sequence` and `oldest_at` show how far back the spool reaches. `missing`
counts held entries whose message is gone; `--apply` drops them.

`--errors` adds an `errors` list with the sequence, schema, event, capture time
and stored error of each rejected message. It honors `--schema`, `--event`,
`--from`, `--through` and `--limit`. Control characters and invisible formatting
characters appear as escapes, because an error can quote a message.

A message that is rejected again stays held with its new error, and the run
continues. If the database refuses messages without accepting one, its errors say
more about the database than about the messages. Such refusals keep their earlier
outcome and are counted as `undecided_refusals`. After 100 of them the run stops
and names the sequence to continue from. Once the cause is fixed, run the command
again. If the messages themselves are faulty, choose a later `--from` to pass
over them. A message refused with the error the ledger already holds does not
count. Only one replay that uses `--apply` can run at a time.

For commodity messages of 37 KB, a release build on one machine with its database
took about 1.3 seconds per 1,000 messages that were already projected, and 3
seconds per 1,000 new ones. These wrote 0.2 MB and 8 MB of WAL. The command used
less than 40 MB of memory, and no write transaction lasted more than 4 ms. A
database on another host adds its round trips.

`--include-projected` reads the payload of every acknowledged message in range,
also of messages without a recorded outcome, and records outcomes for those.
Deduplication skips the observation itself, but the projections that follow it,
such as body signals and body values, see the message again. Without this flag
handled messages are never selected.

A repeated `fsssignaldiscovered/1` message also adds the signals that the stored
list of the same time lacks, and is then counted as `applied`. This completes
lists for which a build without list merging kept only one of several messages:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay \
  --schema fsssignaldiscovered/1 --include-projected --limit 10000000 --apply
```

For days that are no longer in the spool, import the finalized
`Journal.FSSSignalDiscovered` archives with the regular `download` and `import`
commands. Days that were already imported need a fresh sync root with the
identical scope and the same writer database. Both ways can run more than once
and in any order. Only messages with the time of a stored list can add to it, and
signals that neither the spool nor an archive holds stay missing. A repeat that
adds nothing costs one read of the system row and does not write it.

`replay` can run beside the worker, capture and retention. It never moves the
ACK and never selects a message above it. With `--include-projected`, automatic
retention deletes only messages the replay has already passed, unless usage
exceeds 85% of the quota. Outcomes are recorded after the projections are
durable, at least every ten seconds, so an interrupted run loses no work and can
be repeated safely. `--delay-ms` pauses after each message to leave capacity to
the worker.

`worker --replay-from` still replays every retained message from a sequence,
passing over handled messages that retention deleted. The start itself must be
retained, and at most one past the ACK: replay never skips messages that were
not projected.

To convert a legacy file-per-message queue, stop capture, projection and bootstrap
first, then run `python3 scripts/galaxy-queue-migrate.py --root "$ROOT" --apply
--keep-originals`. This copies bounded batches, preserves original payload bytes,
sequence numbers, capture times and ACK, then verifies every checksum with a fresh
connection. Run again with `--apply` (without `--keep-originals`) to verify the
staged database, remove duplicate legacy files and activate `queue.sqlite`.
Both phases resume after interruption. The converter holds all ingestion locks;
it never restarts clients. Budget for the temporary duplicate spool before copying.

EDDN PUB/SUB offers neither replay nor a delivery sequence: **capture is not
lossless**. Connection errors/120-second silence cause reconnect with 1–60 second
backoff. `capture-events.jsonl` records starts, stops, rejects, possible gaps,
and counted `capture_loss` events for receive buffer overflow and abandoned
backlogs. The buffer charges compressed payload and framing bytes, with a 64 MiB
minimum budget that grows if needed to admit one maximum-size frame.
`listener.json` reports queue depth and high-water bytes, dropped messages,
latest and largest batches, and maximum receive-to-durable latency. The
processor publishes these periodically and on shutdown, so updates can lag
during a storage stall. A batch commits as a whole or not at all. The logical
queue quota counts payload bytes, and the free-space reserve covers filesystem
allocation and metadata overhead. ZeroMQ
can allocate a wire frame before the application enforces its compressed size
limit. Use process memory limits for a hard transport allocation ceiling.

Rejected compressed payloads are retained under `rejected/` with diagnostics,
capped at 64 MiB total. A full quarantine stops capture. Multipart/oversized
frames retain only a bounded first-frame diagnostic prefix, explicitly marked
incomplete. They cannot necessarily be replayed. After a decoder fix:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" retry-rejected
```

Successful retry writes a durable receipt; malformed ones, and those whose data
PostgreSQL refuses, remain for diagnosis.
Earlier versions that only logged a decompression failure cannot recover those
wire bytes; use selected finalized archives/reconciliation to reduce that gap.

## Measure, pin and acquire

```sh
"$SYNC" --root "$ROOT" preflight --required-bytes 118495356573 --reserve-bytes 10737418240
"$SYNC" --root "$ROOT" size-sample --input /private/sample-of-complete-systems.jsonl
"$SYNC" --root "$ROOT" inspect \
  --url https://downloads.spansh.co.uk/galaxy.json.gz --kind full --encoding gzip \
  --coverage-start 1970-01-01T00:00:00Z --coverage-end "$OBSERVED_SNAPSHOT_END" \
  --output /private/baseline-manifest.json
"$SYNC" --root "$ROOT" download --manifest /private/baseline-manifest.json
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume --disk-reserve-bytes 10737418240 \
  import --manifest /private/baseline-manifest.json
```

`inspect` performs HEAD only. It pins HTTPS URL, exact byte length, strong ETag,
encoding (`gzip`, `bzip2`, `raw`), family and coverage. Spansh manifest bounds
retain their historical Last-Modified representation so artifact IDs and import
checkpoints remain stable. Maintenance derives its data windows separately.
Archive dates and families are explicit. Redirects, weak/missing validators and HTTP
transport are refused in production. A trusted upstream SHA256 can additionally
be set in the manifest; ETag is never represented as a cryptographic checksum.
Downloads sync each 64 MiB of progress and again at completion if needed.
Resume truncates the partial file to its last recorded synced length before
requesting the remaining bytes. A partial file from an older version has no
synced-length record and restarts from byte zero.

Do not refresh a manifest for an already-running download: preserve the pinned
manifest with its partial file. Mutable URLs may no longer serve an older pin.

Downloads reserve remaining pinned bytes plus free space before writing and
check reserve throughout. `.part` is fsynced as chunks arrive. Resume uses
If-Match, Range and If-Range, validates exact Content-Range/length and unchanged
ETag, and refuses a 200 fallback when resuming. Interrupted requests leave the
partial file. Explicit rerun resumes; no mixed generations are published.
Local SHA256 and completion receipt bind an immutable artifact; import verifies
both size and digest. Publication before receipt is crash recoverable. The
artifact name is a content identity of its manifest, not the upstream filename.
A changed validator requires a new manifest; old partials are retained for
operator review. There is no automatic deletion of artifacts or partials.

If the parent acquired the same pinned artifact independently, avoid another
118 GB download or copy:

```sh
# First finish and close the downloader and verify its HTTP transfer.
# Keep the configured .part filename stable, even after completion/adoption.
# Supply its ORIGINAL pinned manifest.
"$SYNC" --root "$ROOT" adopt --manifest /private/original-pinned-manifest.json \
  --input /private/galaxy.json.gz.part
```

Adoption checks exact size, computes SHA256 (and checks upstream SHA256 if
provided), hardlinks on the same filesystem, and writes the normal manifest and
receipt. A different filesystem fails without copying. It cannot establish
upstream authenticity from a locally computed digest alone: the operator must
bind the original validator/headers to the externally completed transfer. Do
not mutate the source after adoption. On Unix, import startup checks the
recorded file size, device, inode, modification time, and change time. A missing
or changed fingerprint requires a full SHA-256 check against the original completion
receipt before importing. An import reaching EOF checks the SHA-256 of its
source bytes before marking completion.

Run `"$SYNC" --root "$ROOT" verify --manifest /private/original-pinned-manifest.json`
to force a complete offline check. The fast path assumes a trusted artifacts
directory and filesystem metadata. It detects ordinary writes, truncation and
replacement at startup. Silent corruption invisible to filesystem metadata is
detected by the EOF or forced check. An EOF failure leaves the import incomplete
and earlier committed batches may already exist.

Preflight measures root free disk, physical memory where available, and optional
current PostgreSQL database size. Sample sizing reports raw bytes, systems,
bodies, stations and largest raw record; it does not extrapolate index/WAL or
claim a full-catalog fit. The full-fidelity estimate exceeded local capacity;
the scoped projection is the accepted approach. Measure actual selected DB
expansion including indexes/WAL during import. **Every imported chunk/projected record
checks root free space and the optional local database volume against
`--disk-reserve-bytes` (default 10 GiB)**. Reserve stops retain durable progress;
limits are never raised automatically. A single DB transaction can consume some
reserve before the next check. For remote PostgreSQL or an omitted separate
volume path, the operator must independently monitor DB data, WAL, tablespaces
and backups; root measurements do not attest another volume's capacity.

The raw array parser is strict and bounded per complete object, validates
framing/depth/JSON, and preserves numeric IDs/body/station trees. Import scans
all records but sends only in-box systems to ingestion. Progress counts scanned
(`ordinal`), selected, outside and deferred systems. Spansh checkpoints publish
committed progress at most once per second, at a transaction boundary.
Completion, an operator interrupt, or an error also publishes any remaining
committed progress.
Restarts rehash and decompress from the beginning, skip acknowledged ordinals,
and replay the uncheckpointed suffix. Gzip/bzip2 truncation and decoder errors
fail the artifact. Coverage advances only after successful traversal.

Archive observations commit individually, then publish their completed prefix
every 100 records or one second of processing. The final complete checkpoint is
written only after full parser/decompressor EOF and checksum validation. A crash
or malformed/truncated stream leaves a resumable checkpoint behind the committed
tail; canonical ingestion safely deduplicates that tail on replay.

## Prepare a Spansh shard queue

```sh
edda-galaxy-sync split /path/to/galaxy.json.gz --tier full --output /path/to/queue
edda-galaxy-sync split https://downloads.spansh.co.uk/galaxy_1day.json.gz \
	--etag '"publication-etag"' --tier 1day --output /path/to/daily-queue
```

Use one output directory per publication and keep its source and settings fixed
on retry. The command works without PostgreSQL or an initialized sync root.
It accepts a single gzip member containing a top-level array of system objects.
Each numbered `.json.zst` file is its own zstd frame, compressed at the tier's
`zstd_level` (default 3), and contains a JSON array of exact source record
bytes. `--compression-threads` accepts 1 through 4 and
defaults to 1. Additional compression threads are most useful at higher zstd
levels. At level 3, serial inflate and record scanning can limit throughput.

`--reserve-bytes` defaults to 10 GiB on the output volume. Before each shard,
the splitter checks for room above the reserve using the preceding shard size
or, for the first shard, the compressed source size. It checks compressed
writes against the reserve and discards the partial shard on failure.

Set overrides in `edda.toml` under `[galaxy-maintenance.tiers.<tier>]`. Quote
the tier key when desired, for example `[galaxy-maintenance.tiers."1month"]`.

| Tier | Default `shard_systems` | Default `index_systems` |
| --- | --- | --- |
| `full` | 1000000 | false |
| `1month` | 10000 | true |
| `7days` | `"whole"` | true |
| `1day` | `"whole"` | true |

Design decision: `"whole"` recompresses the source into a single zstd shard.
All tiers accept `zstd_level` from 1 to 22 and default to 3. An empty array
produces one shard with null ordinal and ID bounds. A numeric setting counts systems,
regardless of their size. Only the current record and bounded codec buffers
need to be held in memory. Validation checks gzip integrity, array and object
framing, and the root metadata needed by the index. The importer is responsible
for full record validation.

The SQLite `index.sqlite` transaction commits the published shard metadata,
optional system rows, and the gzip checkpoint together after the shard file
is durable. `manifest.json` is replaced atomically after that commit. Consumers
should use its shard list as the publication boundary and its `complete` flag
to decide when the entire source has been split. A retry repairs a manifest
that fell behind its durable SQLite index. The manifest reports one-based
inclusive ordinal ranges, SHA-256 of each compressed file, compressed and
uncompressed byte sizes, and offsets in the source stream.

The `shards` table contains unsigned ID and UTC timestamp ranges. When enabled,
`systems` contains global ordinal, shard number, id64, and the stamped instant.
IDs are eight-byte big-endian blobs, so byte ordering matches unsigned numeric
ordering. Dates are UTC RFC 3339 strings with nanosecond precision, with SQL
NULL for a missing date. Until #132 lands, the splitter uses the root `date`.

Resume seeks to the saved gzip access point and inflates only the suffix. Over
HTTPS, the command requires a strong ETag and makes an `If-Match` request with
`Range` for a nonzero access point. A changed ETag requires a new output queue.
Supply the final HTTPS URL directly because redirects are disabled. Rerun the
same command after a drop to resume at the last durable checkpoint. Local
manifest sources are labeled `local gzip`. The free-space reserve covers shard
bytes only; with `index_systems` enabled, `index.sqlite` also grows by about
77 MB per million systems.

## Import a Spansh shard inbox

Use a finalized v2 split manifest and a dedicated inbox for that manifest,
database and scope. The importer needs the manifest and the published
`.json.zst` files. The gzip dump and SQLite planning index can stay with the
split output. Full-dump shards at zstd level 3 can take about 97% of the gzip
size, or about 115 GB for a 118 GB dump. Stage a bounded set of shards at a time.
Copy each to a temporary filename on the inbox filesystem, then rename it to
its manifest filename after the copy is complete. Keep published files and the
exact finalized manifest bytes immutable. PostgreSQL keys progress by the SHA-256
of those bytes.

### Upgrade notes

Apply migration 0047 with `edda-galaxy-sync migrate`. Set up
`configure-budget --disk-floor-only` with the pinned full-dump metadata. Inbox
imports require disk-floor mode because byte-ceiling budgets account for a local
full dump. The same reserve applies to the sync root, PostgreSQL volume, and
inbox. Supply `--stop-file` when the watchdog marker lives outside the sync root.

```sh
"$SYNC" --root "$ROOT" migrate
"$SYNC" --root "$ROOT" --database-volume "$DATA_VOLUME" \
  --disk-reserve-bytes "$DISK_RESERVE_BYTES" configure-budget --disk-floor-only \
  --manifest "$BASELINE_MANIFEST"
"$SYNC" --root "$ROOT" import-shards \
  --manifest "$SHARD_MANIFEST" --inbox "$INBOX" \
  --max-bytes "$IMPORT_WINDOW_BYTES" --stop-file "$RUN_ROOT/disk-floor.stop"
"$SYNC" --root "$ROOT" import-shards \
  --manifest "$SHARD_MANIFEST" --inbox "$INBOX" --status
```

Each invocation drains in manifest order until it reaches a missing pending
file, the compressed-byte allowance, or a resource stop. `--reverse` starts at
the last entry. Set the allowance high enough for the next shard. Schedule
finite invocations in the desired time windows. Source size, SHA-256, framing
and system count are checked before writing rows. Only verified shards admitted
for import count toward the allowance. A failed verification leaves the file in
place and is reported on exit. Replace it atomically with a verified copy to retry.

Every write group commits its shard-local ordinal and both rejection counters
in PostgreSQL with its rows.
Re-running the same manifest and scope verifies the file again and skips writes
for the committed prefix. After EOF,
the importer commits completion and removes the file. A verified copy left
behind after completion is removed on retry without reapplying its rows or using
the byte allowance. Queue status reports pending, in-progress, done and failed
shard counts. Failed records a verification failure. In-progress includes
paused shards with a recorded attempt. `foreign_files` lists existing files that
fail verification under completed shard names. Queue completion requires a
durable completion entry for every shard.

Shard imports do not record a Spansh coverage-chain generation (#148). Rolling
maintenance still needs its own [bootstrap](#periodic-spansh-maintenance).
Baseline coverage anchors (#134), aggregate dashboard status and bounded HTTPS
prefetch remain follow-up work.

### Manual check (needs real data)

Stage a few representative shards on the database host. Run with a compressed
byte allowance and confirm the reported shard counts and inbox usage after each
invocation. Measure free space on the inbox and PostgreSQL volumes against the
configured reserve during the import.

## PostgreSQL import progress and coverage

Apply the legacy import progress migration with the updated
`edda-galaxy-sync migrate` command before starting the import. Use the initialized
sync root and the target writer connection. Import, reconcile, maintain, catch-up,
and coverage-snapshot do not apply migrations at startup. The migration is
idempotent and independent of the optional online galaxy indexes.

```sh
"$SYNC" --root "$ROOT" migrate
"$SYNC" --root "$ROOT" --database-volume-path /actual/local/postgres/volume \
  import --manifest /private/baseline-manifest.json
```

- `edda_galaxy.import_progress` mirrors durable checkpoints by canonical sync
  root path, scope hash and artifact ID (the source identifier in the checkpoint
  filename). At checkpoint boundaries it records up to one sample every 60 s,
  plus a sample on completion, SIGINT, SIGTERM or a storage reserve/budget stop. A stop
  reports the last durable prefix and exits nonzero. Progress history is
  retained without automatic pruning, at about 1,440 rows per day for each
  active import. Use `import-progress prune`, described below, to thin
  finished imports.
- Disk fields report available and total bytes for the sync root and optionally
  `database_volume_path` (`--database-volume-path` or
  `EDDA_GALAXY_DATABASE_VOLUME_PATH`). The existing `--database-volume` also
  supplies the telemetry path if the new option is absent. Measurements are
  local to the importer, so omit the volume setting if PostgreSQL storage is
  remote. Unavailable filesystem measurements are NULL. The database size
  comes from a separate, time-limited `pg_database_size(current_database())`
  probe when a progress sample is due and the previous probe is at least five
  minutes old. Rows use the latest probe result, or NULL if that probe failed
  or timed out. The new option measures
  capacity. Use `--database-volume` to enforce a reserve on that volume.
- `source_total` is the verified artifact's pinned byte length for raw, gzip and
  bzip2 inputs, including archives. `source_position` is the number of artifact
  bytes read by the input stream, including buffered lookahead. It can reach
  the total before the record checkpoint reaches EOF and cannot serve as a seek
  offset. A stop before any new checkpoint may have no position. The ordinal
  is the durable record count.
- `edda_galaxy.coverage_snapshot` keeps the latest three import samples per
  root, scope and source. It records the checkpoint ordinal at the first
  checkpoint after each ten-minute interval and always at completion. Import
  snapshots count selected source records, including nested stations and
  projected archive observations. Archive counts can include repeat
  observations of the same entity. Import evidence is NULL.
- On resume the importer uses the latest usable snapshot at or before the local
  checkpoint. `resumed_gap_ordinals` counts skipped ordinals that the restored
  tallies did not cover, cumulatively across resumes. Without a usable snapshot
  the new tallies start empty and the gap is the entire saved prefix. A restored
  snapshot carries its original detail grid forward.
- Import telemetry is best effort. Writes use a separate connection and
  short transactions with a one-second statement timeout and a two-second
  client deadline per operation. On a timeout or connection failure, due
  publications retry on a fresh connection after an exponential backoff
  starting at one second and capped at ten minutes. In-memory coverage tallies
  continue accumulating during outages. The durable import checkpoint remains
  authoritative. Missing tables produce a warning and disable further reporting
  for the command.

### Import classification

The dashboard imports feed (`/v1/dashboard/galaxy/imports`) returns one entry
per root, scope and source. Each entry carries `classification`,
`first_observed_at` (the source's oldest retained sample), `latest` and up to
500 downsampled `history` samples from the last seven days. When the dashboard
database login can read `edda_galaxy.maintenance_status`, the feed also
returns that row as `maintenance`. Both the Rust API and the Bun dashboard run
the same query, so the two feeds agree.

Classification uses the newest sample and the maintenance status row. The
rules apply in this order:

| Classification | Rule |
| --- | --- |
| `complete` | The newest sample is complete. |
| `active` | The newest sample is less than 30 minutes old, or maintenance is downloading or importing this artifact (`tier` and `etag` match a listed generation). |
| `superseded` | The chain lists the artifact in `superseded_bootstraps`, or it is an incomplete day, week or month generation whose nominal cutoff is at or before `chain.covered_until`. |
| `stopped` | Anything else, for example a full dump stopped on purpose. A stopped import can resume. |

A running import records a sample about once a minute while its batches
commit. Telemetry write retries back off to at most 10 minutes, so the
30-minute window keeps a slow or briefly unreachable import `active`. A
stopped import is reported as `active` for up to 30 minutes after its last
sample. Maintenance writes `chain_state` when a cycle starts and when it ends,
so an artifact first imported in the current cycle is usually not listed yet
and relies on the recency rule. The maintenance rules (`active` through
maintenance, and `superseded`) apply only to imports whose `scope_hash`
matches `chain_state.scope_hash`. An import of the same artifact under another
scope is classified by completion and recency alone.

The maintenance `chain_state` lists up to 256 generations with the newest
nominal cutoffs as `generations`, oldest first. It sets `generations_truncated`
when older entries were omitted, and lists `superseded_bootstraps`. Each
generation reports `artifact`, `kind`, `etag`, `complete`, `nominal_cutoff`,
`observed_data_cutoff`, `window_start`, `effective_cutoff` and
`shortfall_seconds`. `latest_generations` still names the newest generation
of each kind. Classification and the coverage timeline read both lists, so a
truncated `generations` list keeps the current full dump and month bootstrap.
A status row written by an earlier release has only `latest_generations`, and
the first maintenance cycle after the upgrade writes the full list. A missing
or unreadable status row leaves only the completion and recency rules.

### Prune finished import progress

`import-progress prune` thins the samples of `complete` and `superseded`
sources, classified by the same rules. It leaves `active` and `stopped`
sources untouched. A pruned source keeps its first and last samples plus the
newest sample in each of `--samples` (default 120) equal time buckets between
them. The buckets depend only on the first and last samples, which are always
kept, so a repeated run deletes nothing.

The command is a dry run unless `--apply` is given. A dry run reports each
source's classification, sample count, time range and the number of samples
it would delete. `--limit` (default 100,000) caps the samples deleted in one
run; run the command again to continue. Each source is pruned in its own
transaction under the reporter's advisory lock. A source that gained a sample
since classification is reported as `changed` and skipped. The command needs
only `--database-url` (or `DATABASE_URL`) for the writer database. It does not
need an initialized sync root.

```sh
"$SYNC" import-progress prune
"$SYNC" import-progress prune --apply
```

Coverage counts use JSON numbers. Population sums use decimal strings. The
sparse 256 × 256 galaxy grid covers X −45,000 to +45,000 and Z −25,000 to
+70,000 ly with a square cell size of exactly 95,000 ÷ 256 = 371.09375 ly.
Outlying coordinates are clamped to the nearest bin along each axis. Height
uses 400 bins of 25 ly from −5,000 to +5,000 ly, clamping outliers into the edge
bins. A box scope uses 10 ly detail cells over its X/Z extent. With a
galaxy-wide scope, optional `coverage_detail` (`--coverage-detail X Z HALF_EXTENT_LY`)
selects a 10 ly detail grid with a positive half extent up to 500 ly. Without
either setting the detail grid is NULL.

Schema 2 appends an array of eight age counts to every sparse galaxy and detail
cell. The cell shape is `[x, z, systems, populated, age_counts]`. Counts are for
all systems represented in the cell. The buckets use elapsed UTC time and
include their lower bound and exclude their upper bound.

| Bucket | Elapsed time |
| --- | --- |
| Under 1 day | [0, 1 day) |
| 1–7 days | [1, 7 days) |
| 7–30 days | [7, 30 days) |
| 30–90 days | [30, 90 days) |
| 90 days–1 year | [90, 365 days) |
| 1–3 years | [365, 1,095 days) |
| 3+ years | 1,095 days or more |
| Unknown | Missing, unparseable or future-dated observation |

Age is relative to the snapshot's `age_reference`, a UTC timestamp with
microsecond precision. Import tallies use the Spansh system clock selected for
ingestion (the oldest system-scoped clock, including its fallback rules) or the
EDDN archive message timestamp. The importer fixes `age_reference` when the tally
starts and keeps it across periodic publications and resume. The row's
`observed_at` still records each publication. Store rescans use the newest
provenance stamp on the system entity and the read transaction's start time,
which is also the row's `observed_at`. Plotted-route stamps do not count as
observations of a system, so a system known only from routes has unknown age.
The missing Spansh clock sentinel counts as unknown for both paths.

Schema 1 snapshots have four values per cell and still render in the Bun
dashboard. When resuming schema 1 tallies, prior counts go in the unknown
bucket and the importer starts a new age reference for subsequent observations.
The change requires no database migration. If a snapshot would exceed the
existing 4 MiB JSONB limit, the writer stores each grid's cell array as
gzip-compressed JSON in the base64 `cells_gzip` field instead of `cells`.
Importer resume and the Bun dashboard decode either form.

Allegiance and economy count populated systems. Station types count selected
station records. Category lists show the top 32 and put the remainder in
`other`. The importer tracks at most 256 distinct labels per category and
128 bytes per label. Excess values add to `other` and set `truncated`. A
private continuation table preserves category counts across import resumes.

Run an on-demand store rescan against the migrated database to aggregate current
live system and station projections and retained evidence. Its PostgreSQL
read transaction uses repeatable read with a one-hour statement timeout by
default. The command then inserts a complete store snapshot in a short write
transaction and keeps the latest three store snapshots across all runs.

```sh
"$SYNC" --root "$ROOT" coverage-snapshot --statement-timeout-seconds 3600
```

The rescan groups data in PostgreSQL. Its evidence section includes retained
source counts and up to 4,096 UTC days of EDDN live counts, with truncation
recorded if the day or source list exceeds its limit. The store view reflects
reconciled entity fields. In particular, a Spansh import can count population
and economy from source records even when the legacy projection has no such
fields on those systems. Import landmarks use the first matching record.
Store landmarks use the earliest name observation still present in the projection
when duplicate exact names exist. Store scans can be expensive on a large database.
Use the updated migration-aware binary for subsequent legacy migrations.

## Periodic Spansh maintenance

`reconcile --manifests /private/snapshot-list.json` and `maintain` refresh
publication metadata with HEAD. They choose the first newer generation that
bridges the imported chain in this order: 1day, 7days, 1month. A completed
generation's ETag is skipped for the same URL, tier and scope. A broken chain
requires explicit recovery through a month re-bootstrap or full import.

The nominal cutoff is the most recent 22:00 UTC at publication. Selection uses
the nominal windows of unimported candidates. After EOF, coverage ends at the
earlier of the nominal cutoff and the newest parsed observation. Day and week
windows are measured back from that effective cutoff. The month start is the
oldest per-record observation maximum within the provisional 30-day window.
Records outside the configured scope contribute to these measurements.
Timestamps later than the artifact's publication time are upstream errors and
are ignored, so one future-dated record cannot hide a short data window. A
generation with no usable observation, such as an empty dump, is recorded as
complete but does not extend coverage. Older
timestamps are common in rolling dumps, and the measured interval describes
visible observations, not a complete record of upstream modification times.
Abutting windows and gaps of up to 15 minutes count as continuous. A scheduled
cutoff within that tolerance of the covered end is already current for selection.

The chain is written atomically to `spansh-coverage.json` in the sync root.
Use `status --spansh-coverage` to report the interval, gaps, baseline status,
and nominal and observed ends by tier. `nominal_covered_until` is the end
computed from nominal cutoffs alone; when it is later than
`chain.covered_until`, observed data moved the end back. Maintenance results
also record the
selected generation's cutoff shortfall in seconds. Run `coverage-snapshot`
with the same `--root` to include the chain in the published dashboard store
snapshot. Maintenance selection continues to use the local chain.
An older `coverage.json` watermark is retained as an unanchored label.

Run `maintain --bootstrap month` in a separate, initialized maintenance root
with its own configured scope to seed the chain explicitly. The recorded
accepted gap begins at the tracking epoch (1970-01-01 UTC) and ends at the
measured start of the month window. `--bootstrap` applies only while the chain is empty,
so it can stay set on later runs; `ops/galaxy-import/run-maintain.sh` passes it
from `MAINTAIN_BOOTSTRAP`.

Spansh regenerates its 1-month dump daily. After the download and before the
import, maintenance records the manifest in `ROOT/spansh-bootstrap.json`.
A restarted `maintain` uses the pinned local artifact and its checkpoint even
after the upstream ETag changes. Both forms of `status` report the artifact and
reason under `month_pin`. Maintenance clears the pin after recording the
completed checkpoint and coverage generation, then resumes rolling selection
on the next cycle.

**Design decision:** On an unseeded root from an older binary, the first
`maintain --bootstrap month` pins the available local month with the highest
checkpoint ordinal, breaking ties by the latest cutoff. The normal import
verifies the local bytes before resuming. Once that bootstrap completes and
rolling coverage reaches the nominal cutoff of an abandoned month from the
same source, maintenance can retire its bytes while preserving the checkpoint and receipt.

Maintenance never switches away from a pinned month on its own. If the
pinned bytes are missing or fail verification, each cycle fails, and
`maintenance.json` names the pinned artifact and its pin file. Restore the
bytes that match the pinned manifest to resume. If the pinned local artifact
cannot be restored, stop maintenance, back up `ROOT/spansh-bootstrap.json`,
and replace its contents with JSON `null`. Restart with
`maintain --bootstrap month` to select the current month for an unseeded root.
The `null` entry bypasses recovery of an older local checkpoint until
maintenance pins the newly downloaded artifact. Rows already written from the
abandoned month stay in the database; the newest observation still wins for
each field.

When no rolling tier bridges the chain, `maintenance.json` and
`status --spansh-coverage` show the last detected break, including the previous
end, the available month candidate's nominal window start, the estimated gap
in seconds when known, and the recovery command. Stop the scheduled maintenance
process and run
`maintain --rebootstrap month --once` with its existing root, scope, database,
and resource options to accept the gap. This imports one pinned month
generation (`spansh-rebootstrap.json`) and records the accepted gap in
`accepted_gaps` through the measured window start when the import completes.
The chain still lists the gap under `gaps`, and `continuous_since` restarts
at the month window, so an accepted
gap is never reported as coverage. While the pin exists, scheduled maintenance
refuses to run. A pending month bootstrap pin likewise makes `--rebootstrap`
refuse to start. Rerun the same command after an interrupted import to resume
the pinned generation, then resume normal maintenance. To abandon a
re-bootstrap whose local bytes cannot be restored, stop maintenance, then back
up and remove `spansh-rebootstrap.json`. A continuous chain with
an available bridging generation refuses re-bootstrap. A legacy-only root can
use the same command or `--bootstrap month`. Its watermark remains visible as
an unanchored label, and the first accepted gap extends from the tracking
epoch to the new month window. Binaries that predate `accepted_gaps` read only
the first accepted gap.

To recover with a full snapshot, run an explicit full import in the affected
root or run `maintain --allow-full --once` there. The full snapshot can anchor
the newest chain, and older coverage history remains visible.

For a concurrent full import, use a separate root. The per-root import locks allow
both processes to proceed while the database advisory lock serializes chunk
writes. Each root has its own filesystem budget accounting, so account for
the other root's disk footprint when setting shared capacity limits.

`maintain` is a foreground supervisor for Spansh:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume maintain \
  --day-url "$SPANSH_DAY_URL" --week-url "$SPANSH_WEEK_URL" --month-url "$SPANSH_MONTH_URL" \
  --interval-seconds 21600
```

Supply rolling URLs from the current Spansh downloads listing. Full URL defaults
to `https://downloads.spansh.co.uk/galaxy.json.gz`. A full baseline/fallback is
refused unless `--allow-full` is explicitly supplied. Failed cycles record
partial coverage and retry on the next interval (minimum one hour); previous
coverage is retained. `maintenance.json` records the local outcome.
Migration 0052 adds the PostgreSQL lease and status row used by both the CLI
and opt-in API maintenance. The lease identifies the host that owns the local
files. Completed generations supply validators for conditional HEAD requests.
An HTTP 304 leaves the existing generation in place without downloading it.
See the [runner upgrade and API settings](../ops/galaxy-import/README.md#upgrade-to-leased-maintenance).
SIGINT or SIGTERM during sleep exits with status 0. During
discovery or an HTTP download, either signal stops maintenance with status 130.
During artifact verification, either signal stops hashing between reads and
exits 130. The downloaded bytes stay on disk and a later run verifies them from
the beginning before publishing a receipt. During import, either signal stops
admission, settles the open transaction group, and publishes committed progress.
An interrupted import exits 130, or 0 if the import completed. The 30-second
shutdown deadline applies when draining verification or import work. An expired
deadline exits 124. Direct imports and the download and import phases of
reconcile use the same behavior. SIGTERM during reconcile discovery still
exits with status 143. `download`, `verify`, `adopt` and `split` also stop
between reads on either signal and exit 130 without publishing a receipt or a
partial shard. A second signal during the shutdown deadline is ignored. Archive
catch-up exits with status 130 when a signal leaves an archive pending. A completed list publishes its final state before exiting
with status 0. Capture remains independent.

By default, `maintain` retains one completed source artifact per rolling tier
for verification. Set `--retain-completed-per-tier N` (at least 1) to keep
more. The newest completed generation of each tier is always kept. Maintenance
keeps manifests, download receipts, import checkpoints, and chain records. It
retires older rolling bytes once this root records a complete checkpoint and
chain entry for the artifact or marks a month bootstrap superseded. It also
removes superseded partial downloads and their durable offsets when a probe
reports a different ETag for the same rolling URL. Full dumps, shard inbox
inputs, and inputs referenced by unreadable checkpoints remain protected.
Incomplete checkpoints protect their inputs unless the completed bootstrap
supersedes that month in the same scope. When another process holds the
root's download, import, or verification lock, retirement waits for a later
cycle. Retirement decisions depend only on durable state, so a rerun after a
crash completes any remaining removals. Each cycle lists its retirements in
`maintenance.json`. To verify retired bytes again, restore the original
generation matching its pinned manifest and receipt.

### Hold an import

`import-hold` delays the next import without stopping `maintain`:

```sh
"$SYNC" --root "$ROOT" import-hold set --hours 8 --reason "Compare the dump first"
"$SYNC" --root "$ROOT" import-hold show
"$SYNC" --root "$ROOT" import-hold release
```

Use the root of the running `maintain`. It still discovers, downloads and
verifies the next dump, then waits with the phase `held` and logs the path of
the dump. The lease and query performance collection continue. The import starts
within seconds of the release, or when the hold expires after `--hours` (1 to
72). Every cycle waits, including `--once` and one that resumes a partial import
after a restart.

A hold does not pause an import that is already running, and it does not affect
direct imports or `reconcile`. A hold file that cannot be read fails the cycle
instead of letting an import start. Until the import finishes, `maintain` does
not look for newer dumps.

### Query performance during maintenance

While `maintain` holds its lease, it also records which SQL statements use the
database and what looks wrong. See [query performance](QUERY-PERFORMANCE.md) for
the server settings, the report and the cost. This runs on its own connection,
and its failures do not affect a cycle.

### Upgrade notes

Existing chain and checkpoint files remain readable. The first read after
upgrade recomputes the intervals from the complete-scan observation maxima
already recorded, so a previously reported end can move backward and expose
a gap. Compare `nominal_covered_until` with `chain.covered_until` to see the
move. The intervals are clamped to nominal cutoffs, so a recorded observation
after publication cannot extend coverage. A backward move never starts an
import or a deletion by itself: the next cycle selects a bridging tier or
reports a broken chain, and retirement removes only the bytes of completed
generations, which cannot fill a gap their own data does not cover.
Incomplete generations still contribute no coverage, and their checkpoints
keep protecting their artifacts. Existing month entries retain their nominal
start until a new month generation provides a measured start. Older
checkpoints missing prefix observations retain estimated bounds. No artifact
IDs or ETags change.

### Manual check (needs real data)

On completed 1day, 7days, and 1month generations, compare `nominal_cutoff`,
`observed_data_cutoff`, and `effective_cutoff` in `status --spansh-coverage`.
Check the month `window_start` against the completed import receipt.

## Fill capture gaps from finalized archives

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" fill-gaps --max-days 7
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" status
```

Run `fill-gaps` in the capture root that contains `capture-events.jsonl`.
Use a configured projection scope and storage budget. Schedule `fill-gaps`
as a separate job. `maintain` and `run-maintain.sh` do not call it.

An interruption stays open until the next durable `capture_receipt`. After
an unclean exit, the next start uses the latest durable spool timestamp, the
`last_durable_at` time in `listener.json`, or the prior receipt, whichever is
newest. `listener.json` keeps that time after queue cleanup removes the spool
tail. The planner adds a three-minute margin at both ends before
rounding to UTC days. A day's archives become eligible two hours after that
day ends. `status` reports the intervals, filled days, and pending day/family
work. Both commands skip malformed complete event lines and report their
count. Provide the database URL to read receipts shared by roots with the
same projection scope.

The command probes unreceipted families from the oldest eligible day forward
and counts only days with importable archives toward `--max-days` (1 to 31).
Use `--from` to narrow the dates probed. Journal files import before Commodity,
Outfitting and Shipyard files, and those before `CAPI.FCMaterials` and
`Journal.FCMaterials`, which only name a carrier that the others can store. A
missing `Journal.CarrierJump`, `Journal.Docked`, `Journal.FSDJump`, or
`Journal.Location` archive holds back those five families for that day. Other
missing Journal families stay pending while they can proceed.
Docking files import after the same day's `Journal.Docked` file. Their messages
for stations that are still unknown are not retried once the file has a receipt.

Each processed day/family file has a PostgreSQL receipt keyed by scope. Later
runs skip its metadata check and ignore republications with a new ETag. The
download is deleted after the receipt commits. The gap cache retains at most
one interrupted download for reuse. The projector preserves the newest
observation timestamp. `duplicate_messages` includes both live copies and
copies already committed by a partial archive run. `deferred_archives` in the
fill report counts deferred observations of those five families by day and
family. Those files receive receipts after processing, so later runs do not
retry them. To replay one after other data stores its systems or carriers,
delete the row of that day and family from
`edda_galaxy.archive_receipt` and run `fill-gaps` again.

### Upgrade notes

Update every binary that uses the projection database before any binary runs
`migrate` to install migration 0048. An older binary rejects 0048 with
`unknown galaxy migration`. `run-import.sh` runs migrations on every start.

The updated listener records durable receipt events. Gap planning starts at
the first `capture_receipt` and ignores earlier events in legacy logs. A log
with no receipt history yields an empty gap plan.

## One-time finalized archive catch-up

```sh
"$SYNC" --root "$ROOT" discover-archives --from "$START_DATE" --until "$EXCLUSIVE_END_DATE" \
  --output /private/finalized-archive-list.json
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" catch-up \
  --manifests /private/finalized-archive-list.json --from "$RANGE_START_UTC" --until "$RANGE_END_UTC"
```

Discovery constructs completed-date EDGalaxyData `YYYY-MM/Family-DATE.jsonl.bz2`
URLs and HEAD-pins them; no body is downloaded. Dates are UTC, until-exclusive,
maximum 31 days, and may not include today. Missing selected family files fail
explicitly. Discovery defaults to every family the projector reads. Use
`--families` to select a subset of available families. The archive has no
`Journal.DockingGranted` or `Journal.DockingDenied` files for earlier years, so
leave those families out of older ranges. `Journal.ScanOrganic` files start in
July 2026, and those of `CAPI.FCMaterials` and `Journal.FCMaterials` in
September 2022. All selected families enter the same scoped `ingest_eddn` path
as live data. Capture must already own the capture lock. The explicit finite
catch-up range/list is pinned in a ledger, imports/downloads are receipted, and
an identical rerun is a no-op. Explicit additions within the same pinned range
are allowed to close a later finalized day; previous artifacts must remain in
the list. `fill-gaps` can run independently of this pin and without a listener
running.

Current-day files are mutable raw JSONL, so finalized bzip2 archives are preferred.
They cannot fill the partial-day gap to a listener started today until that day
is finalized. `catch-up-state.json` reports processed artifact count, latest
available end, listener start and partial coverage; processing the provided list
is not a claim that capture-start coverage or every family/day is complete.
Remote archive capture itself may have gaps. Preserve and explicitly revisit
this unfilled range after finalization.

## Backfill projections from retained chunks

TOAST-order backfills require PostgreSQL 17 or later, the chunk membership
index from migration 0046, and migration 0056. Stop existing backfill workers
and install the schema with `"$SYNC" --root "$ROOT" migrate`. Migration 0056
adds a cursor table without rewriting record storage. Upgrade binaries that
audit the galaxy schema and restart those services with the new binaries after
migration. If the backfill uses a separate database role, it needs `SELECT`
on `edda_galaxy.backfill_cursor` and `SELECT, INSERT, UPDATE` on
`edda_galaxy.backfill_toast_cursor`.

An apply run refuses a legacy hash-order cursor for its extractor, including
completed legacy ranges. A hash checkpoint cannot identify the equivalent
prefix in TOAST order. Stop that extractor's workers and reset its old progress
before restarting with the new binary. For example, to reset all three
projection extractors together:

```sql
DELETE FROM edda_galaxy.backfill_cursor
WHERE extractor IN ('stations', 'body-signals', 'body-values');
```

Use `extractor = 'scan'` to reset a legacy diagnostic scan. The reset leaves
projections in place. Guarded upserts preserve newer forward observations when
the new walk revisits records.

The `scan` extractor validates retained records and writes only progress.
For an operator-approved check, set `DATABASE_URL` to the writer connection
and `DATABASE_VOLUME` to the local mount that stores PostgreSQL data. Run a
bounded sample first.

```sh
"$SYNC" --root "$ROOT" --database-volume "$DATABASE_VOLUME" \
  backfill --extractor scan --limit 1000 --batch-size 16 --delay-ms 25
"$SYNC" --root "$ROOT" status
```

The command prints chunks, live systems, compressed and decoded bytes, retries,
elapsed time, and read, decode and write rates. Read time covers the cursor
lookup and the chunk and membership query, so it carries the storage I/O. The
write rate for `scan` measures cursor publication only, so a `scan` run bounds
the walk's read and decode cost, not an extractor's derived writes.
Each invocation snapshots live chunk keys into a connection-local temporary
table, which requires the database `TEMP` privilege. Setup scans the record chunk
heap without reading TOAST payloads and takes up to 60 seconds per statement.
The table's index lets batches seek by ascending TOAST value ID without scanning
the heap again. PostgreSQL marks `pg_column_toast_chunk_id` as `STABLE`, so it
cannot index the expression directly. Value IDs approximate insertion order.
Inline payloads sort first at ID zero and use the hash to break ties.
A `refs` update preserves the payload pointer even when the heap row moves.

Value-ID order reads chunks written in one pass as one forward sweep of the
TOAST relation. When later chunks reuse space freed by vacuum, each generation
of reuse adds one more forward sweep that skips other generations' pages. A
synthetic fixture with three rounds of 20% churn needed three backward jumps
and 6.3 times the relation's length in total seek distance. Hash order needed
222 backward jumps and 143 times the relation's length. Reproduce with
`cargo test -p edda-galaxy --lib toast_walk_locality -- --ignored --nocapture`.

Sixteen disjoint ranges partition the unsigned 32-bit value ID by its high four
bits. Use `--shard 0` through `--shard 15` to assign separate ranges to workers,
or omit the option to visit them in ascending order. PostgreSQL assigns value
IDs from one cluster-wide OID counter that starts at 16,384. Until a cluster
has assigned about 268 million OIDs, every value ID falls in shard 0 and shards
1–15 complete immediately. Separate shard workers then do not divide the walk,
so run one unsharded worker per extractor. After the counter wraps, new values
restart in shard 0.

`--batch-size` sets the maximum chunks per statement and transaction (default
16, range 1–64). Each batch also limits the sum of decoded chunk sizes to
64 MiB. Payload and live ordinals share one statement snapshot. The walker
skips retired or missing chunks and stale ordinals. `--dry-run` starts from the
beginning and uses read-only batch transactions. `--limit` counts live chunks
for this invocation and caps the last batch. A worker checks the PostgreSQL
volume's free space before setup and each batch using `--disk-reserve-bytes`
(default 10 GiB). The delay applies after each batch with no transaction open.

Send SIGTERM to checkpoint the in-flight batch and exit with status 130. Run
the same command to resume from the last committed value ID and hash. The
cursor and derived writes commit together with the connection's normal
durability settings. A worker sharing a range takes the same cursor row lock.
`status` reports visited ranges and completion. Changing an extractor's
revision starts a new walk according to that extractor's revision rules.
After a logical restore or record rewrite that changes physical TOAST IDs,
delete the affected rows from `edda_galaxy.backfill_toast_cursor` before
resuming.

Batch statements use a 5-second timeout, a 500 ms lock timeout and a 15-second
idle-in-transaction timeout. A lock or statement timeout, deadlock or
serialization failure rolls back the batch and retries from the last committed
cursor up to five times with a backoff of 0.5 to 8 seconds.
The body-value record write lock uses a separate wait and retry policy.

Deploy the derived projection's forward writes to every record writer before
backfilling. New chunks can fall outside the invocation's work list, in a
completed range, or behind the saved cursor when PostgreSQL wraps and reuses
OIDs. Forward writes must project the whole reconciled record of each system
that moves, during both ingestion and compaction repacks. Extractors compare
retained field stamps under a derived row lock or with an atomic conflict
predicate. Newer forward rows win, including forward rows at equal observation
times. Extractors that need stable membership acquire the record write
lock after decoding and recheck each chunk's membership before writing.

### Station capabilities

Run a bounded sample after upgrading every record writer, including writers
that run standalone compaction. Apply-mode compaction roles also need
`SELECT, INSERT, UPDATE` on `edda_galaxy.entity` and
`SELECT, INSERT, UPDATE` on `edda_galaxy.evidence` to project moved
stations and maintain their evidence references.

```sh
"$SYNC" --root "$ROOT" --database-volume "$DATABASE_VOLUME" \
  backfill --extractor stations --limit 1000 --delay-ms 25
```

The walk tracks a separate `stations` revision. Chunks with station fields
also run a batched entity and provenance write. Measure the reported read,
decode and write times before extending the run. The same command resumes an
interrupted or bounded run.

Forward station writes run inside the Spansh writer transaction. Under leased
maintenance, that transaction passes the maintenance fencing check before it
writes. The station backfill and standalone `compact-records` hold no lease
and are not fenced. They do not write import checkpoints or maintenance status.
Their entity writes change only station fields, through per-field observation
precedence under entity row locks. Compaction also takes the record write
lock for its membership changes. A
concurrent or stale maintenance holder therefore cannot make either of them
replace a newer observation.

Each field carries its own observation stamp. Arrival distance is in
light-seconds. Pad counts use `small`, `medium` and `large`, including observed
zeroes. All three counts must be present to record a pad observation. The
separate `padInferredFromType` field gives a size hint when the winning station
type implies a size and observed counts are absent: `large` for Coriolis, Orbis,
Ocellus, asteroid bases, planetary ports and carriers, and `medium` for
outposts. Type matching ignores case, spaces, hyphens and underscores, so
journal and dump spellings agree. Settlements and other types have no hint. Services are a sorted,
deduplicated list of display names. The alias list in
[the station projection](../edda-galaxy/src/stations.rs) maps known journal
symbols and dump names to the same spelling and retains unknown strings
verbatim. An explicit empty list remains an observation.

For a real-data check, use a known station's market ID after its chunk has been
processed. Compare counts and arrival distance with the retained record or
a newer Docked observation.

```sql
SELECT data->'landingPads', data->'distanceToArrival'
FROM edda_galaxy.entity
WHERE world = 'live' AND kind = 'station' AND key = '<market-id>';
```

To roll back the diagnostic scan, stop the scan workers and delete its cursor
rows. This resets resume state without changing retained records.

```sql
DELETE FROM edda_galaxy.backfill_toast_cursor WHERE extractor = 'scan';
```

Binaries without a migration refuse the schema while it is installed. To
return to a binary without migration 0056, stop every backfill worker and
remove the TOAST cursor table and its migration record together. That binary
resumes hash-order progress from any legacy cursor rows that remain.

```sql
BEGIN;
DROP TABLE edda_galaxy.backfill_toast_cursor;
DELETE FROM edda_galaxy.migration WHERE version = 56;
COMMIT;
```

To return to a binary without migration 0051, also drop
`edda_galaxy.backfill_cursor` and delete migration version 51 in the same
transaction.

### Body and ring signals

Install migration 0053 and upgrade every writer before running the signal
backfill. Bound-role installs grant the public reader SELECT on
`edda_galaxy.body_signal`. For a standalone reader, repeat the reader grant
after migration. Restricted writers need SELECT, INSERT and UPDATE on
`body_signal`.

```sh
"$SYNC" --root "$ROOT" --database-volume "$DATABASE_VOLUME" \
  backfill --extractor body-signals --limit 1000 --delay-ms 25
```

The extractor uses its own revision and projects counts, genera and ring
hotspots. Measure the sample before extending the run. Leased forward writes
execute in the fenced writer transaction. The backfill and standalone
compaction are lease-exempt and compare observation clocks before replacing
snapshots.

Replay finalized `Journal.SAASignalsFound` and `Journal.FSSBodySignals` archives
for pre-upgrade EDDN observations. For previously completed archives, use a
fresh sync root with the identical scope directed at the same writer database.
Use verified finalized manifests with the regular `download` and `import`
commands. Existing entity receipts deduplicate the entity write while the
signal projection independently accepts missing or newer observations.

Signal counts use lowercase keys without the journal's symbol wrapper, such as
`biological`, `planetarymininglocation` or `platinum`, and replace the full
previously observed map. An omitted kind in a supplied map counts as zero. A
missing count map leaves counts unchanged. A positive biological count with an empty genus list
gives FSS evidence and preserves previously observed genera. A zero biological
count clears genera at or before that observation. A genus observation does
not establish a species or farm. Count and genus clocks are `timestamptz`
values with source codes (1 for Spansh backfill, 2 for forward Spansh, and 3
for EDDN). Empty snapshots retain their clocks in the row. Body facts fill in
when a scan arrives after the signals: a changed Spansh record updates them,
and an EDDN `Scan` updates an existing row without creating one.

Ring rows use the ring's own local body ID, decoded from the Spansh ring ID64
or taken from the journal's BodyID. A ring without a usable ID is skipped.
Previously retained Spansh maps merged kinds by key. A backfill can project
only the retained map, so it cannot recover historical omissions already lost
to the old merge. A new complete dump observation replaces that map. For a
real-data check, compare a known body and a known ring with source records,
then inspect the same addresses using the batch route's `body_signals` include.

### Estimated body values

Install migration 0054 and upgrade every writer before backfilling. If you use
a standalone public reader role, repeat its reader grant after migration.
Restricted writers need SELECT, INSERT, UPDATE and DELETE on
`edda_galaxy.body_value`.

```sh
"$SYNC" --root "$ROOT" --database-volume "$DATABASE_VOLUME" \
  backfill --extractor body-values --limit 1000 --delay-ms 25
```

The mapped floor defaults to 300,000 Cr. Set `EDDA_BODY_VALUE_FLOOR` to the
same whole-credit value on all writers and backfill workers. Restart the
writers with the new setting before backfilling. A changed floor or formula
revision resets the body's chunk-walk cursors. Use one configuration across
concurrent workers. The bounded command reports read, decode and write
durations and the number of retained planets skipped for missing mass.
The full walk reads and decodes every live chunk. Measure a bounded pass to
estimate the remaining time on the target database.

Body-value backfills can run during Spansh maintenance imports and record
compaction. After decoding a batch, a worker queues for the record write lock
for up to 15 seconds. PostgreSQL grants the lock in request order, so the
worker runs between import write groups, each of up to four chunks. The
membership recheck and writes then use the usual short timeouts. The worker
holds the lock until it has rechecked and written every chunk in its batch, so
a default batch of 16 chunks holds it longer than one import write group. Use
`--batch-size 4` to keep each hold comparable to an import write group. If the lock
stays busy for the whole wait, the batch rolls back and the worker queues
again. These waits have no retry limit, so a worker waits out a long import
or compaction instead of exiting, and each one counts as a retry in the
output. On SIGTERM during the wait, the worker publishes the batch if it gets
the lock within the wait. Otherwise it keeps the previous checkpoint. Either
way it exits with status 130.

A newer below-floor estimate deletes the sparse row. The value projection
compares retained body facts with public Scan evidence in the existing entity
store. Spansh backfill covers retained members. To reprice Scan-only members
after a configuration change, or to capture pre-upgrade Scan evidence, replay
the applicable finalized `Journal.Scan` archives with the matching scope.
The batch route's `high_value_bodies` include returns estimated scan and
mapped credits under prior-discovery and prior-mapping assumptions, without
a mapping efficiency bonus.

Radius reads filter on `point(x, z) <@ box(...)` so the spatial index
applies, then sort the matches by estimate. The table has no
estimate-ordered index: with a `LIMIT`, the planner could walk such an index
and filter every row when the region is sparse. Planet Scan ingestion takes
the record write lock in shared mode, so it waits for a Spansh chunk write
or value backfill batch already in progress.

### Reported footfall

Migration 0065 adds `edda_galaxy.body_footfall`, filled from Live `Scan`
messages that carry a boolean `WasFootfalled` on a landable planet, and from Live
[exobiology scans](#exobiology-scans), which prove that somebody walked on the
body. The [galaxy crate](../edda-galaxy/README.md#reported-footfall) describes
the row rules. A row with `footfalled = false` means that one scan reported no footfall
at that time, not that the body is unvisited. Spansh dumps do not carry the
flag, so there is no chunk backfill.

Run `migrate`, grant access, then restart the worker, in that order. The
listener does not need a restart. Restricted writers need SELECT, INSERT, UPDATE
and DELETE on `edda_galaxy.body_footfall`: once the table exists, a worker
without them stops at the next flagged scan or exobiology scan. Repeat the
reader grant for a standalone public reader. An updated worker that starts
before the migration logs one warning and projects footfall as soon as the table exists.

To fill in what was observed before the upgrade, use the sources below. All of
them can run more than once and in any order, and all refuse observations older
than 180 days. The first two cover Scan flags.

**Retained spool.** Run this after the updated worker has started, with the
worker's own global options, such as `--database-volume`:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay-footfall
```

It reads every retained message from the oldest one through the current ACK and
writes only footfall rows. The worker projects everything after the ACK itself,
so that range covers what an earlier worker acknowledged. If the updated worker
started before `migrate`, it handled some scans without the table, and the ACK
trails them by up to 2,000 messages or 10 seconds. In that case, wait until the
ACK passes the newest sequence at the time of the migration. `--from` and
`--through` narrow the range. Every 50,000 messages the command prints the sequence it
has reached, and at the end it prints the range and the number of reports.

It can run beside capture and the worker. It takes no worker or capture lock,
reads the queue in short pages and changes nothing in the spool: not the ACK,
the messages or their recorded outcomes. A row that the worker is writing at
that moment delays it only until that message commits. Footfall rules do not
depend on order, so an interrupted run can simply start again.

Messages without a recorded outcome are replayed too and stay untracked. Run
the replay before `classify-history --apply`, which makes handled messages
eligible for deletion. Until then, retention deletes only messages that a worker
recorded as handled. Those expire after a day, so do not put the replay off.

`worker --replay-from` reaches the same projection, but it needs the running
worker stopped, moves the ACK back and projects every message again.

**Finalized archives.** Import `Journal.Scan` with the regular `download` and
`import` commands. Days that were already imported need a fresh sync root with
the identical scope and the same writer database, because a completed import
checkpoint is not repeated. `fill-gaps` also skips days that have a receipt.

**Stored exobiology scans.** An earlier worker stored species without marking
their bodies. Run this once after the updated worker has started, and after every
`import`, `fill-gaps` or `replay --apply` of an earlier build has ended, with the
worker's own global options. If one of them was still running, run it again
afterward:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay-organic-footfall
```

It reads `edda_galaxy.body_organic`, not the spool, so it also covers messages
that retention has deleted. Each body is marked with the time of its newest scan
of any species, under the same rules as a new message. Besides the footfall
grants, a restricted writer needs SELECT on `body_organic`. The command fails if
either table is missing.

It can run beside the worker, imports and replays: it commits each body by itself
and locks no rows of other tables. One run reads at most 1,000,000 bodies unless
`--limit` says otherwise. It prints the number of `bodies` read, how many footfall
rows it `marked`, the `last` body and whether the run was `complete`. Pass `last`
to `--after` to continue. Starting again from the first body is also safe, and
leaves marked rows untouched.

Marking 10,000 bodies with three species each (30,000 rows) took 1.8 seconds and
30 MB of WAL in a disposable cluster that already held 200,000 footfall rows, and
added 0.5 MB to the table. Repeating it took the same time and wrote almost no WAL.

The table and its indexes take about 220 bytes per row when filled once. Repeat
scans add dead space between vacuums: about 300 bytes per row after a quarter of
the rows were scanned again.

To return to a binary without migration 0065, stop every writer and run:

```sql
BEGIN;
DROP TABLE edda_galaxy.body_footfall;
DELETE FROM edda_galaxy.migration WHERE version = 65;
COMMIT;
```

### Station stock

Migration 0063 adds `edda_galaxy.station_stock`, filled from Live `outfitting/2`,
`outfitting/3` and `shipyard/2` messages. The
[galaxy crate](../edda-galaxy/README.md#modules-and-ships-for-sale) describes the
row rules. The migration creates an empty table and its empty index in one short
transaction. It locks no existing table, so workers and readers keep running. A
store that already has later migrations installs it in the same way.

Run `migrate`, grant access, then start the updated worker or a `replay`, in
that order. The listener does not need a restart. Once the migration is applied,
`migrate` and the tiered schema audits of an older build refuse the store. With
the tiered layout, the API audits every new connection, so update it as well.
Restricted writers need SELECT, INSERT and UPDATE on
`edda_galaxy.station_stock`. Repeat the reader grant for a standalone public
reader.

While the table is missing, nothing counts as handled. The worker logs one
warning and keeps these messages held as `unsupported_schema`, `replay --apply`
of one of the three schemas refuses to start, an archive import stops, and
`fill-gaps` reports the two families as `gap pending migration 0063`.

Earlier workers held these messages as `unsupported_schema`. Project them beside
the running worker; without `--apply` the command only counts them:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay \
  --schema outfitting/2 --schema outfitting/3 --schema shipyard/2 --apply
```

One run selects at most 10,000 messages unless `--limit` says otherwise.
Messages whose station lies in an unknown system stay held. `fill-gaps` treats
`Outfitting` and `Shipyard` as new families, so days that it had filled are
pending again for those two.

A replay of 7,400 of these messages (107 MB, 1,949 stations) took 11 seconds and
179 MB of WAL in a disposable cluster on a local SSD with the default
`gin_pending_list_limit` of 4 MB. `station_stock` grew to 14 MB and its indexes
to 7 MB. `entity` grew by 23 MB, part of which vacuum makes available again.
`evidence` grew by 2 MB, about 400 bytes per receipt, which can be pruned after
30 days once a newer report replaced it. Repeating the replay took 3.5 seconds
and changed no row.

The symbol index sets its own limit of 4 MB. The older commodity index on
`entity` follows the server: with 64 kB there, the same replay wrote 261 MB.

One published day had 33,868 messages for about 4,900 stations. Projecting it
took 16 to 18 MB of WAL and 1.3 to 2.3 seconds per 1,000 messages. Half of them
brought a first or changed list, and they cause most of that: such a list is
indexed in full. A repeated list updates one small row.

A module list averages 500 symbols and 3.3 KB compressed, a ship list 21 symbols
and 0.4 KB. Freshly filled, a station takes 4.5 KB in the table and 1.4 KB in its
indexes, so 300,000 stations take 1.4 GB and 0.4 GB. Changed lists leave dead
rows behind until vacuum runs: after that day, without a vacuum, the space was
12.9 KB per station.

To return to a binary without migration 0063, stop every writer and run:

```sql
BEGIN;
DROP TABLE edda_galaxy.station_stock;
DELETE FROM edda_galaxy.migration WHERE version = 63;
COMMIT;
```

### Carrier materials

Live `fcmaterials_journal/1` and `fcmaterials_capi/1` messages say which on-foot
materials the bartender of a fleet carrier sells and buys, at what price. They
fill `edda_galaxy.station_stock` as well, so they need migration 0063 and its
grants, and no other migration. The
[galaxy crate](../edda-galaxy/README.md#materials-that-fleet-carriers-trade)
describes the row rules.

On a store that has migration 0063, restart the worker with the updated binary,
then replay the held messages. The listener does not need a restart. Without the
table, the worker keeps these messages held as `unsupported_schema`, a replay
of either schema refuses to start, an archive import stops, and `fill-gaps`
reports both families as `gap pending migration 0063`.

Earlier workers held these messages as `unsupported_schema`. Project them beside
the running worker; without `--apply` the command only counts them:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay \
  --schema fcmaterials_journal/1 --schema fcmaterials_capi/1 --apply
```

A message never creates its carrier. While the carrier is unknown, the message
stays held as `deferred_unlocated_or_ambiguous`. The worker does not retry it by
itself: run the same command again once a commodity, docking or other message has
stored the carrier. Lists do not depend on the order of messages, so a replay can
be interrupted and repeated. For `fill-gaps`, both families are new: days that it
had filled are pending again for them.

Three published days had 2,205 messages about 318 carriers. Projecting them took
1.8 MB of WAL and 0.7 seconds per 1,000 messages in an unoptimized build, and
repeating them 0.25 MB and the same time without changing a row. They gave 636
rows. The table and its indexes grew to 2.5 MB without a vacuum, and hold 0.6 MB
when compact, so about 2 KB per carrier.

To remove these lists and keep the others, return the worker to an earlier build
and run:

```sql
DELETE FROM edda_galaxy.station_stock WHERE kind IN ('material_sale', 'material_purchase');
```

The messages that were handled by then are not held anymore, and retention
deletes them.

### Exobiology scans

Migration 0067 adds `edda_galaxy.body_organic`, filled from Live `scanorganic/1`
messages. The [galaxy crate](../edda-galaxy/README.md#reported-species) describes
the row rules. A row means that somebody scanned that species on that body. The
other species of the body can be missing. Each of these messages also marks its
body in [`body_footfall`](#reported-footfall), in the same transaction. The
migration creates an empty table and locks no existing one.

Run `migrate` before any new binary runs, grant access, then start the updated
worker, in that order. The listener does not need a restart. Restricted writers
need SELECT, INSERT and UPDATE on `edda_galaxy.body_organic`, and the grants for
`body_footfall`. If a worker stored species before they marked their bodies, run
[`replay-organic-footfall`](#reported-footfall) once. Repeat the reader grant for
a standalone public reader.

While the table is missing, nothing counts as handled. The worker logs one warning
and keeps these messages held as `unsupported_schema`, `replay --apply` with
`--schema scanorganic/1` refuses to start, an archive import stops, and
`fill-gaps` reports the family as `gap pending migration 0067`.

Earlier workers held these messages as `unsupported_schema`. Project them beside
the running worker; without `--apply` the command only counts them:

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" replay --schema scanorganic/1 --apply
```

The same command projects messages that were held for the missing table. Rows do
not depend on the order of messages, so it can be interrupted and repeated. For
`fill-gaps`, `Journal.ScanOrganic` is a new family: days that it had filled are
pending again for that family.

Two published days had 7,090 messages that gave 2,249 rows. Projecting them into
an empty store took 0.9 seconds and 1.7 MB of WAL per 1,000 messages, most of it
for the system's `entity` and `evidence` rows, and repeating them took 0.2 seconds
and 0.25 MB. Marking the body adds about 0.15 seconds and up to 3.5 MB of WAL per
1,000 messages, measured with three messages for each species, three species for
each body and 200,000 stored footfall rows. Repeats add about 0.17 seconds and
almost no WAL. The table and its index take about 270 bytes per row, so a year at
that rate adds about 110 MB.

To return to a binary without migration 0067, stop every writer and run:

```sql
BEGIN;
DROP TABLE edda_galaxy.body_organic;
DELETE FROM edda_galaxy.migration WHERE version = 67;
COMMIT;
```

## Build galaxy explorer tiles

Migration 0057 adds `edda_galaxy.explorer_generation` and
`edda_galaxy.explorer_tile`. Install it with `"$SYNC" --root "$ROOT" migrate`.
`explorer-tiles build` reads the stored systems, writes one tile generation and
publishes it for the Bun dashboard's explorer feeds. It reads `galaxy.system` if
the typed `galaxy` schema is installed and has systems, and otherwise
`edda_galaxy.entity`. Fill the typed schema with a complete dump before you
build, because a build has only the systems that are in it. The report and each
checkpoint name the table in `source`, and an unfinished build goes on with the
table that it started with. The
[design](design/GALAXY-EXPLORER.md) defines the tile format, the quadtree and
the meaning of "seen". The builder reads the legacy layout only, refuses a
tiered store and needs PostgreSQL 17 or later. Building on a populated store
is an operator step: a merged build changes nothing until someone runs it.
Restricted writer roles need SELECT on `edda_galaxy.entity` and on the tables
of the schema `galaxy`, and SELECT,
INSERT, UPDATE and DELETE on both explorer tables.

Run a bounded sample first. A dry run reads ranges spread evenly across the
heap (64 unless `--limit-ranges` says otherwise), builds their tiles in
memory and writes nothing: no scratch, no tiles, no generation.

```sh
"$SYNC" --root "$ROOT" explorer-tiles build --dry-run --limit-ranges 64
```

It prints the heap size, bytes and rows read, the measured read rate, the
projected rows, systems, out-of-line rows, scan time and scratch bytes, and the
sample's leaf payload per system. A sample's tile counts and aggregate sizes do
not represent a full build, because sampled systems are sparser than the store.
The heap size alone is also available without a sample:

```sh
psql "$DATABASE_URL" -c "SELECT pg_size_pretty(pg_relation_size('galaxy.system'))"
```

Set `DATABASE_URL` to the writer connection and `DATABASE_VOLUME` to the local
mount that stores PostgreSQL data, then build:

```sh
"$SYNC" --root "$ROOT" --database-volume "$DATABASE_VOLUME" \
  explorer-tiles build --delay-ms 25
"$SYNC" --root "$ROOT" explorer-tiles status
```

The build runs these phases and records each in `state.json` in the scratch
directory (`--scratch`, default `$ROOT/explorer-tiles`):

| Phase | Work |
| --- | --- |
| `scan` | Read the source table in block ranges (`--range-blocks`, default 1,024 blocks, 8 MiB) with a TID range scan, one short read-only transaction per range under `--statement-timeout-seconds` (default 20). A range that reaches the timeout is halved, down to one block, before the ordinary retries. Append 23-byte records to one scratch file per level-6 tile (2,048 ly square). The next block number is the cursor. |
| `dedupe` | Sort each partition by address and keep the last read of each address, which is the newest version of its row. Write a level-5 cell summary per partition. |
| `partitions` | Encode and insert each partition's subtree, in batches of up to 256 tiles or 16 MiB, unless an ancestor above level 6 holds at most 4,096 systems. |
| `top` | Encode levels 0–5 from the summaries. A small node becomes a leaf from its partitions' records. |
| `publish` | Mark the generation `ready` with its manifest in one statement. |
| `prune` | Delete every generation except the new one and the newest older ready one, 2,000 tile rows per transaction, then delete the scratch partitions. |

The end of the heap is fixed when the generation starts. A row updated during
the scan can move to a block already passed and be missed until the next
build, or be read twice, which `dedupe` removes. The manifest's `started_at`
bounds freshness. The manifest counts placed systems, rows outside the root
square, rows without numeric coordinates, keys that are not unsigned 64-bit
addresses, and duplicates.

Progress goes to standard error as JSON lines every 15 seconds: scan block,
rows, read rate and estimated time left, then partitions written. The final
report goes to standard output. `explorer-tiles status` prints the scratch
checkpoint and, with a database URL, each stored generation with its status,
times, tile rows, systems and payload bytes.

### Pacing, space and interruption

`--delay-ms` (default 25) pauses after each range and each write batch and
holds no transaction open. `--limit-ranges N` stops after N ranges with the
checkpoint saved, for a bounded first pass. The build checks free space on the
scratch volume before each checkpoint and on `--database-volume` before each
write batch, against `--disk-reserve-bytes` (default 10 GiB). Below the reserve
it stops with `RESOURCE STOP` and keeps its progress.

Send SIGTERM or SIGINT to finish the current range or batch, save the
checkpoint and exit with status 130. Run the same command to resume. A
timeout, deadlock or serialization failure on a range read is retried up to
five times. The builder holds a PostgreSQL advisory lock for the whole run and
a lock file in the scratch directory, so a second builder refuses to start.
It takes no record write lock and no maintenance lease: it reads the source table
and writes only the explorer tables.

Readers see only `ready` generations. The Bun feed serves the newest one and
names it in every tile URL, so a view never mixes generations. While a build
runs, the previous generation stays in service. After a publish, the replaced
generation is kept until the next build publishes, so a page that loaded it
keeps finding its tiles for at least one build. The explorer rereads the
manifest every 30 seconds while it is visible and moves to the new generation.

### Recovery

| Situation | Action |
| --- | --- |
| Interrupted, killed, or stopped at the reserve | Free space if needed, then rerun the same command. Tile inserts are idempotent per tile key. |
| `unfinished explorer generation(s) … exist` | Another scratch directory owns a building generation. Resume from it with `--scratch`, or pass `--restart` to delete that generation's tiles and row. |
| `scratch data was lost` or `not a matching … generation` | The scratch no longer matches the database, for example after a system crash or a `--restart` elsewhere. Pass `--restart`. |
| A bad generation was published | Rerun `build`. The new generation replaces it for readers; the following build prunes it. |
| Tiles must be removed entirely | Delete from `edda_galaxy.explorer_tile` in batches by generation, then the generation rows. The explorer falls back to the coverage snapshot. |

Scratch partition files are not synced one by one. The checkpoint, which is
synced, records their lengths, and every read checks them. A process crash
keeps them. A system crash may lose recent appends; the next run detects the
short file and asks for `--restart`.

### Size and cost

These estimates are for about 47 million live systems on storage that reads
about 70 MB/s sequentially and 8 ms per random read. Tile sizes come from the
ignored `measure_synthetic_pyramid` test in `edda-galaxy`: 16 million synthetic
systems with random addresses gave 18.3 bytes of leaf payload and 6.4 bytes of
aggregate payload per system, about 2,400 systems per leaf, and 27 seconds of
encoding on one core. Real addresses share sector bits, so real leaves should
be no larger.

The scan reads the whole main fork of `edda_galaxy.entity`: every system,
station and body row, and the free space that updates leave behind. A live
system row with one Spansh stamp takes about 500 bytes (two 64-character
hashes in its provenance, its name and coordinates, the tuple header and page
overhead), so 47 million systems are at least about 23 GB of heap. Rows
rewritten by later dumps and EDDN, and EDDN body and station rows, add to it
by an amount only the store can show; the [capacity](#galaxy-wide-capacity)
projection of about 110 GB covers system rows and their indexes for the whole
galaxy. Check the heap size and the dry run's projections before a build.

A value stored out of line (TOAST) costs random reads on top of the sequential
walk. Provenance stays inline: its SHA-256 evidence does not compress and is
never the largest column. System `data` goes out of line for some populated
systems with long faction lists and for systems with long signal lists; in a
synthetic store shaped like the real one, about 7% of populated systems did.
The scan reads each such value once from storage, about two or three random
reads. The dry run reports `projected_out_of_line_rows`.

| Item | Estimate | Basis |
| --- | --- | --- |
| Entity heap read | 23–100 GB | At least 500 bytes per live system row; more with rewritten rows and body and station rows. `pg_relation_size` gives the real figure |
| Scan | 6–24 minutes, plus 1–5 minutes of default pacing | Heap bytes ÷ 70 MB/s; one 25 ms pause per 8 MiB range (3,000–12,000 ranges) |
| Out-of-line rows | About 20 ms each | Two or three 8 ms random reads: 50,000 rows add about 17 minutes |
| Scratch | 1.1 GB, 2.3 GB at peak | 23 bytes per system; the `dedupe` phase holds raw and sorted copies |
| Builder memory | About 100 bytes per system in the largest partition | `dedupe` and `partitions` hold one level-6 partition (2,048 ly square) and its tiles; 5 million systems in one partition need about 0.5 GB |
| Tile rows | About 20,000 leaves and 6,500 aggregates | 2,400 systems per leaf; 0.33 aggregates per leaf |
| Payload per generation | About 1.2 GB | 0.86 GB of leaves and up to 0.3 GB of aggregates, stored out of line in the tile table's TOAST |
| Explorer tables on disk | 2.4 GB steady, 3.6 GB during a build | Current and previous generations, plus the one being built. Pruned rows become free space that autovacuum makes reusable for the next build; the files do not shrink |
| WAL per build | About 1.3–1.5 GB | Payload, TOAST chunk and index entries, and full-page images. Checkpoints recycle it; WAL archiving or a replication slot keeps it until it is archived or consumed |
| Encoding | 1.5 minutes | 27 seconds per 16 million systems |
| Tile writes | 1–2 minutes, plus under 1 minute of pacing | About 2.5 GB of heap and WAL writes; one or more batches per partition |
| Total | 15–45 minutes without other load, plus out-of-line rows | Two to three times longer beside a running import |

`--disk-reserve-bytes` (a top-level option, default 10 GiB) applies to the
scratch volume and to `--database-volume`. Set it to at least the free-space
floor that the import's disk watchdog keeps on the same volume; the build
needs about 4 GB above it on the database volume and 2.3 GB on the scratch
volume.

## Maintenance and validation

The retained galaxy store allows source observation times up to 24 hours ahead
of Edda's UTC clock at the start of each ingest. Entity projection skips patches
strictly beyond that cutoff and preserves the existing source times and tie rules
for accepted patches. Compressed Spansh record reconciliation also skips
out-of-tolerance system, body, station, and independently dated fact subtrees.
The worker's ingest report and the Spansh and archive import checkpoints expose
`skipped_future_patches`, which counts skipped entity patches. The ingest
report and local Spansh and archive import checkpoints also expose
`dropped_older_fields`. It counts rejected record leaves and
projected entity fields whose stored time is strictly newer, including
fields whose values are identical. The same fact
can contribute a rejection in both representations. Equal-time hash ties,
future observations, and read-time overlay decisions do not contribute.
A duplicate entity patch is deduplicated before comparison.
Older checkpoints resume the counter at zero.

All system-scoped fields from one Spansh record share one observation time:
the oldest of the system `date` and all non-null entries in the system-level
`timestamps` object, normalized to UTC. Every non-null key at this level
participates, including `factions`, `powers`, `controllingFaction`,
`controllingPower` and `powerState` when present. Projected system name and
coordinates use that same time. An invalid clock or a minimum more than one
hour older than the system date causes the record to use its date. The ingest
report counts invalid clock entries and systems that exceeded the lag bound.
A system date beyond the future tolerance still excludes the system observation.
Nested observations (bodies, stations, markets, signals, shipyards and
outfitting) keep their own `updateTime`. Body attribute clocks are retained as
source data and excluded from the system clock. In the measured sample,
body attribute clocks older than their body's `updateTime` lagged it by
about one day at the median and up to 4.2 years.
EDDN fields use their message timestamp. The newest observation time wins
for each stored field, so an EDDN faction update between the selected Spansh
clock and the system date wins in either ingest order. Lists of system signals
that share a time are united.

System records written before the oldest-clock rule stamped every
system-scoped field with the system `date`. Replay keeps those stamps because
reconciliation keeps the newer one. Repairing them is out of scope; this
read-only survey finds them.

Save this filter as `overstamps.jq` (written for jq 1.7). For each live record, it takes the stamp of
the stored `timestamps` field, which identifies the Spansh observation those
clocks came from, and applies the rule above with that stamp as the date. It
reports the record when the rule selects an older instant, and lists the fields
that still carry that observation's stamp.

```jq
# Normalize like edda_galaxy::timestamp; null marks an invalid clock.
def utc:
	if type != "string" then null else
		(if test("^\\d{4}-\\d{2}-\\d{2}[Tt ]") then .[0:10] + "T" + .[11:] else . end)
		| [capture("^(?<s>\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2})(\\.(?<f>\\d{1,9}))?(?<z>[Zz]|[+-]\\d{2}:\\d{2})?$")]
		| if length == 0 or (try (.[0].s + "Z" | fromdate | todate) catch null) != .[0].s + "Z" then null else
			.[0]
			| (if .z == null or .z == "Z" or .z == "z" then 0 else
				(.z[0:1] + "1" | tonumber) * ((.z[1:3] | tonumber) * 3600 + (.z[4:6] | tonumber) * 60)
			end) as $offset
			| ((.s + "Z" | fromdate) - $offset | todate) as $at
			| if $at | test("^\\d{4}-") then
				($at | rtrimstr("Z")) + "." + ((.f // "") + "000000000")[0:9] + "Z"
			else null end
		end
	end;
def seconds: (.[0:19] + "Z" | fromdate) + (.[20:29] | tonumber) / 1e9;
def stamp($group; $field): $group.v[$group.x[$field] // 0];

.[$ordinals[]] as $record
| ($record.stamps[""] // empty) as $group
| ($record.system.timestamps | objects) as $clocks
| stamp($group; "timestamps") as $observed
| $observed[0] as $date
| [$clocks[] | select(. != null) | utc] as $times
| select(all($times[]; . != null))
| ([$date] + $times | min) as $expected
| select($expected < $date and ($date | seconds) - ($expected | seconds) <= 3600)
| {
	address: $record.system.id64,
	source: $observed[1],
	stored: $date,
	expected: $expected,
	fields: [
		$record.system | to_entries[]
		| select(.key != "bodies" and .key != "stations")
		| select((.key | IN("signals", "market", "shipyard", "outfitting"))
			and (.value | type == "object") | not)
		| .key
		| select(stamp($group; gsub("~"; "~0") | gsub("/"; "~1")) == $observed)
	]
}
```

The survey pages through referenced chunks in hash order, 50 chunks per
read-only transaction, and passes each chunk's live ordinals to the filter.
Records left behind in fragmented chunks are skipped. Each page is an index
range read on the chunk key plus the `system_record_location(chunk)` index from
migration 0046. The survey reads every referenced payload once, so a
galaxy-wide run transfers about as many bytes as the record chunks occupy.
It writes one JSON line per affected system.

```bash
after=''
while
	rows=$(psql "$DATABASE_URL" -X -A -t -q -F ' ' -v ON_ERROR_STOP=1 -v after="$after" <<'SQL'
BEGIN READ ONLY;
SELECT c.hash, o.ordinals, translate(encode(c.payload, 'base64'), E'\n', '')
FROM (
	SELECT hash FROM edda_galaxy.system_record_chunk
	WHERE refs > 0 AND hash > :'after'
	ORDER BY hash
	LIMIT 50
) AS page
JOIN edda_galaxy.system_record_chunk AS c USING (hash)
CROSS JOIN LATERAL (
	SELECT array_to_json(array_agg(s.ordinal ORDER BY s.ordinal)) AS ordinals
	FROM edda_galaxy.system_record_location AS s
	WHERE s.chunk = c.hash
) AS o
ORDER BY c.hash;
COMMIT;
SQL
	) && [ -n "$rows" ]
do
	while read -r hash ordinals payload; do
		printf '%s' "$payload" | base64 -d | gunzip |
			jq -c --argjson ordinals "$ordinals" -f overstamps.jq
	done <<<"$rows"
	after=${rows##*$'\n'}
	after=${after%% *}
done
```

To check one system, run this query with the same `psql` options and
`-v address=<decimal address>`, then pass its row through the inner loop:

```sql
SELECT c.hash, json_build_array(s.ordinal),
	translate(encode(c.payload, 'base64'), E'\n', '')
FROM edda_galaxy.system_record_location AS s
JOIN edda_galaxy.system_record_chunk AS c ON c.hash = s.chunk
WHERE s.address = :'address';
```

The filter detects only fields that still share the observation of the stored
`timestamps` field. When a later observation replaced `timestamps`, earlier
clocks are gone, so remaining fields from the earlier observation cannot be
checked. Clocks that the filter cannot normalize count as invalid, so it errs
toward not reporting a system. Entity projections are not checked.

To find projected fields already carrying future-dated provenance, run this
read-only query. It resolves each field's revision using the compact dictionary
and its field exceptions.

```sql
SELECT e.world, e.kind, e.key, f.field,
	r.stamp->>0 AS observed_at, r.stamp->>2 AS source
FROM edda_galaxy.entity AS e
CROSS JOIN LATERAL jsonb_object_keys(e.data) AS f(field)
CROSS JOIN LATERAL (
	SELECT (e.provenance->'v')->COALESCE((e.provenance->'x'->>f.field)::int, 0) AS stamp
) AS r
WHERE (r.stamp->>0)::timestamptz > now() + interval '24 hours';
```

The query checks the entity projection. Compressed record stamps are stored
inside the chunks. Existing affected data requires an operator-approved repair.

```sh
"$SYNC" --root "$ROOT" cleanup --limit 1000
"$SYNC" --root "$ROOT" cleanup --limit 1000 --apply
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" purge --before "$CUTOFF_UTC" --limit 1000
# Add --apply only after reviewing the database purge dry run.
cargo test -p edda-galaxy-sync
```

Cleanup deletes only acknowledged queue files, holds the worker lock, defaults
to dry run, and limits deletions (maximum 100,000). It also removes replayability
for deferred/outside records; choose retention before applying. No artifact,
wire rejection or quarantine is automatically discarded. Database purge delegates
to winner-preserving superseded-evidence cleanup, also dry-run by default.

Offline tests cover queue persistence/reopen/locks/quota, malformed/bounded raw
arrays, full nested trees, large compressed JSON, missing checksums, decompression
bombs, raw/bzip2 framing/truncation, box edges, rolling selection, rejection
retention, HTTP resume/validator change/interruption, corruption detection and
publication-before-receipt recovery. HTTP tests use temporary loopback fixtures;
no production database, listener or bulk source is needed.

References: [EDDN developer protocol](https://github.com/EDCD/EDDN/blob/master/docs/Developers.md),
[ZeroMQ SubSocket API](https://docs.rs/zeromq/0.6.0/zeromq/struct.SubSocket.html),
[Spansh dumps](https://spansh.co.uk/dumps),
[EDGalaxyData finalized archives](https://edgalaxydata.space/EDDN/).

## Compressed system record chunks and the storage ceiling

Spansh imports now submit whole raw systems to `ingest_spansh_chunk`. The crate
retains compressed JSON including bodies and nested stations, with a small
system/station query projection and separate EDDN overlay. The importer targets
512 KiB of serialized input, caps batches at 1 MiB and 64 systems, and permits
an exceptional single system up to the crate's record bound. These are input
JSON sizes; compressed output varies. A short final chunk and the 64-system cap
can produce chunks smaller than 256 KiB.

The next selected record that would exceed 1 MiB flushes the preceding chunk
first. Absolute scan ordinals divisible by 1,000 also flush pending selections
and mark progress through excluded records. A parser thread feeds a two-entry
channel. The writer retains up to four batches per outer transaction and stops
adding work after about one second or when a fresh budget sample is due. Budget
audits run outside the transaction. Each chunk runs in its own savepoint and
keeps its original storage and evidence boundaries. The pipeline can hold about
eight batches across the writer, channel and parser, or roughly 128 MiB of
serialized input at eight exceptional 16 MiB single-system chunks. Decoded
values and temporary parser and writer buffers can use additional memory.
EOF flushes a short final chunk after the parser and decompressor validate the
complete stream.

The record write lock serializes record writers until the outer commit.
Entity locks are ordered within each chunk, but the next chunk can acquire a
lower key. EDDN writers can interleave and contend for those keys because they
use independent transactions. Either side can be selected as the deadlock
victim. On PostgreSQL deadlock or serialization failure, the Spansh importer
retries the retained group, and the EDDN worker, archive import, and wire replay
retry the current message. Both paths start a fresh transaction and retry up to
three times with backoff. A slow in-flight chunk or a retry can extend
transaction time. A crash before
commit leaves progress at an earlier committed prefix. A crash after commit
but before checkpoint publication replays the same artifact/scope chunks
through canonical deduplication.

Configure the budget before worker/archive/rolling imports. A first full import
can create the default configuration from its own compressed manifest, with
20 GiB margin and root-only filesystem accounting. Explicit configuration is
required when any retained paths are outside that root. Use a stable `--source-path` for an in-progress full download and include its
parent directory. The file must already exist and must retain its inode and name
after completion; adoption hardlinks it without renaming. Do not point at the PostgreSQL
relation directory: its heap, TOAST and indexes are counted from PostgreSQL.

```sh
# Use the ORIGINAL full pin, never the rolling/archive manifest as the anchor.
"$SYNC" --root "$ROOT" configure-budget --manifest /private/original-pinned-manifest.json \
  --include-path "$PWD/.edda/sources" \
  --source-path "$PWD/.edda/sources/galaxy-20261030.json.gz.part" \
  --margin-bytes 21474836480
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" storage-report
```

Each root defaults to a hard ceiling of **236,990,713,146 bytes**, including the
margin. Existing `storage-budget.json` files without a ceiling setting continue
to use that value. The historical ceiling was twice the 118,495,356,573-byte
source pin. The configured ceiling is independent of the source size. Use
`configure-budget --ceiling-bytes 400000000000` with the full pin and any retained
paths to set a different ceiling on that root. Re-running `configure-budget`
without either mode flag restores the default ceiling. The importer and worker audit
accounted usage at startup and before database mutations at intervals of up to
30 seconds. A failed check stops before advancing the next checkpoint or ack.
The margin covers growth between samples, concurrent capture, in-flight
transactions and WAL.

For a dedicated volume, `--disk-floor-only` removes the overall byte ceiling.
Supply an existing local database volume path and an explicit nonzero reserve.
The root stores both values, and the importer and worker check free space on
both volumes before each batch. For a 50 GiB reserve, run:

```sh
"$SYNC" --root "$ROOT" --database-volume "$DATABASE_VOLUME" --disk-reserve-bytes 53687091200 \
  configure-budget --manifest "$FULL_MANIFEST" --disk-floor-only
```

Restart affected sync invocations after switching modes or changing the
persisted disk floor. For roots bound to an allocation ledger, pass
`galaxy-ledger --sync-root "$ROOT"` alongside the producer's existing inventory
arguments. The binding still enforces ledger freshness, the market budget and
its measured free-space requirements. Admission is cooperative and allows
transient growth between checks.

`preflight` and `storage-report` show the effective `budget_mode` and
`hard_budget_bytes`. The ceiling is `null` in disk-floor-only mode. A disk-floor-only
root without a ledger binding checks free space directly for its storage report.
In ceiling mode, `storage-report` lists ordinary tables in edda_galaxy,
edda_galaxy_v1 and edda_market,
including rebuildable staging, with each table's `pg_relation_size` main
fork, `pg_table_size` (including TOAST and its index and ancillary forks), and
`pg_indexes_size`. Total is **table size plus indexes**; main size is shown for
diagnosis and never added again. Standalone index and TOAST relation rows are
not summed a second time. This includes system records, overlay, evidence and their
indexes, including allocated dead space. Filesystem accounting uses allocated
blocks and deduplicates overlapping paths and hardlinks. On macOS, directory
entries and regular-file allocations are read in batches with `getattrlistbulk`;
unsupported filesystems/attributes use the portable metadata walk. Every audit
still visits every entry, without excluded queue files. Admission checks share
one completed filesystem measurement across processes for up to 30 seconds;
an exclusive audit lock prevents concurrent full walks. Configuration and live
source identity/size are revalidated before reuse. Expired, future-dated or
corrupt samples trigger a fresh walk, and a changed or oversized source fails
closed. The next admission delay subtracts sample age so reuse does not add
another full 30-second interval. PostgreSQL sizes are queried on each check.
The explicit `storage-report` command always walks afresh. Reports
include `measurement_ms`, `postgres_measurement_ms` and
`filesystem_measurement_ms` for direct timing; `filesystem_scan_ms` is the
full walk's duration and `filesystem_sample_age_ms` gives time since that walk
completed. It includes all root
files: artifacts, partials, queue, rejected frames, quarantine sidecars and
staging. Explicit extra paths add external sources, other queues/staging or WAL.
Symlinks are refused; supply their actual directories. Backups also consume
storage and need explicit paths if part of this budget.

The report adds `source_remaining_reserved_bytes`: full pinned length minus the
current source length, once, in addition to allocated blocks (hardlinks remain
deduplicated by device/inode). An oversized, missing, replaced or uncovered
source fails closed. Without an explicit source, the anchor's already complete
artifact is required at its immutable artifact path and must have the exact
pinned length. A downloader independently pinned to that maximum size can finish
using the reserved space even if the worker stops. This reserves download growth;
it does not control or terminate an external curl process.

With both `DATABASE_URL`/`--database-url` and budget configuration, `listen` checks
admission before connecting, then waits 30 seconds between background checks.
Filesystem scans and database access run away from the network reader.
A cooperative yield between frames lets the monitor run while buffered receives
stay ready. A check that times out (120 seconds) or cannot read its inputs is
repeated for up to `storage_retry_seconds`, but not beyond the expiry of a
measured admission. After that, and at once on a refusal, this invocation's
reader stops and `listen` exits nonzero after the processor releases the queue
lock. The processor stops taking new batches on refusal. A write already in
progress can finish. The first interrupt drains the receive queue while budget
checks continue. A second interrupt or an 18-second drain deadline abandons the
remaining backlog and logs its size once the processor can resume. For both
standalone and API-hosted capture, the first SIGINT or SIGTERM requests graceful
shutdown and the second abandons the backlog. Capture records
`capture_stop` after a successful drain. In-flight filesystem calls can delay
shutdown. The shorter deadline leaves 12 seconds of the usual 30 for a write in
progress and the final events.
The filesystem walker checks its deadline between entries/batches and while
waiting for the shared lock. A kernel filesystem call itself cannot be
interrupted, so this is a cooperative deadline rather than a guaranteed process
termination time.
The deadline is operational. The SQLite queue avoids per-message filesystem
metadata scans. Projection and import mutations wait for admission. Capture
checks the quota and reserve for each batch while a background audit runs.
Without both settings capture keeps only its queue quota/free-space guards.
The 20 GiB default margin exceeds the 10 GiB queue cap and provides headroom for
in-flight growth; include external WAL/staging paths explicitly. This remains a
periodic guard, not an absolute storage quota or a final fit measurement.

Cleanup remains explicit: acknowledged deferred/outside records lose replay on
queue cleanup; quarantine is a second durable copy and is not deleted by queue
cleanup. Rejected-wire retry receipts do not delete the original compressed
frames. Neither completed artifacts nor obsolete `.part` files are automatically
evicted. Account for these retained bytes before selecting cleanup policies.

The opt-in PostgreSQL proof uses `edda_test_support::IsolatedPostgres`: a private
socket-only server and generated database, with explicit stop and Drop cleanup
on errors. It never reads `DATABASE_URL` or an arbitrary test database URL.
It exercises scoped multi-chunk import, rollback, lost-checkpoint replay,
worker ack/replay/quarantine, relation accounting, partial-source reservation,
and worker/capture budget refusal including periodic cancellation of an idle
owned reader. No production database or API process is touched.

```sh
cargo test -p edda-galaxy-sync postgres_tests::isolated_worker_and_chunk_import_replay -- --ignored --nocapture
cargo test -p edda-galaxy-sync
cargo fmt --all -- --check
```


## Bootstrap replay order

Discovery and `catch-up` sort **all selected dates together**. Every `Journal.*`
artifact precedes every `Commodity`, `Outfitting` and `Shipyard` artifact,
except `Journal.FCMaterials`: it and `CAPI.FCMaterials` come last, because the
others can store the carriers that they name. Caller-supplied lists are sorted
too; unknown archive filename families are refused. This establishes new system
identities/positions before those are scope filtered. Within each phase dates
and URLs give deterministic ordering. A completed import of any family after the
first phase that has deferred records is replayed on a later invocation,
allowing recovery of older unsafe-order runs after Journals establish locations.
Messages about still-unknown systems and carriers remain deferred; artifact
completion attests traversal, not projection of every record.

After the baseline, the parent stops its own continuous worker, runs the finite
raw queue replay below, then resumes the continuous worker. `--once` captures a finite observed sequence watermark, then opens consecutive
record filenames through it. A directory listing taken during capture may omit
entries; it is never treated as proof of an interior sequence gap. Arrivals above
the watermark remain pending for the next worker. No automatic cleanup runs. Do not apply queue cleanup before baseline
and replay have both completed; quarantine/rejection evidence does not establish
successful projection.

```sh
"$SYNC" --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume worker --once --replay-from 1
# Then the parent resumes its continuous worker using its existing process setup.
```

Array objects, archive JSONL records and decompressed EDDN wire bytes share
`edda_sources::parse_public_json_record`; duplicate decoded keys (including
escaped spellings) are refused before `Value` can collapse them. Unknown fields
and unsigned 64-bit identifiers survive unchanged. The source helper's maximum
record bound applies in addition to CLI/parser transport bounds.

Record chunk maintenance is also exposed as `compact-records --limit 2`.
The old spelling `compact-baseline` still works.
It defaults to a dry run; add `--apply` to repack surviving members of partially
shadowed chunks and remove bounded unreferenced chunks. It preserves every
current system mapping, checks disk/budget admission, and uses the same record
transaction lock as import. Repacked systems project their retained
[station capabilities](#station-capabilities), so an applying role also needs
`SELECT, INSERT, UPDATE` on `edda_galaxy.entity` and `edda_galaxy.evidence`. PostgreSQL may retain freed relation pages for reuse;
this is not an automatic `VACUUM FULL` or a promise of immediate file shrinkage.

## Resumable owned bootstrap supervisor

`scripts/galaxy-bootstrap.py` owns only its projection client and finite sync
commands. It never starts/stops PostgreSQL, the API, or capture, and never starts
or resumes the external baseline downloader. Its private state, stage receipts,
per-command logs, archive plan/missing-family diagnostics and owned worker PID
are under `ROOT/bootstrap/`. Run it from the repository checkout with the exact
current owned worker PID and command, after copying the latest built sync binary
to a dedicated stable executable:

```sh
python3 scripts/galaxy-bootstrap.py \
  --binary .edda/bin/edda-galaxy-sync-bootstrap \
  --config /private/path/bootstrap-config.json
```

The supervisor is for the approved 500 Ly box and its box-specific acceptance
checks. Run galaxy-wide operations with the sync CLI. The private immutable
supervisor config supplies `database_url`, `database_volume`,
`download_pid`, `worker_pid`, `worker_command` (the exact expected command),
`headers` (the external transfer response-header path), `archive_from`,
`archive_until` (until-exclusive finalized UTC dates, at most 31 days),
`reader_token` (path only), and `api_url`. The center is read exclusively from
private `scope.json`; neither real coordinates nor machine PIDs are source-code
defaults. Scope/config digests persist across restarts and changes fail closed.

If accessible, the existing downloader's owner records its **actual** exit code,
original PID, pinned byte length and ETag in `ROOT/download-exit.json`, with keys
`pid`, `exit_code`, `bytes`, `etag`. A failing or mismatched receipt fails closed.
Without that receipt, exact pinned length, a closed downloader, original source
inode and matching final HTTP response headers admit a candidate for adoption.
Its curl exit remains explicitly unknown. The artifact is only marked verified
after hardlink adoption SHA verification and the import's full gzip CRC/EOF and
complete scope-bound checkpoint. No prefix EOF or exact size alone establishes
completion. The configured `.part` path remains in place.

After import it stops only the command-verified owned worker, replays the retained
queue, discovers each selected finalized family/date exactly once, retains a
combined Journal-before-Commodity plan and precise discovery failures, catches
up the configured finite range, and replays the queue again before continuous projection.
Failed or interrupted discovery attempts are reported as partial coverage; they
are not silently retried or promoted to family completeness. Stage failures
remain visible in `bootstrap/state.json`; restart this same script to resume
committed stages. Never run two supervisors for one root.

`maintain --once` now runs one Spansh cycle and exits nonzero on failure, recording
its outcome. Day/week/month URLs default to the published `galaxy_1day.json.gz`,
`galaxy_7days.json.gz`, and `galaxy_1month.json.gz` downloads. Full fallback remains
opt-in. The supervisor first requires one successful overlapping maintenance
cycle, then repeats every six hours (failed cycles retry after an hour).

Only after baseline, catch-up and both replays, hourly maintenance pauses its
owned worker and deletes at most 100,000 acknowledged queue files aged at least
24 hours, then resumes projection even if cleanup failed. `cleanup` itself now
has `--older-than-seconds`, default 86400; metadata failures fail closed and
future timestamps are ineligible. This deliberately retires replayability of
older acknowledged deferred/outside rows; unacknowledged rows, quarantine and
wire rejection evidence are retained. The 10 GiB capture cap and budget guard
remain active: if 24 hours of capture itself exceeds that cap, operator action
is required rather than shortening retention or dropping unprocessed records.
Each hourly pass also dry-runs and applies a bounded 1,000-row winner-preserving
purge older than 30 days, and dry-runs record compaction. It does not
apply compaction without an age-based retirement rule, delete full sources or
archives, remove quarantines, or issue `VACUUM FULL`. Each pass also dry-runs and
retires at most two rolling source artifacts only when their complete import
checkpoints, source file and snapshot end are all older than 30 days and a newer
completed Spansh snapshot exists. Reconcile/download/import locks protect this
retirement. Original full source inodes, partials and incomplete imports are
excluded. A durable `.retired.json` intent records the digest and deliberate
source retirement before unlinking; manifests, SHA receipts and checkpoints stay
intact. Explicit replay of retired source artifacts needs reacquisition of that
original pin and may be impossible once an upstream mutable URL changes.
Admission/retention failures remain visible instead of raising the ceiling.

Use `python3 scripts/test-galaxy-bootstrap.py` for the supervisor's offline
header, process-ownership, bounded-cleanup/finally, durable-resumption, API-acceptance and obsolete-artifact-retention checks.

## Exact Spansh replays

Spansh imports hash each selected raw system record after the scope
decision. An ordered batch can bypass reconciliation when its digests match
committed membership, its input receipt is still present, and its timestamps
are within the current admission cutoff. The writer checks the proof again if
an earlier group may have changed the snapshot. Batches with any changed
records go through the write path in full to preserve evidence and provenance.

The batch proof includes `SPANSH_PROJECTION_VERSION`. Bump it when Spansh
projection (including station capabilities, body signals and body values),
reconciliation, or observation
precedence changes so proofs made under the older rules expire. Use
`--no-skip-replays` on import, reconcile,
maintenance, or shard import to bypass proof lookup and population. Completed
artifact and shard checkpoints still apply. `skipped_identical` is recorded in
the durable file or shard checkpoint. Replay-only groups still commit shard
checkpoints and leased maintenance progress through the writer transaction.

## Compare a dump before importing it

`compare-dump` reports what a local Spansh dump would change, without importing
it. It reads the dump and the database, writes to neither, and needs no sync
root. Every located system is compared, whatever the configured scope.

```sh
"$SYNC" compare-dump --input galaxy_1day.json.gz
"$SYNC" compare-dump --input galaxy_1day.json.gz --every 20 --limit 5000
```

Compare a dump before its import starts. [Hold the import](#hold-an-import) to
keep `maintain` running meanwhile, and use the dump path from its log as
`--input`. The import replaces the state that the
comparison needs, so an imported dump reports only `times_only` systems, and a
dump that is being imported gives a mixture.

The command takes two differences for each system. The dump *reports* a fact
when its record differs from the retained dump record. The fact *changes* when
the merged system that readers see would differ too. Observation times alone,
list order, number formats, and the known spelling and unit differences between
the journal and the dump are not differences.

`changes.fields` counts facts by kind and field, such as `body.rings`.
`known_systems` and `new_systems` sum them by kind.

| Count | Meaning |
| --- | --- |
| `added` | Nothing was known. The import adds the value. |
| `changed` | The import replaces another value. |
| `known` | The same value was already known. |
| `newer` | A newer, different value was already known and stays. |
| `dump_only` | The import changes a field that system reads take from dumps alone, such as `body.axialTilt`. Station outfitting and shipyard lists count here, because live lists have their own table. |
| `removed` | The value is no longer read, for example because its station moved. |
| `indirect` | A read changes although the dump reports nothing new for that fact. |

`changes.systems` counts each compared system once, as `new`, `changed`,
`dump_only`, `covered` (the dump's new facts were all known already) or
`times_only`. `future` counts records dated too far ahead to import, which are
not compared.

A high share of `known` and `newer` facts means that live observations kept up.
`added` and `changed` facts are gaps in what was captured or projected. They can
also be spelling differences that the comparison does not know, so check the
field before treating them as lost messages.

`--workers` (default 2) sets the number of read-only connections. Interrupting
the command prints the counts so far with `"complete": false`.

## Store write timing

Run the explicit `migrate` command against the writer database to install
migration 0045. Then restart the EDDN worker or run the updated importer at a
time you choose. The timing writer starts with those processes. If the table is
missing, it warns once and disables publication for the life of that run.

Each row in `edda_galaxy.write_timing` describes one phase with completed
operations in a UTC minute. The primary key is
`(window_start, process, source_kind, phase)`. Both timestamps are
`timestamptz` and `window_end` is exactly 60 seconds after `window_start`.
`process` is a PID plus a random UUID for the measurement run. `root` is the
canonical sync directory. `source_kind` is `eddn` for live projection or
`import` for Spansh and EDDN archive imports. Readers can aggregate matching
minutes across process identities.

`count` includes successes and errors. `errors` counts failed calls.
`rows` counts successful SQL rows affected or the units specified below.
`total_micros` and `max_micros` include failed calls. `histogram` is a
one-based 32-element bigint array. Bucket 1 contains zero microseconds, buckets
2–31 cover `[2^(i-2), 2^(i-1)-1]` microseconds for bucket `i`, and bucket
32 starts at `2^30` microseconds. Quantiles use the nearest rank from the
bucket counts, reporting the bucket upper bound capped by the observed maximum.
The final bucket uses the observed maximum. All counters and stored percentiles
are nonnegative bigints. Keep the bucket counts when combining samples and
recompute percentiles from their sum.

| Phase | Measured work and row unit |
| --- | --- |
| `decode` | JSON decoding/validation of one record. No rows counted. |
| `apply` | EDDN message preparation and projection, including its transaction. One row unit per non-ignored successful message, including duplicates. |
| `chunk_write` | Spansh chunk write through savepoint release, including inline preparation when needed, projection and maintenance. Row units are system inputs in committed groups. Rolled-back attempts contribute timing without rows. |
| `prepare` | Speculative record preparation, including reader acquisition, fetch, reconciliation, and encoding. Row units are system inputs on success. |
| `spansh_parse` | Completed Spansh scan, including source verification and digesting. Excludes time sending batches to the preparation queue. Row units are systems scanned. |
| `spansh_queue_wait` | Writer time waiting for the next batch to enter the ordered preparation queue. |
| `spansh_digest_lookup` | Read-only batch proof lookup during preparation or revalidation in the writer transaction. One row unit per successful query. |
| `prepare_wait` | Writer time waiting on an ordered preparation job. Checkpoint and group deadlines can split one job into several wait samples. No rows counted. |
| `prepare_hit` | Prepared membership validated under the writer lock. One row unit per chunk. |
| `prepare_lookup` | Read admitted record membership for admitted addresses. Row units are matched addresses. |
| `prepare_payload` | Fetch and decode the payloads shared by a preparation group. Row units are distinct chunks fetched. |
| `prepare_chunks` | Count the distinct stored chunks referenced by each prepared batch. |
| `prepare_reconcile` | Reconcile and encode one batch. Row units are admitted addresses. |
| `prepare_fallback` | Retry a failed prefetch before the write group. Sample count gives fallback attempts. |
| `entity_upsert` | Entity insert or update statement. |
| `entity_lock` | Read of the current entity with a row lock. One row per successful read. |
| `evidence_insert`, `evidence_refs`, `evidence_prune` | Evidence insert, reference update and bounded cleanup statements. |
| `record_chunk` | Insert an encoded system record chunk. |
| `record_location` | Upsert of the chunk and ordinal that hold each system. |
| `record_maintenance` | Repack fragmented record chunks. Row units are chunks repacked. |
| `record_rebuild_partial` | Reconcile addresses whose membership changed, then rebuild the encoded batch using the prepared results for the other addresses. Runs under the record write lock. Row units are addresses refreshed. |
| `record_rebuild_full` | Reconcile and rebuild a prepared batch under the record write lock when every admitted address changed membership. Row units are addresses refreshed. |
| `commit` | Transaction commit or nested savepoint release, and the EDDN worker's synchronous WAL flush before each ACK publication. No rows counted. |
| `checkpoint` | Durable import checkpoint or worker ACK and diagnostic-state writes. No rows counted. |

Hits and rebuild samples count batches per write attempt, including retries.
After a preparation failure the importer skips speculative work for 30 seconds,
backing off to 60 seconds if the next attempt fails. Workers already in flight
can finish. Inline writes and checkpoints continue during the cooldown.

A Spansh import can hold five regular database connections: one writer, up to
two read-only preparation connections, one write-timing publisher, and one
progress reporting connection. Reporting can open a sixth transient connection
for a size probe. Preparation readers use a 1.5-second acquisition deadline,
5-second statement and idle-in-transaction timeouts, and a 6-second client
deadline for preparation after acquisition.

Phases overlap. SQL calls can succeed inside a transaction that later rolls
back, so statement row counts measure work and may exceed net committed rows.
Client-side monotonic wall time includes network and queueing, including server
lock waits, which are not separated. The decode phase excludes input framing and
decompression. The opt-in tiered importer uses a separate storage path.

Windows are handed off as they close, at a measurement or worker idle poll.
Long operations can defer rollover until their next measurement. Empty windows
are omitted, and the open window can be lost on exit. Publication uses a
separate connection and transaction, a 1-second statement timeout and a 2-second
client deadline. Failures reconnect with exponential backoff capped at 10
minutes. Twelve closed windows can queue behind one in flight. Further closed
windows are dropped and counted in the publisher log. Each successful flush
prunes at most 500 rows whose `window_end` is older than seven days.

For server-side timing, the operator may add `pg_stat_statements` to the
existing `shared_preload_libraries` list, schedule a PostgreSQL restart, and
then run `CREATE EXTENSION IF NOT EXISTS pg_stat_statements` in the target
database. Compare changes in calls, execution time, rows and block or WAL
counters over the same interval. [PostgreSQL pg_stat_statements documentation](https://www.postgresql.org/docs/current/pgstatstatements.html)

For a controlled investigation, a PostgreSQL superuser can load
`auto_explain` in a diagnostic session with `LOAD 'auto_explain'` and set a
threshold such as `SET auto_explain.log_min_duration = '250ms'`. To inspect
worker sessions, the operator can arrange for session preload and a threshold
for the selected role and database before opening fresh connections. Keep
`log_analyze` off initially and review overhead and log exposure before
collecting plans. Remove the diagnostic settings when finished.
[PostgreSQL auto_explain documentation](https://www.postgresql.org/docs/current/auto-explain.html)

### Spansh preparation settings

Set these environment variables for retained-store Spansh runs through
`import`, `maintain`, or `import-shards`.

| Variable | Default | Range |
| --- | ---: | ---: |
| `EDDA_SPANSH_PREPARE_WORKERS` | 4 | 1–16 |
| `EDDA_SPANSH_PREPARE_QUEUE` | 4 | 1–32 |
| `EDDA_SPANSH_PREPARE_STATEMENT_TIMEOUT_MS` | 30000 | 1–300000 |
| `EDDA_SPANSH_PREPARE_DEADLINE_MS` | 30000 | 1–300000 |

Queue depth applies independently to the parsed and ordered queues. Increasing
either concurrency setting can increase memory and database I/O. The deadline
includes reader connection acquisition. The writer waits for the first batch
in order. If its prefetch fails, the writer retries preparation once before
opening the write group, with the configured statement timeout and deadline.
If that retry fails, the import exits with its committed checkpoint. A
membership change detected during validation requires reconciliation of the
affected addresses under the advisory lock. SIGINT and SIGTERM interrupt the writer's wait and its
retry within about 100 ms, and cancel outstanding readers, so neither limit
extends the 30-second shutdown deadline.

Memory grows with both settings. Each queued batch holds at most 64 systems
and 1 MiB of serialized input (up to 16 MiB for one exceptional system). A
prepared batch also holds its reconciled records and encoded chunk, and each
reader decodes one stored chunk at a time. With the defaults, expect a few hundred MiB for preparation; at the
maximum settings, plan for several GiB.

The timing feed reports membership lookup, payload fetch and decode, and
reconciliation as `prepare_lookup`, `prepare_payload`, and
`prepare_reconcile`. A reader combines up to four batches already queued and
fetches each distinct chunk once for that group. Payload rows count distinct
chunks in each fetch.
`prepare_chunks` reports the number of distinct chunks per batch.
`prepare_fallback` counts preparation retries. The two `record_rebuild_*`
phases count partial and full stale snapshot rebuilds under the lock.
