# Galaxy sync CLI

`eddington galaxy` separates always-on EDDN capture from PostgreSQL projection,
streaming Spansh imports, archive gap fill, and manual catch-up. Use a dedicated
writer connection URL via `DATABASE_URL`. No command starts the API.

Every root collects the whole galaxy. Dumps, archives and live messages are merged
into one set of tables, the [typed tables](design/GALAXY-STORAGE.md) of the PostgreSQL
schema `galaxy`. The schema `edda_galaxy` holds progress, status, receipts, map
tiles and query performance. Coverage depends on published observations.

```sh
cargo build -p eddington
# In examples EDDINGTON is the built binary, ROOT is a private operational directory.
EDDINGTON=target/debug/eddington
ROOT=.eddington/galaxy-sync
"$EDDINGTON" galaxy --root "$ROOT" init
"$EDDINGTON" galaxy --root "$ROOT" configure-scope --all
"$EDDINGTON" galaxy --root "$ROOT" status
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" migrate
```

`configure-scope --all` writes `{"all":true}` to `scope.json`. Every import needs
that file. A root that was used with a box around a position is refused. Never
commit credentials or downloaded artifacts.

Names, coordinates and bodies of a whole galaxy take about 170 GB. Before a first
load, measure the free space and the reserves on the source and PostgreSQL
volumes, and keep the disk watchdog and the [storage
budget](#storage-budget) active.

## Create or update the schemas

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" migrate
```

`migrate` creates both schemas, or brings them up to date with the installed
program. Run it as the owner of the schemas, after each upgrade and before the new
programs start. It can be repeated. `run-maintain.sh` and `run-import.sh` run it at
every start. Importers, maintenance and workers do not change a schema themselves.

Programs of the installed version can keep running meanwhile, and also start again
afterwards. `migrate` of a version that has 0093 leaves a schema alone that a newer one
has updated. With `--dashboard-login`, it also lets a login
[ask for Spansh dumps](../apps/edd-ui/README.md#who-can-request).

Migration 0085 replaced the migrations of `edda_galaxy` before it. On a database
that has those, `migrate` compares the schema with what 0085 creates, records
version 85 and changes nothing else. Programs from before 0085 then refuse the
database, so update all of them. To go back to such a program, run:

```sql
DELETE FROM edda_galaxy.migration WHERE version = 85;
```

Services from before 0093 run and start as before on a schema that has it. Their
`migrate` refuses it, and `run-maintain.sh` runs that at every start. To go back to
such a version there, run:

```sql
DELETE FROM edda_galaxy.migration WHERE version = 94;
DROP TABLE edda_galaxy.spansh_request;
DELETE FROM edda_galaxy.migration WHERE version = 93;
ALTER TABLE edda_galaxy.migration DROP COLUMN is_breaking;
```

Migration 0094 adds columns and the 30-day dump to the requests. Services from before it
run and start on it. A request for a 30-day dump needs the new worker and the new
API. An earlier worker still lets a request expire after 15 minutes, and what expired never
runs, also not when the new worker starts. The new worker keeps a request for as long as
needed. An earlier dashboard calls that one expired too, so restart both. Before going
back to an earlier API, delete the row that it does not know:

```sql
DELETE FROM edda_galaxy.spansh_request WHERE tier = 'month';
```

Migration 0099 adds the table `edda_galaxy.tile_job`, for
[requested map tiles](#requested-map-tiles). Programs from before it run and start as before.
Each login that may ask for Spansh dumps may then also ask for map tiles. To go back to a
schema without it, stop the maintenance service first, then run:

```sql
DROP TABLE edda_galaxy.tile_job;
DELETE FROM edda_galaxy.migration WHERE version = 99;
```

A database that still has the tables that `galaxy` replaced, such as
`edda_galaxy.entity`, is refused. Revision 71796ebc is the last one that can fill
`galaxy` from them and drop them.

## What is merged

[Galaxy sources](design/GALAXY-SOURCES.md) says what is read from a dump and from
each message.

- Every fact has a time, and the newest one wins, whatever the order in which dumps,
  archives and messages arrive. A fact that a message does not mention stays.
- `maintain` also merges the live messages. No separate `worker` is needed, but
  `worker --once` can still drain the spool while `maintain` is stopped.
- A message of a kind that the tables have no place for is held in the spool.
  `fill-gaps` reports an archive of such messages as pending, without a receipt.
- The archive files a message by its event, whatever its schema. Some programs
  send an event that has a schema of its own, such as `CodexEntry`, as a
  `journal/1` message, which lands in that event's file. An archive import skips
  such a message and counts it as `foreign` in its progress file, as live capture
  holds it.
- A message about a system or station that is not stored yet
  [waits in the tables](design/GALAXY-SOURCES.md#messages-that-come-before-their-place)
  and counts as applied. The spool doesn't keep it, `replay` doesn't select it, and
  an archive with such messages isn't read again.
- A dump that another program has merged, or that has position 0 in
  `galaxy.source_position`, isn't merged again.
- A dump or archive is merged in parts of at most 1,000 records. After an
  interruption it starts with the first record that its checkpoint doesn't count.

## Capture and project independently

Start capture before baseline acquisition. Capture needs an initialized spool.
Projection runs independently as a worker and uses the same spool root.
Choose either standalone capture or capture hosted by the ingest API.

```sh
"$EDDINGTON" galaxy --root "$ROOT" listen --queue-bytes 10737418240 --reserve-bytes 1073741824
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume --disk-reserve-bytes 10737418240 worker
# One finite drain, or replay of the retained messages from a sequence:
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" worker --once
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" worker --once --replay-from 1
# Publish the ACK more or less often (defaults: 2,000 records or 10 seconds):
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" worker \
  --checkpoint-records 500 --checkpoint-seconds 5
```

### Upgrade notes

Upgrade every binary that reads the shared `eddington.toml` before adding
`[edd-ingest-api.eddn]` or `[edd-galaxy-sync]`. Older API binaries reject the
embedded capture table, and older Rust applications reject the Galaxy Sync
section. The same applies to each capture setting added later, such as
`storage_retry_seconds`. The API reads the capture table at startup. Capture is
off by default.
The API handles SIGTERM gracefully even with capture disabled.

### API-hosted capture

Run `eddington galaxy --root "$ROOT" init` to initialize a new spool, then add
the following table to the shared `eddington.toml`.

```toml
[edd-ingest-api.eddn]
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
`worker`. Combined storage ceilings require standalone
capture with the corresponding database budget checks. The API logs capture
failures and attempts to resume capture in the background. Retries start after
one second and double up to five minutes. HTTP requests remain available.
`GET /health` reports `eddn_capture` as `null` when capture is off. When capture
is enabled, its unauthenticated snapshot includes `failed`, `restarts`,
`next_retry_at` and `storage_retrying_since`, the start of a
[storage failure](#storage-failures) that running capture is waiting out. `GET /v1/dashboard/eddn/capture` requires the reader credential
and also includes `last_error`, which can name local paths. The status keeps
the last error across restarts.

The Live capture section of the Bun dashboard's Maintenance page
[judges whether capture is healthy](../apps/edd-ui/README.md#eddn-health) and,
under **Capture on this server**, shows the embedded capture's connection, most
recent frame, buffered bytes, loss indicators, and retry state. Both dashboards use the capture spool for the worker inspector when
`dashboard_sync_dir` is unset. The worker inspector reports acknowledged
observations from the spool.

### Standalone capture

The `listen` command reads `[edd-galaxy-sync.eddn]` from the discovered shared
file. Use `--config PATH` to choose a file explicitly, or `--no-config` to run
with flags and defaults. Explicit `--root` and `listen` flags override the table.
`worker` takes its root from `--root`, which defaults to `.eddington/galaxy-sync`.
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
message that was merged is durable. `worker-state.json`
records the flushed position as `wal_flushed_lsn`. A worker or database crash
can lose or replay up to one window of completed records, including the
threshold record if its checkpoint publication was interrupted; restart replays
from the last ACK, and merging a message again changes nothing. The worker stops on
sequence gaps, payload checksum failures and database failures.
A message whose projection fails is held in the queue and recorded as
`rejected`, so one malformed record cannot permanently block later messages. A
copy with its error goes to SQLite's `quarantine` table unless writing it would
delay capture.

Impossible data is rejected before anything is written, such as coordinates far
outside the galaxy, a body ID that no body can have or an invalid time.

A message whose own data PostgreSQL refuses is rejected too, such as a NUL in a
name: SQLSTATE class 22, class 23 and 54000. Messages are merged up to 1,000 at a
time. If the database refuses one of them, the worker finds it by merging smaller
parts, and the others are merged. Any other database error stops the worker.

A faulty constraint or index refuses good messages in the same way. From the
first refusal on, the ACK waits until the database accepts a message. Messages
that are not merged do not count as accepted. After 100 refusals
without an accepted message the worker stops with `the database refused
100 messages without accepting one`. It has recorded no outcome for that run, and
its messages stay unacknowledged. Their quarantine copies remain. Find out what
refuses them, fix it, then start the worker again. A `--once` drain that ends
during a shorter run records it. The ACK waits for at most 10,000 messages.

An archive import skips records of both kinds. It prints each record number
and error, then the total at the end. The progress file calls this count
`implausible`. After 100 database refusals without an accepted record the
import stops, even across merges. It also stops if integrity constraints
reject every record in a shorter archive. In both cases the file stays
incomplete and the checkpoint stays before the merge where the refusals
began. A retry reads those records again. A short file containing only
malformed input can still finish. Dump imports retain their separate limit
of a fully refused merge of 1,000 records.

Capture discards messages of EDDN's `*/test` schemas on receipt, without a
sequence or a loss event. Messages that no projector consumes are reported as
`unsupported_schema` or `unsupported_event`, and test messages that an earlier
listener stored as `test_message`. `worker-state.json` records the latest checkpointed
outcome. `ack.json` is authoritative and diagnostic state may lag if its write
fails. After each ACK publication the worker also upserts its status and
recent outcomes into the database on its own connection, once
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
| Handled | applied, duplicate, ignored, identity conflict, outside the scope, test | by retention and `cleanup` |
| Held | unsupported schema or event, deferred, rejected | after a successful `replay` or retry, or by `cleanup --discard-held` |
| Untracked | acknowledged without a recorded outcome | never; `replay --include-projected` records outcomes for them |

Unacknowledged messages are never deleted. A missing `outcomes.sqlite` makes
every message untracked, and the worker starts a new one. An unreadable one
stops the worker, so that damage is noticed. Capture continues. To recover:

1. Stop the worker.
2. Move `outcomes.sqlite`, `outcomes.sqlite-wal` and `outcomes.sqlite-shm` aside.
3. Start the worker again, then run `replay --include-projected --apply`. It merges
   the retained messages again, which changes nothing that is stored, and records
   their outcomes.

Held reasons are lost, and a rejected message is recognized only by its copy in
`quarantine`. The worker logs the sequence of each rejected message whose copy
it skipped. Skipped copies are not retried, because the ledger keeps the error
and holds the message; `replay --classification rejected` stores the copy of a
message that is rejected again.

The worker, retention, `cleanup` and `replay` refuse a `queue.sqlite`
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
"$EDDINGTON" galaxy --root "$ROOT" cleanup --older-than-seconds 86400 --limit 100000
# Give up the replay of held messages as well:
"$EDDINGTON" galaxy --root "$ROOT" cleanup --discard-held --limit 100000 --apply
```

`cleanup` can run beside the worker and capture.

A running `worker` (without `--once`) retries deferred messages every ten minutes
while it has nothing else to merge. One run selects at most
1,000 messages and the next one continues after them. Messages whose system or
station stays unknown remain held. A failed run is logged and changes nothing
else. While a `replay --apply` runs, the retry waits for its next turn.

`replay` projects selected acknowledged messages again, and is how held messages
leave the spool. Run it after a release that adds their schema or event. It selects
held messages that match every given filter. `--schema`, `--event` and
`--classification` can be repeated, and `--from` and `--through` bound the
sequences.

```sh
# Count held messages by schema, event and reason; needs no database.
"$EDDINGTON" galaxy --root "$ROOT" replay
# List the error of each rejected message; needs no database.
"$EDDINGTON" galaxy --root "$ROOT" replay --errors
# Project held messages of a schema that this build supports:
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" replay --schema codexentry/1 --apply
# Repeat every Scan still in the spool, after a release that stores more of them:
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" \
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

Older workers rejected [signal lists with conflicting system details](design/GALAXY-SOURCES.md#which-system-a-message-is-about).
To recheck only those event types, preview the selection and inspect the errors
before applying it with the updated binary. Use the preview's `through` value
as `THROUGH` to exclude later arrivals.

```sh
set -- --event FSSSignalDiscovered --event FSSBodySignals --event SAASignalsFound
"$EDDINGTON" galaxy --root "$ROOT" replay --classification rejected "$@"
"$EDDINGTON" galaxy --root "$ROOT" replay --errors --through "$THROUGH" "$@"
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" \
  replay --classification rejected --through "$THROUGH" "$@" --apply
```

A conflict moves to `identity_conflict` under **Handled**. No signal or carrier
location is written. Normal retention can now remove that message. Malformed
messages stay rejected and unsupported messages are outside this selection.

A message that is rejected again stays held with its new error, and the run
continues. If the database refuses messages without accepting one, its errors say
more about the database than about the messages. Such refusals keep their earlier
outcome and are counted as `undecided_refusals`. After 100 of them the run stops
and names the sequence to continue from. Once the cause is fixed, run the command
again. If the messages themselves are faulty, choose a later `--from` to pass
over them. A message refused with the error the ledger already holds does not
count. Only one replay that uses `--apply` can run at a time.

`--include-projected` reads the payload of every acknowledged message in range,
also of messages without a recorded outcome, and records outcomes for those.
Merging a message again changes nothing, unless this version stores more of it.
Without this flag handled messages are never selected.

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
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" retry-rejected
```

Successful retry writes a durable receipt; malformed ones, and those whose data
PostgreSQL refuses, remain for diagnosis.
Earlier versions that only logged a decompression failure cannot recover those
wire bytes; use selected finalized archives/reconciliation to reduce that gap.

## Measure, pin and acquire

```sh
"$EDDINGTON" galaxy --root "$ROOT" preflight --required-bytes 118495356573 --reserve-bytes 10737418240
"$EDDINGTON" galaxy --root "$ROOT" size-sample --input /private/sample-of-complete-systems.jsonl
"$EDDINGTON" galaxy --root "$ROOT" inspect \
  --url https://downloads.spansh.co.uk/galaxy.json.gz --kind full --encoding gzip \
  --coverage-start 1970-01-01T00:00:00Z --coverage-end "$OBSERVED_SNAPSHOT_END" \
  --output /private/baseline-manifest.json
"$EDDINGTON" galaxy --root "$ROOT" download --manifest /private/baseline-manifest.json
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" \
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
"$EDDINGTON" galaxy --root "$ROOT" adopt --manifest /private/original-pinned-manifest.json \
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

Run `"$EDDINGTON" galaxy --root "$ROOT" verify --manifest /private/original-pinned-manifest.json`
to force a complete offline check. The fast path assumes a trusted artifacts
directory and filesystem metadata. It detects ordinary writes, truncation and
replacement at startup. Silent corruption invisible to filesystem metadata is
detected by the EOF or forced check. An EOF failure leaves the import incomplete
and earlier committed batches may already exist.

Preflight measures root free disk, physical memory where available, and optional
current PostgreSQL database size. Sample sizing reports raw bytes, systems,
bodies, stations and largest raw record; it does not extrapolate index/WAL or
claim a full-catalog fit. Measure the actual database expansion including indexes
and WAL during import. **Every merged part checks root free space and the optional
local database volume against
`--disk-reserve-bytes` (default 10 GiB)**. Reserve stops retain durable progress;
limits are never raised automatically. A single DB transaction can consume some
reserve before the next check. For remote PostgreSQL or an omitted separate
volume path, the operator must independently monitor DB data, WAL, tablespaces
and backups; root measurements do not attest another volume's capacity.

The raw array parser is strict and bounded per complete object, validates
framing/depth/JSON, and preserves numeric IDs/body/station trees. Progress counts
scanned records (`ordinal`) and merged ones. Spansh checkpoints publish
committed progress at most once per second, at a transaction boundary.
Completion, an operator interrupt, or an error also publishes any remaining
committed progress.
Restarts rehash and decompress from the beginning, skip acknowledged ordinals,
and replay the uncheckpointed suffix. Gzip/bzip2 truncation and decoder errors
fail the artifact. Coverage advances only after successful traversal.

The messages of an archive are merged up to 1,000 at a time. The final complete
checkpoint is written only after full parser/decompressor EOF and checksum
validation. A crash or malformed/truncated stream leaves a resumable checkpoint
behind the committed tail; merging that tail again changes nothing.

A first load of a complete dump into empty tables is much faster with
`eddington galaxy-store load`. See [galaxy import
operations](../ops/galaxy-import/README.md#load-a-complete-dump-into-empty-tables).

## Run a full mirror from an empty database

Enable this only on a host intended to download and maintain the whole galaxy.
Supply a dedicated empty PostgreSQL database, a login that can create schemas,
a persistent writable state directory and the local filesystem that holds
PostgreSQL. Mount both volumes before startup. Set `DATABASE_URL` through the
service environment. For a manual run from the workspace, use

```sh
cargo run --release -- galaxy --root "$ROOT" --database-volume "$VOLUME" full-sync
```

Use the same arguments with the installed `eddington` executable under a
service manager. The foreground command requires no terminal and needs no
separate listener or migration command. It owns capture, initial load, finishing,
live replay and rolling maintenance. Only `full-sync` opts into this first load.
The default root is the usual galaxy sync directory. Provide an explicit root
to keep it separate from other deployments. `--database-volume` must be a
path on the actual database filesystem, accessible to the service user. No
permission to inspect PostgreSQL's data directory is needed.

Before enabling, size the host for the indexed store, WAL, index build scratch
space, queued events and rolling downloads. The first load streams one gzip
snapshot without staging it. The 50 GiB default free-space floor is checked at
batch and maintenance boundaries. An individual operation can use additional
space between checks. Put `--disk-reserve-bytes` before `full-sync` to change
the floor. The default listener queue can hold 10 GiB. Watch queue growth during
a long load.

1. Capture starts first. The supervisor waits for its EDDN subscription, pins
   the dump's strong validator and size, and binds a fresh database to this root
   and source. It checks each record before handing it to the fast loader.
   A batch ends at 5,000 systems or after the record that takes it to 16 MiB,
   whichever comes first. Each transaction stores a digest alongside its rows.
   On restart, every skipped batch must match its original digest. A mismatch
   requires investigation and a fresh store if the input cannot be recovered.
2. Logs report committed batches, then index, valuation and vacuum progress.
   An invalid record, damaged gzip or changed snapshot stops startup. A verified
   receipt in the database and state directory allows finishing without another
   download. Keep both together. Do not move progress files between roots.
3. After the typed read-back check, the observed baseline anchors the chain.
   The existing maintenance loop applies live messages and rolling dumps.
   Inspect `galaxy --root "$ROOT" status` and `status --spansh-coverage`.
   A full snapshot can predate the start of capture. A subsequent rolling dump
   must cover that interval before it can be considered reconciled.

While running, the downloader retries a dropped connection at the next compressed
byte. It requires the same strong validator and exact HTTP range. Repeated
failures without progress stop the command. Restart with the same command after
interruption. After a process restart, an incomplete download starts
at byte zero, verifies the pinned input and skips committed batches. Never
substitute another snapshot for the pin. If the source changed, preserve the
database and queue until the original input can be recovered or a fresh rebuild
has been arranged. A completed mirror resumes normal maintenance without
fetching the full snapshot. Once the queue is open, a finished mirror can
resume maintenance while EDDN reconnects. A first load waits for a live
subscription. On shutdown the listener drains accepted messages before exit.
A pre-existing manual load needs the handoff below.

## Hand off an existing full stdin load

Use `galaxy handoff` only for a full, unsampled `galaxy-store load` against a
fresh database. Keep the original listener running. Its initialized, galaxy-wide
root must contain the pinned full gzip manifest as `baseline-manifest.json`.
Use the metadata pinned for the actual download. A newer budget anchor or
fresh inspection of a rotating URL cannot identify an older download.
Use the same database owner and local PostgreSQL volume throughout.

**Check the original pipeline first.** Verify the strong ETag, compressed length,
gzip integrity and successful exit of every stage. Check the final `Loaded` line.
For an uninterrupted run, use its `batches` count and require `skipped: 0` and
`rejected: 0`. For a resumed run, add skipped batches only if every run used
the identical source, with no rejects and no failed upstream pipe. A broken
producer can leave a short batch committed under its usual number. A later
clean run then skips the missing tail. If that could have happened, keep the
original database for investigation and reload into a fresh one. A sequence of committed batches cannot
prove EOF or source identity. If any of that evidence is missing, stop before
building indexes. An indexed store can no longer resume stdin loading.

With `DATABASE_URL` set and `BATCHES` equal to that verified total, run

```sh
cargo run --release -- galaxy --root "$ROOT" --database-volume "$VOLUME" \
  handoff --verified-batches "$BATCHES" --once
```

The command pins the operator's assertion in the root and database, verifies
batch continuity, runs the finish step, measures the newest stored system time
at or before publication, and anchors the existing maintenance chain. It checks for
50 GiB free by default on the spool and database volumes before setup and
publication, and on the database volume between large finishing steps. A
single step can cross the floor. A restarted listener inherits the budget
once it has been saved for publication. Set
`--disk-reserve-bytes` before `handoff` to choose another floor. An existing
conflicting storage budget stops the handoff.

`--once` drains the queue and requests one rolling maintenance cycle. Omit it
to stay in the foreground and keep both running. A successful baseline can
still have a gap until a newer rolling snapshot overlaps the start of capture.
Check `galaxy --root "$ROOT" status --spansh-coverage` and the listener's
capture log. Add `--fill-gaps` to
[fill recorded capture gaps](#fill-gaps-during-maintenance) as well. After
interruption, wait for the old `edd-spansh-maintain`
session to disappear from `pg_stat_activity` and repeat the same command
with the same build. Keep the pin, manifest,
queue and database together. Once handed off, ordinary `galaxy maintain` also
works with this root. Run only one maintenance process.

## PostgreSQL import progress and coverage

Run `migrate` before the import, with the initialized sync root and the target
writer connection. Import, reconcile, maintain and catch-up do not change the
schemas at startup.

```sh
"$EDDINGTON" galaxy --root "$ROOT" migrate
"$EDDINGTON" galaxy --root "$ROOT" --database-volume-path /actual/local/postgres/volume \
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
  `EDDINGTON_GALAXY_DATABASE_VOLUME_PATH`). The existing `--database-volume` also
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
"$EDDINGTON" galaxy import-progress prune
"$EDDINGTON" galaxy import-progress prune --apply
```

Coverage counts use JSON numbers. Population sums use decimal strings. Import
snapshots have schema 2, and older ones schema 1. Their
sparse 256 × 256 galaxy grid covers X −45,000 to +45,000 and Z −25,000 to
+70,000 ly with a square cell size of exactly 95,000 ÷ 256 = 371.09375 ly.
Outlying coordinates are clamped to the nearest bin along each axis. Height
uses 400 bins of 25 ly from −5,000 to +5,000 ly, clamping outliers into the edge
bins. Optional `coverage_detail` (`--coverage-detail X Z HALF_EXTENT_LY`)
selects a 10 ly detail grid with a positive half extent up to 500 ly. Without
it the detail grid is NULL.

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
`observed_at` still records each publication. The missing Spansh clock sentinel
counts as unknown.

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

`explorer-tiles build` stores the snapshot of the whole store, because it has read
every system anyway. Nothing else counts them. The snapshot is written in the
transaction that publishes the tiles, and the latest three are kept. Its
`observed_at` is the time at which the build began to read. See
[Build galaxy explorer tiles](#build-galaxy-explorer-tiles).

A store snapshot has schema 3:

| Field | Content |
| --- | --- |
| `systems`, `populated`, `population_unknown` | Systems on the map, those with people, and those whose population nobody has reported |
| `people` | Sum of the known populations, as a decimal string |
| `galaxy_grid` | `[x, z, systems, populated, ages]` for each occupied 512 ly cell. The cells are those of the level-2 tiles, cropped to the occupied area |
| `age_reference`, `age_months`, `age_edges` | The midnight and the calendar-month edges of the 13 age buckets, the same as in the tiles. The last bucket has unknown ages |
| `landmarks` | Positions of eight known systems. If several systems have the name, the one with the most people |
| `evidence` | `EDDN live` and `EDDN archives` with their first and last times, and `eddn_days` with observations per UTC day until `days_until` |
| `spansh_coverage` | The chain of the sync root given by `--root`, if it has one |

Single observations are not kept, so the evidence of live capture is copied from
the previous store snapshot. Later capture is in the worker's status. The span of
the archives grows with the receipts of filled gaps.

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
Timestamps later than the artifact's publication time are upstream errors and
are ignored, so one future-dated record cannot hide a short data window. A
generation with no usable observation, such as an empty dump, is recorded as
complete but does not extend coverage. Older
timestamps are common in rolling dumps, and the measured interval describes
visible observations, not a complete record of upstream modification times.
Abutting windows and gaps of up to 15 minutes count as continuous. A scheduled
cutoff within that tolerance of the covered end is already current for selection.

A complete full dump covers everything before the earlier of its cutoff and its newest
observation. It is the chain's `anchor`. With one, everything before `covered_until` is
covered except `gaps`, whatever `baseline_status` says: that is `anchored` only while no gap
comes after the full dump. `continuous_since` is then only the start of the dated windows,
and `gaps` has none from before the end of the full dump.

The chain is written atomically to `typed-coverage.json` in the sync root.
Use `status --spansh-coverage` to report the interval, gaps, baseline status,
and nominal and observed ends by tier. `nominal_covered_until` is the end
computed from nominal cutoffs alone; when it is later than
`chain.covered_until`, observed data moved the end back. Maintenance results
also record the
selected generation's cutoff shortfall in seconds. Run `explorer-tiles build`
with the same `--root` to include the chain in the dashboard's store
snapshot. Maintenance selection continues to use the local chain.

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
an available bridging generation refuses re-bootstrap. Binaries that predate `accepted_gaps` read only
the first accepted gap.

To recover with a full snapshot, run an explicit full import in the affected
root or run `maintain --allow-full --once` there. The full snapshot can anchor
the newest chain, and older coverage history remains visible.

For a concurrent full import, use a separate root. The per-root import locks allow
both processes to proceed, and the database serializes their merges. Each root has its own filesystem budget accounting, so account for
the other root's disk footprint when setting shared capacity limits.

`maintain` is a foreground supervisor for Spansh:

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume maintain \
  --day-url "$SPANSH_DAY_URL" --week-url "$SPANSH_WEEK_URL" --month-url "$SPANSH_MONTH_URL" \
  --interval-seconds 21600
```

Supply rolling URLs from the current Spansh downloads listing. Full URL defaults
to `https://downloads.spansh.co.uk/galaxy.json.gz`. A full baseline/fallback is
refused unless `--allow-full` is explicitly supplied. Failed cycles record
partial coverage and retry on the next interval (minimum one hour); previous
coverage is retained. `maintenance.json` records the local outcome.

#### Requested dumps

An administrator can [ask for a dump](../apps/edd-ui/README.md#manual-spansh-requests)
between the scheduled checks. The worker looks for requests every five seconds and runs
them in order. A requested dump can lie wholly inside the coverage. Its import adds what
is missing, replaces no newer fact, and never moves the end of coverage back. The next
scheduled check stays when it was. If it falls due during a request, it runs right after.

A worker that stops puts its request back in the queue. The next one continues from the
import checkpoint. After three starts the request ends as interrupted.

A request does not start while a month is pinned, and is refused if its dump starts after
the end of coverage. The status row lists the latest known dump of each length under
`dumps` in `chain_state`, from `ROOT/spansh-dumps.json`. `queues_requests` beside it tells
the dashboard that the worker keeps the queue.

#### Requested map tiles

An administrator can [build, publish and undo the map's tiles](../apps/edd-ui/README.md#map-tiles)
from the dashboard. `maintain` looks for such requests every five seconds, unless it runs with
`--once`. It uses the builder and the checkpoint of
[`explorer-tiles`](#build-galaxy-explorer-tiles) in `ROOT/explorer-tiles`, so the command
line can go on with its build, and the other way around. One of the two waits or refuses
while the other builds.

Only one heavy job runs at a time:

- A check for dumps, an import and archive recovery go before a build. When one is due, the
  build stops at its next checkpoint, usually within seconds, and goes on afterwards. A
  build of many hours therefore never holds up the schedule.
- A build waits until the running import or recovery has ended, while an
  [import hold](#hold-an-import) is in force, and while the command line imports,
  downloads or recovers in the same root.
- Publishing, discarding and removing an old map take minutes, and are not stopped for an import that falls due.
- Live messages are merged all the while. A build rests after each read for half the time that
  the read took, and for at least 50 ms. The estimate of its time counts that.

Each new build first reads a sample, and does not start if its files and tiles would not fit
above `--disk-reserve-bytes`. `maintain` needs `--database-volume` for that. The service must
be able to write to its root. If its login does not own the schema, it needs `SELECT` and
`UPDATE` on `edda_galaxy.tile_job` and the [rights of a builder](#build-galaxy-explorer-tiles).

A stop of the service saves a checkpoint, and the next start goes on. If the service ended
three times in the middle, or a build failed three times, it is given up and waits for an
administrator. A lack of memory can cause that, so the page compares the estimate with the
memory that is available on the server (`MemAvailable` and the limits of the control groups on
Linux). If the cleanup after a publication fails three times, the new map stays live, and the
service tries again after six hours or when an administrator asks.

An automatic build starts when the map, the last build or the last discarded one is as old as
the setting says, and when no unfinished build is in the way. It publishes only what it began
itself, and only while the setting is on.

#### Status and signals

The CLI and opt-in API maintenance share a lease and a status row in PostgreSQL. The lease identifies the host that owns the local
files. Completed generations supply validators for conditional HEAD requests.
An HTTP 304 leaves the existing generation in place without downloading it.
See the [API settings](../ops/galaxy-import/README.md#maintenance-in-the-api).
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
exits with status 143. `download`, `verify` and `adopt` also stop
between reads on either signal and exit 130 without publishing a receipt. A second signal during the shutdown deadline is ignored. Archive
catch-up exits with status 130 when a signal leaves an archive pending. A completed list publishes its final state before exiting
with status 0. Capture remains independent.

By default, `maintain` retains one completed source artifact per rolling tier
for verification. Set `--retain-completed-per-tier N` (at least 1) to keep
more. The newest completed generation of each tier is always kept. Maintenance
keeps manifests, download receipts, import checkpoints, and chain records. It
retires older rolling bytes once this root records a complete checkpoint and
chain entry for the artifact or marks a month bootstrap superseded. It also
removes superseded partial downloads and their durable offsets when a probe
reports a different ETag for the same rolling URL. A finished download goes then too, with
its receipt, if its import never began, for example for lack of space. It stays while it is
pinned or an [import hold](#hold-an-import) is in force. Full dumps and inputs referenced by unreadable checkpoints remain protected.
Incomplete checkpoints protect their inputs, with two exceptions in the same scope: a
completed bootstrap supersedes that month, and a later completed dump of the same tier
and URL supersedes a partial import, unless it is pinned. When another process holds the
root's download, import, or verification lock, retirement waits for a later
cycle. Retirement decisions depend only on durable state, so a rerun after a
crash completes any remaining removals. Each cycle lists its retirements in
`maintenance.json`. To verify retired bytes again, restore the original
generation matching its pinned manifest and receipt.

### Hold an import

`import-hold` delays the next import without stopping `maintain`:

```sh
"$EDDINGTON" galaxy --root "$ROOT" import-hold set --hours 8 --reason "Back up the database first"
"$EDDINGTON" galaxy --root "$ROOT" import-hold show
"$EDDINGTON" galaxy --root "$ROOT" import-hold release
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

### Manual check (needs real data)

On completed 1day, 7days, and 1month generations, compare `nominal_cutoff`,
`observed_data_cutoff`, and `effective_cutoff` in `status --spansh-coverage`.
Check the month `window_start` against the completed import receipt.

## Fill capture gaps from finalized archives

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" fill-gaps --max-days 7
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" status
```

Run `fill-gaps` in the capture root that contains `capture-events.jsonl`.
Use a configured projection scope and storage budget. Maintenance can also
[do this by itself](#fill-gaps-during-maintenance).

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
Outfitting, Outfitting3 and Shipyard files, and those before `CAPI.FCMaterials` and
`Journal.FCMaterials`, which only name a carrier that the others can store. A
missing `Journal.CarrierJump`, `Journal.Docked`, `Journal.FSDJump`, or
`Journal.Location` archive holds back those six families for that day. Other
missing Journal families stay pending while they can proceed.
Docking files import after the same day's `Journal.Docked` file. Their messages
for stations that are still unknown are not retried once the file has a receipt.

Each processed day/family file has a PostgreSQL receipt keyed by scope. Later
runs skip its metadata check and ignore republications with a new ETag. The
download is deleted after the receipt commits. The gap cache retains at most
one interrupted download for reuse. The projector preserves the newest
observation timestamp. `deferred_archives` in the
fill report counts deferred observations of those six families by day and
family. Those files receive receipts after processing, so later runs do not
retry them. To replay one after other data stores its systems or carriers,
delete the row of that day and family from
`edda_galaxy.archive_receipt` and run `fill-gaps` again.

The archive files `outfitting/2` messages in `Outfitting-<day>.jsonl.bz2` and
`outfitting/3` messages in `Outfitting3-<day>.jsonl.bz2`. Each file is its own
family with its own receipt, and imports only the messages of its schema.
`status` lists the families that a day misses. Without the receipt ledger,
`status` reports every family of a finalized day as `receipt status
unavailable`, and `fill-gaps` stops until `migrate` creates the ledger.

#### Upgrade notes

Previously, `fill-gaps` and `discover-archives` missed `Outfitting3` files.
Only `fill-gaps`
writes archive receipts, and it could mark a day filled without these files.
After the upgrade, those days are pending for `Outfitting3` only. The next
`fill-gaps` imports available files and keeps the other receipts. A missing
file stays pending and is checked again on later runs. A message in the
wrong family's file is counted as `foreign` and skipped.

A `catch-up` list made by an earlier
`discover-archives` has no `Outfitting3` files. To read them, run
`discover-archives --families Outfitting3` for the same range, add its files to
that list and run `catch-up` again with the same range. A pinned range accepts
added files.

### Fill gaps during maintenance

Add `--fill-gaps` once to the command that keeps running:

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$VOLUME" maintain --fill-gaps
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$VOLUME" \
  handoff --verified-batches "$BATCHES" --fill-gaps
```

`full-sync --fill-gaps` does the same. Set `fill_gaps = true` for
[maintenance in the API](../ops/galaxy-import/README.md#maintenance-in-the-api)
and `MAINTAIN_FILL_GAPS=1` for `run-maintain.sh`. It is off by default, and
maintenance then never contacts the archive. The root must be the one that the
listener captures into, since the gaps come from its `capture-events.jsonl`.

After each dump cycle, also a failed one, maintenance runs one pass with the
rules of `fill-gaps`:

- It imports the available files of at most one finalized UTC day, starting with
  the oldest. The next pass goes on with the day after it, and with the oldest
  one again after the last. Days without a file to import are passed over. A
  longer outage takes one pass per day, so raise the pace with a shorter
  `--interval-seconds` or run `fill-gaps` by hand.
- Even a gap of a minute costs the whole day: every projected file of that UTC
  day without a receipt is downloaded and read, since the archive has no smaller
  unit. Gaps are widened by three minutes, so one close to midnight costs two
  days.
- It asks the archive for metadata of files without a receipt only. With no
  finalized gap or nothing left to fill, it sends no request. A file that was
  never published stays pending, and each pass that gets to its day asks for it
  again.
- A failed request, download or import ends the pass. Files that are done keep
  their receipts. The day gives way to the later ones, however often it fails,
  and is tried again when its turn comes round. A partial download goes on only
  if no other file was downloaded in between.
- A signal, a lost lease, an import hold, a storage limit or a lost connection to
  the archive or the database does not cost a day its turn.
- Live messages are merged meanwhile. The next dump cycle starts one interval
  after the pass ends.
- The lease, the disk reserve and the storage budget apply as they do to dumps.
  An [import hold](#hold-an-import) keeps a pass from starting and stops a
  running one before its next import. The pass does not wait for the hold to
  end. A signal stops it as it stops a dump. A restart, like each run with
  `--once`, begins with the oldest day that misses a receipt.
- Only one pass or `fill-gaps` runs at a time for a root and scope. The other
  fails, and maintenance tries again in its next cycle.

`archive_recovery` in `maintenance.json`, which `status` also prints, tells what
the last pass did: `completed_artifacts`, the files that it could not get in
`pending_archives`, every day with a gap and families without a receipt in
`pending_days`, the `import_hold` that stopped it, and `error`. `failed_days`
has the last error of each day that failed and was not filled since, also after a
pass that filled another day. The status row shows `error`, or else the first of
`failed_days`, as `archive recovery: ...`, and the tier `archive` while a file is
read. With `--once`, the command also fails on an error of its pass.

The archive has gaps of its own, and a file has only the messages that its
listener received. A filled day therefore does not prove that every missed
message was recovered.

### Logs of an earlier listener

The listener records durable receipt events. Gap planning starts at
the first `capture_receipt` and ignores earlier events in legacy logs. A log
with no receipt history yields an empty gap plan.

## One-time finalized archive catch-up

```sh
"$EDDINGTON" galaxy --root "$ROOT" discover-archives --from "$START_DATE" --until "$EXCLUSIVE_END_DATE" \
  --output /private/finalized-archive-list.json
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" catch-up \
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
September 2022. All selected families are merged in the same way as live data. Capture must already own the capture lock. The explicit finite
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

## Build galaxy explorer tiles

`explorer-tiles build` reads `galaxy.system`, writes one tile generation and
publishes it for the Bun dashboard's explorer and density map, together with the
[coverage snapshot](#postgresql-import-progress-and-coverage) of the same systems.
Load a complete dump before you build, because a build has only the systems that
are stored. The
[design](design/GALAXY-EXPLORER.md) defines the tile format, the quadtree and
the meaning of "seen". Building on a populated store
is an operator step: a merged build changes nothing until someone runs it.
Restricted writer roles need SELECT on the tables of the schema `galaxy` and on
`edda_galaxy.archive_receipt`, SELECT, INSERT, UPDATE and DELETE on
`edda_galaxy.explorer_generation` and `edda_galaxy.explorer_tile`, and SELECT, INSERT and DELETE on `edda_galaxy.coverage_snapshot`.

Run a bounded sample first. A dry run reads ranges spread evenly across the
heap (64 unless `--limit-ranges` says otherwise), builds their tiles in
memory and writes nothing: no scratch, no tiles, no generation.

```sh
"$EDDINGTON" galaxy --root "$ROOT" explorer-tiles build --format 3 --dry-run --limit-ranges 64
```

The map's [stars without a scan](EXPLORATION-POTENTIAL.md) need tiles of format 3, and
a volume in 3D needs at least format 2. Name `--format 3` in every build: without it, the
build makes format 1. A build of a lower format than the active one is refused before it reads
anything, unless `--allow-lower-format` says that the map may lose what the higher format has.
[Build and publish by format](plans/EXPLORER-HEIGHT-BUILD.md) has the steps, the time and the space.
The page [Map tiles](../apps/edd-ui/README.md#map-tiles) does the same with buttons, always in format 3.

It prints the heap size, bytes and rows read, the measured read rate, the
projected rows, systems, scan time and scratch bytes, and the
sample's leaf payload per system. A sample's tile counts and aggregate sizes do
not represent a full build, because sampled systems are sparser than the store.
The heap size alone is also available without a sample:

```sh
psql "$DATABASE_URL" -c "SELECT pg_size_pretty(pg_relation_size('galaxy.system'))"
```

Set `DATABASE_URL` to the writer connection and `DATABASE_VOLUME` to the local
mount that stores PostgreSQL data, then build:

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATABASE_VOLUME" \
  explorer-tiles build --format 3
"$EDDINGTON" galaxy --root "$ROOT" explorer-tiles status
```

Formats 2 and 3 stop before they are published. The report then has the format, how the build
looked for scans, and how many systems have none, with a warning if that is none or all of them.
Check it, and run the command that the build prints, which publishes the generation.

The build runs these phases and records each in `state.json` in the scratch
directory (`--scratch`, default `$ROOT/explorer-tiles`):

| Phase | Work |
| --- | --- |
| `scan` | Read the table in block ranges (`--range-blocks`, default 128 blocks, 1 MiB, if the build looks up bodies for format 3, and 1,024 otherwise) with a TID range scan, one short read-only transaction per range under `--statement-timeout-seconds` (default 20). A range that reaches the timeout is halved, down to one block, before the ordinary retries. The ranges after it keep the reduced size, also after a resume, and it doubles after 64 quick reads in a row. Append 23-byte records to one scratch file per level-6 tile (2,048 ly square). The next block number is the cursor. |
| `dedupe` | Sort each partition by address and keep the last read of each address, which is the newest version of its row. Write a level-5 cell summary per partition. |
| `partitions` | Encode and insert each partition's subtree, in batches of up to 256 tiles or 16 MiB, unless an ancestor above level 6 holds at most 4,096 systems. |
| `top` | Encode levels 0–5 from the summaries. A small node becomes a leaf from its partitions' records. |
| `publish` | Sum the population and find the landmarks, then mark the generation `ready` with its manifest and store the coverage snapshot in one transaction. |
| `prune` | Of each format, delete all but the two newest active generations and the newest withdrawn one, 2,000 tile rows per transaction, then delete the scratch partitions. |

The end of the heap is fixed when the generation starts. A row updated during
the scan can move to a block already passed and be missed until the next
build, or be read twice, which `dedupe` removes. The manifest's `started_at`
bounds freshness. The manifest counts placed systems, rows outside the root
square and duplicates.

Progress goes to standard error as JSON lines every 15 seconds: scan block,
rows, read rate and estimated time left, then partitions written. The final
report goes to standard output. `explorer-tiles status` prints the scratch
checkpoint and, with a database URL, each stored generation with its status,
times, tile rows, systems and payload bytes.

### Pacing, space and interruption

The build rests after each range for a share of the time that the read took
(`--rest-percent`, default 50), so that searches get longer breaks when the disk is slow.
`--delay-ms` (default 25) is the least rest after a range, and the pause after each write
batch. No transaction is open meanwhile. `--limit-ranges N` stops after N ranges with the
checkpoint saved, for a bounded first pass. The build checks free space on the
scratch volume before each checkpoint and on `--database-volume` before each
write batch, against `--disk-reserve-bytes` (default 10 GiB). Below the reserve
it stops with `RESOURCE STOP` and keeps its progress.

Send SIGTERM or SIGINT to finish the current range or batch, save the
checkpoint and exit with status 130. Run the same command to resume. A
timeout, deadlock or serialization failure on a range read is retried up to
five times. The builder holds a PostgreSQL advisory lock for the whole run and
a lock file in the scratch directory, so a second builder refuses to start.
It takes no maintenance lease: it reads the galaxy
and writes only the explorer tables and the coverage snapshot.

Readers see only `ready` generations. The Bun feed serves the newest one and
names it in every tile URL, so a view never mixes generations. While a build
runs, the previous generation stays in service. After a publish, the replaced
generation is kept until the next build publishes, so a page that loaded it
keeps finding its tiles for at least one build. The explorer rereads the
manifest every 30 seconds while it is visible and moves to the new generation.

### Remove old generations

A build removes old generations of its own accord only as in `prune` above. Two of each format
stay, so after a change of the format the old ones stay for good. `remove-old` lists
what else can go, with its size, and removes nothing:

```sh
"$EDDINGTON" galaxy --root "$ROOT" explorer-tiles remove-old
"$EDDINGTON" galaxy --root "$ROOT" explorer-tiles remove-old --generations 3,4
```

The second command removes exactly the named generations. It removes nothing if one of them has to stay: the
active generation, the one that a rollback goes back to, an unfinished build, and the newest number, because
browsers keep tiles by number and the next build would use it again. Interrupted, it can be run again.

`last_of_format` marks the last generation that a page from before a newer format can read. Without it, such a
page has no map until it is loaded again. PostgreSQL uses the freed space for later tiles; the files get smaller
only with `VACUUM FULL edda_galaxy.explorer_tile`, which keeps readers out while it runs.

### Recovery

| Situation | Action |
| --- | --- |
| Interrupted, killed, or stopped at the reserve | Free space if needed, then rerun the same command. Tile inserts are idempotent per tile key. |
| `unfinished explorer generation(s) … exist` | Another scratch directory owns a building generation. Resume from it with `--scratch`, or pass `--restart` to delete that generation's tiles and row. |
| `the active generation has format …` | The build would replace it with a lower format. Add the `--format` that the message names. |
| `… in this scratch directory cannot go on` | The message names the setting that differs. Rerun with the setting of the build, or pass `--restart` to discard it. |
| `scratch checkpoint version 1 is not 2` | An earlier release left an unfinished build. Pass `--restart`. A finished one is ignored. |
| `scratch data was lost` or `not a matching … generation` | The scratch no longer matches the database, for example after a system crash or a `--restart` elsewhere. Pass `--restart`. |
| A bad generation was published | [Roll it back](plans/EXPLORER-HEIGHT-BUILD.md#roll-back-one-publication), or rerun `build`: the new generation replaces it for readers, and a later build prunes it. |
| Tiles must be removed entirely | Delete from `edda_galaxy.explorer_tile` in batches by generation, then the generation rows. The explorer falls back to the coverage snapshot. |

Scratch partition files are not synced one by one. The checkpoint, which is
synced, records their lengths, and every read checks them. A process crash
keeps them. A system crash may lose recent appends; the next run detects the
short file and asks for `--restart`.

### Size and cost

These estimates are for 190 million systems on storage that reads about 70 MB/s
sequentially. Tile sizes come from the ignored `manual_synthetic_pyramid` test in
`edd-galaxy`: 16 million synthetic systems with random addresses gave 18.3 bytes
of leaf payload and 6.4 bytes of aggregate payload per system, about 2,400 systems
per leaf, and 27 seconds of encoding on one core. Real addresses share sector
bits, so real leaves should be no larger. Check the heap size and the dry run's
projections before a build.

| Item | Estimate | Basis |
| --- | --- | --- |
| Heap read | About 14 GB | About 75 bytes per system, and more with rewritten rows. `pg_relation_size` gives the real figure |
| Scan | 4 minutes, plus 1 minute of default pacing | Heap bytes ÷ 70 MB/s; one 25 ms pause per 8 MiB range |
| Scratch | 4.4 GB, 8.8 GB at peak | 23 bytes per system; the `dedupe` phase holds raw and sorted copies |
| Builder memory | About 220 bytes per system in the largest partition | `dedupe` and `partitions` hold one level-6 partition (2,048 ly square), copies of it while its tiles are made, and the tiles. Builds of generated catalogs with 5.6 million systems in one partition peaked at 0.8–1.2 GB. A dry run estimates it for the real catalog |
| Tile rows | About 80,000 leaves and 26,000 aggregates | 2,400 systems per leaf; 0.33 aggregates per leaf |
| Payload per generation | About 4.7 GB | 3.5 GB of leaves and up to 1.2 GB of aggregates, stored out of line in the tile table's TOAST |
| Explorer tables on disk | 9.4 GB steady, 14 GB during a build | Current and previous generations, plus the one being built. Pruned rows become free space that autovacuum makes reusable for the next build; the files do not shrink |
| WAL per build | About 5–6 GB | Payload, TOAST chunk and index entries, and full-page images. Checkpoints recycle it; WAL archiving or a replication slot keeps it until it is archived or consumed |
| Encoding | 5 minutes | 27 seconds per 16 million systems |
| Tile writes | 3–6 minutes, plus pacing | About 10 GB of heap and WAL writes; one or more batches per partition |
| Population and landmarks | Up to a few minutes | Only populated and named systems, through their partial indexes |
| Total | 15–30 minutes without other load | Two to three times longer beside a running import |

`--disk-reserve-bytes` (a top-level option, default 10 GiB) applies to the
scratch volume and to `--database-volume`. Set it to at least the free-space
floor that the import's disk watchdog keeps on the same volume; the build
needs about 11 GB above it on the database volume and 9 GB on the scratch
volume.

## Maintenance and validation

[Galaxy sources](design/GALAXY-SOURCES.md) says which time each fact gets, and what
happens to records without a usable one.

```sh
"$EDDINGTON" galaxy --root "$ROOT" cleanup --limit 1000
"$EDDINGTON" galaxy --root "$ROOT" cleanup --limit 1000 --apply
cargo test -p edd-galaxy-sync
```

Cleanup deletes only handled messages from the spool, defaults to dry run, and
limits deletions (maximum 100,000). No artifact, wire rejection or quarantine is
automatically discarded. The tables keep no superseded facts, so the database needs
no cleanup.

Offline tests cover queue persistence/reopen/locks/quota, malformed/bounded raw
arrays, full nested trees, large compressed JSON, missing checksums, decompression
bombs, raw/bzip2 framing/truncation, rolling selection, rejection
retention, HTTP resume/validator change/interruption, corruption detection and
publication-before-receipt recovery. HTTP tests use temporary loopback fixtures;
no production database, listener or bulk source is needed.

References: [EDDN developer protocol](https://github.com/EDCD/EDDN/blob/master/docs/Developers.md),
[ZeroMQ SubSocket API](https://docs.rs/zeromq/0.6.0/zeromq/struct.SubSocket.html),
[Spansh dumps](https://spansh.co.uk/dumps),
[EDGalaxyData finalized archives](https://edgalaxydata.space/EDDN/).

## Storage budget

Configure the budget before worker/archive/rolling imports. A first full import
can create the default configuration from its own compressed manifest, with
20 GiB margin and root-only filesystem accounting. Explicit configuration is
required when any retained paths are outside that root. Use a stable `--source-path` for an in-progress full download and include its
parent directory. The file must already exist and must retain its inode and name
after completion; adoption hardlinks it without renaming. Do not point at the PostgreSQL
relation directory: its heap, TOAST and indexes are counted from PostgreSQL.

```sh
# Use the ORIGINAL full pin, never the rolling/archive manifest as the anchor.
"$EDDINGTON" galaxy --root "$ROOT" configure-budget --manifest /private/original-pinned-manifest.json \
  --include-path "$PWD/.eddington/sources" \
  --source-path "$PWD/.eddington/sources/galaxy-20261030.json.gz.part" \
  --margin-bytes 21474836480
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" storage-report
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
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATABASE_VOLUME" --disk-reserve-bytes 53687091200 \
  configure-budget --manifest "$FULL_MANIFEST" --disk-floor-only
```

Restart affected sync invocations after switching modes or changing the
persisted disk floor. Admission is cooperative and allows
transient growth between checks.

`preflight` and `storage-report` show the effective `budget_mode` and
`hard_budget_bytes`. The ceiling is `null` in disk-floor-only mode, whose storage
report checks free space directly.
In ceiling mode, `storage-report` lists the tables of the schemas `galaxy` and
`edda_galaxy`, with each table's `pg_relation_size` main
fork, `pg_table_size` (including TOAST and its index and ancillary forks), and
`pg_indexes_size`. Total is **table size plus indexes**; main size is shown for
diagnosis and never added again. Standalone index and TOAST relation rows are
not summed a second time. Allocated dead space is included. Filesystem accounting uses allocated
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

Cleanup remains explicit. Rejected-wire retry receipts do not delete the original
compressed frames. Neither completed artifacts nor obsolete `.part` files are
automatically evicted. Account for these retained bytes before selecting cleanup
policies.

The opt-in PostgreSQL proof uses `edd_test_support::IsolatedPostgres`: a private
socket-only server and generated database, with explicit stop and Drop cleanup
on errors. It never reads `DATABASE_URL` or an arbitrary test database URL.
It exercises interrupted imports, worker ack/replay/quarantine, relation accounting,
partial-source reservation, and worker/capture budget refusal including periodic
cancellation of an idle owned reader. No production database or API process is touched.

```sh
cargo test -p edd-galaxy-sync
cargo test -p edd-galaxy-sync -- --ignored --test-threads=3
cargo fmt --all -- --check
```


## Order of a first load

Discovery and `catch-up` sort **all selected dates together**. Every `Journal.*`
artifact precedes every `Commodity`, `Outfitting`, `Outfitting3` and `Shipyard` artifact,
except `Journal.FCMaterials`: it and `CAPI.FCMaterials` come last, because the
others can store the carriers that they name. Caller-supplied lists are sorted
too; unknown archive filename families are refused. This stores new systems and
positions before the messages that only name them. Within each phase dates
and URLs give deterministic ordering. Artifact completion attests traversal, not
that every record was merged.

After a first load, the finite replay below merges what was captured meanwhile.
`--once` captures a finite observed sequence watermark, then reads the consecutive
records through it. Arrivals above the watermark remain pending for the next
worker. Do not apply queue cleanup before the load and the replay have both
completed; quarantine/rejection evidence does not establish that a message was
merged.

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-url "$DATABASE_URL" \
  --database-volume /actual/local/postgres/volume worker --once --replay-from 1
```

Array objects, archive JSONL records and decompressed EDDN wire bytes share
`edd_sources::parse_public_json_record`; duplicate decoded keys (including
escaped spellings) are refused before `Value` can collapse them. Unknown fields
and unsigned 64-bit identifiers survive unchanged. The source helper's maximum
record bound applies in addition to CLI/parser transport bounds.

## Store write timing

The worker, maintenance and imports publish how long their writes take. If the
table is missing, it warns once and disables publication for the life of that run.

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
| `apply` | One merge of up to 1,000 messages or records, including its transaction. One row unit per merged message or record. |
| `commit` | The worker's synchronous WAL flush before each ACK publication. No rows counted. |
| `checkpoint` | Durable import checkpoint or worker ACK and diagnostic-state writes. No rows counted. |

Client-side monotonic wall time includes network and queueing, including server
lock waits, which are not separated. The decode phase excludes input framing and
decompression.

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
