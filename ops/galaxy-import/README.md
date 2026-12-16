# Galaxy import operations

## One-time setup on the database host

1. Clone the repository to `~/edda` and configure a read-only deploy key or other
   read access for `git fetch origin`. Install the repository's Rust toolchain
   and make Cargo and the PostgreSQL client tools available in the host account.
2. Copy `galaxy-import.env.example` to
   `$HOME/.config/edda/galaxy-import.env` and customize it. Export
   `EDDA_IMPORT_ENV` to use a different absolute path outside the clone.
   Set `EDDA_ROLE=import` in existing import environments before using
   the updated scripts. Run the host scripts as the unprivileged operator.
   Keep credentials out of this file and out of `DATABASE_URL`. Set up the
   [host account's password file](#host-local-database-credentials).
3. Create `RUN_ROOT` and put the import's `baseline-manifest.json` there.
   Set the artifact key from the manifest and put the source dump on the same
   filesystem as the run root if adoption should use a hard link. Use one run
   root per manifest. `SCOPE_ARGS` and `TELEMETRY_ARGS` are whitespace-separated
   CLI words. Use dedicated variables for paths containing spaces, and omit
   flags that duplicate the disk-volume options supplied by the scripts.
4. From the clone, run `ops/galaxy-import/deploy.sh`. It fetches `origin/main`
   by default and requires a clean checkout that can fast-forward. Pass a
   remote branch, tag, or fetchable commit to deploy that ref. Both release
   builds use the Cargo directories configured on the data volume.

### Host-local database credentials

For direct runs, give the account that runs the galaxy binaries a mode-600
`$HOME/.pgpass`. To use a different file, set `PGPASSFILE` to its absolute path
in the process environment and give it the same permissions. Files that other
users can read are ignored with a warning. Add an entry in
`host:port:database:user:password` format. For a Unix socket, the galaxy
binaries accept either the socket directory from `DATABASE_URL` or `localhost`
as the host field. `psql`, including the runner's watchdog, accepts only
`localhost` for libpq's default socket directory, usually `/tmp`, and only the
directory path for any other socket directory; use that form when they share
the file. Match the URL's port, database, and login, and escape colons and
backslashes with a backslash. The first matching line wins. A password in
`DATABASE_URL` takes precedence over `PGPASSWORD`, which takes precedence over
the password file; an empty value counts as unset.

## Start and monitor an import

On the database host, run `"$RUN_ROOT/bin/run-import.sh"` in the foreground.
It resumes from the state under `RUN_ROOT/root`. To launch in the background
from a workstation, use the same absolute `RUN_ROOT` as on the host.

```sh
EDDA_IMPORT_HOST=db-host RUN_ROOT=/mnt/galaxy/import \
  PGPASS_PORT=5432 PGPASS_DATABASE=galaxy PGPASS_USER=galaxy_writer \
  ops/galaxy-import/start-remote.sh
```

The launcher uses the first matching entry in the workstation's `~/.pgpass`
and sends the password through SSH standard input. Set `PGPASS_HOST` if the
password-file hostname differs from the SSH destination. Set
`EDDA_IMPORT_CLONE` or `EDDA_IMPORT_REMOTE_ENV` for alternate absolute paths
on the database host. The launcher waits for the deployed runner to publish its PID and reports
startup errors from `launch.log`.

The run root contains `run.log` for import and post-import stages,
`watchdog.log` for disk space, database size and checkpoints, and
`storage-report.json` for the completed storage report. The run logs
`ALL DONE` after both post-import steps succeed. Set `REQUIRE_DONE_LOG` when an
earlier run must finish before this one begins. Its last nonblank line must
end in `ALL DONE`. Set `REQUIRE_IDLE_PID_FILE` to also refuse startup while
the prerequisite's runner is alive.

## Upgrade notes

1. Run `"$RUN_ROOT/bin/stop.sh"` on the database host. It sends SIGTERM to the
   runner, which forwards SIGTERM to the importer and waits for it to exit.
   The disk watchdog can also signal the importer directly. On SIGINT or
   SIGTERM, the importer stops admitting work, settles the open transaction
   group, publishes the checkpoint for committed work, and exits with status
   130 if work remains, or 0 if it completed. A second signal during the
   30-second window is ignored. The importer exits with status 124 if shutdown
   exceeds 30 seconds.
   After a timeout, resume from the last published checkpoint. This can replay
   committed rows. Check `run.log` for the stop and any timeout message.
2. Run `ops/galaxy-import/deploy.sh`. It stages the scripts and both binaries together, moves the previous
   `bin/` to `bin-<old short SHA>/`, and records the full new SHA in
   `bin/DEPLOYED`. A preexisting manual install without a commit marker moves
   to `bin-unknown/`. The default retention is one fallback directory. Deploy
   prints each removal. It keeps any older fallback that a running process still
   uses, and removes it in a later deploy. If the target already exists as a
   fallback, move that directory outside the fallback names before retrying.
3. Restart PostgreSQL separately if the maintenance plan calls for it. On
   macOS over SSH, set `LC_ALL` for `pg_ctl start` to avoid the error
   “postmaster became multithreaded during startup.” Use the server's
   configured UTF-8 locale and its real `PGDATA`.

   ```sh
   pg_ctl -D "$PGDATA" stop
   mkdir -p "$PGDATA/log"
   LC_ALL=en_US.UTF-8 pg_ctl -D "$PGDATA" -l "$PGDATA/log/startup.log" start
   ```

4. Start the importer again using either entry point above.

Deploy refuses a live `run.pid` unless explicitly passed `--allow-running`.
That override can let a single run use binaries from different commits across
its stages. Deploy leaves process control to the operator. New imports are refused during
deployment. Builds run from a detached worktree on the data volume. The
clone fast-forwards only after the complete release has been staged, so a
build failure leaves the clone and installed release in place. A failure
during the final swap can leave the clone ahead of `bin/DEPLOYED`. If an abrupt shutdown leaves a
`.deploy-lock` or `.bin-transition` directory, verify the importer and
deploy have exited before removing the stale lock. If the swap was interrupted
and `bin/` is missing, restore the previous fallback directory to `bin/`
before resuming.

### Processes that outlive a deploy

A process such as `listen` can keep running from the directory it was started
in while later deploys rename that directory to `bin-<old short SHA>/`. The
rename is safe: the process has the same executable at a path that still
resolves. Removing the directory is not safe on macOS. The next time macOS
checks the file access of the process, it cannot resolve the executable and can
deny access with `Operation not permitted`.

Deploy uses `lsof` to find fallbacks that have files open or mapped by a running
process. `ps` is not enough, because it shows the path from before the rename.
Without root, `lsof` sees only the processes of the same account, so run deploys
as the account that runs the importer and the listener. If `lsof` is missing or
does not work, deploy keeps every fallback and says so. Before you remove a
fallback by hand, list the deployments in use from the same account:

```sh
lsof -nP | grep -F "$(cd "$RUN_ROOT" && pwd -P)/bin"
```

Do not remove a directory that this prints. The list must also show the
processes that you know are running. If it does not, `lsof` cannot see them, and
the list does not tell you what is safe to remove.

If such a directory was removed while its process is still running, you can
often repair it without a restart. Find the missing path, then put the **same**
binary back there:

```sh
lsof -nP -a -p <PID> -d txt
mkdir "$RUN_ROOT/bin-<old short SHA>"
install -m 755 <same binary> "$RUN_ROOT/bin-<old short SHA>/edda-galaxy-sync"
```

Take the binary from the build that the process was started from, for example
from a backup or the Cargo target directory. A new build of the same commit can
differ. Make backups as copies and not as hard links, which can hide that a
fallback is in use.

On Apple silicon, check the result: `codesign -dvvv +<PID>` reads the running
process. It must find the process again and print the same `CDHash` as
`codesign -dvvv <binary>`. Later deploys keep the directory while the process
runs.

## Continuous maintenance

1. Copy `galaxy-maintain.env.example` to
   `$HOME/.config/edda/galaxy-maintain.env` and export `EDDA_IMPORT_ENV` with
   that absolute path for all host commands, including deploy and stop.
   Set `EDDA_ROLE=maintain` and create a dedicated `RUN_ROOT` with its own
   `root/` and `bin/`. Use a separate clone and Cargo target directory for
   parallel maintenance and import deployments. Deploys from a shared Git
   checkout are serialized by a lock in the Git common directory. Use the
   same database volume and free-space reserve as the full importer.
2. Copy a genuine pinned compressed full-dump manifest to
   `RUN_ROOT/baseline-manifest.json`. The budget CLI requires this metadata
   even in disk-floor-only mode. Copy the full import's manifest or obtain
   one using the CLI's metadata-only `inspect` command. The runner uses this
   manifest only as a budget anchor.
3. Deploy with `ops/galaxy-import/deploy.sh` using the maintenance environment.
   For a fresh root, set `MAINTAIN_BOOTSTRAP=month` to seed coverage from the
   1-month dump and accept the historical gap before it. The flag applies only
   while the root has no coverage chain, so it can stay set across restarts.
   Keep the root and its coverage history across upgrades. A build without
   `maintain --bootstrap` refuses to start while the variable is set.
4. Run `"$RUN_ROOT/bin/run-maintain.sh"` as the host account. For an SSH
   launch, use the same workstation settings as the full importer, with
   the maintenance `RUN_ROOT` and `EDDA_IMPORT_REMOTE_ENV` set to the absolute
   maintenance environment path on the host. Invoke
   `ops/galaxy-import/start-remote-maintain.sh`. The workstation password
   travels through SSH stdin.

The runner initializes scope (galaxy-wide by default, or set `SCOPE_ARGS`),
migrates, and configures the disk-floor budget before entering the maintenance
loop. It passes the same reserve to the download guard and uses the shared disk
watchdog to terminate the maintenance process if the database volume falls below
the reserve. The watchdog logs to `watchdog.log`. The loop checks for month,
week, and daily updates every six hours by default. Read
`RUN_ROOT/root/maintenance.json` for the latest cycle result and timestamp.
Run `"$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" status --spansh-coverage`
to see the pinned month during bootstrap and the accepted gap after completion.
Restarting the runner resumes the pinned month. See
[periodic Spansh maintenance](../../docs/GALAXY-SYNC.md#periodic-spansh-maintenance)
for how to clear a pin when the artifact is unavailable.
Check `run.log` for previous cycles and startup steps, and `launch.log` for
errors launching the runner. An SSH launch waits up to 30 seconds for the
maintenance process to appear. If startup takes longer, check the logs and PID
before retrying.

Maintenance retains one completed rolling dump per tier by default. Set
`MAINTAIN_RETAIN_COMPLETED_PER_TIER` to keep more; the minimum is 1, so the
newest completed dump of each tier is always kept. Incomplete imports retain
their dump bytes unless a completed month bootstrap supersedes them.
Manifests, receipts, checkpoints and coverage history remain available.
Check `maintenance.json` for retirement results.

If maintenance reports a broken chain, stop the runner and use the deployed
binary to run `maintain --rebootstrap month --once` with the same root, writer
connection, database volume, and reserve settings. Repeat that command to
resume an interrupted recovery before starting the runner again. The
[coverage documentation](../../docs/GALAXY-SYNC.md) also describes full-dump
recovery and recovery from a legacy watermark.

The runner checks the database volume before any startup step. A low-space
check or watchdog stop creates `RUN_ROOT/disk-floor.stop` and exits cleanly.
Restore free space above the reserve, remove that marker, and start the runner
again. For launchd, use `sudo launchctl kickstart system/org.example.edda.galaxy-maintain`
if the job is still loaded.

After a short failed run, the runner waits 60 seconds before the next startup.
The delay doubles for successive short runs up to one hour. The runner logs
each wait in `run.log`. A run that lasts at least ten minutes resets the delay.
An SSH launch may time out while the runner is waiting.

Use `"$RUN_ROOT/bin/stop-maintain.sh"` before upgrading, then run `deploy.sh`
with the maintenance environment and restart using the same root. A full
import can run at the same time from its own root, with its own deployment and
state, against the same database. Root-local locks keep the two runners apart,
and the database advisory lock serializes chunk writes. Newer observations win
regardless of which writer applies them first. The shared disk reserve does
not allocate capacity between the two roots, so leave room for both.

### Fill and follow the typed tables

The [typed schema](../../docs/design/GALAXY-STORAGE.md) is separate from the
retained tables. Filling it doesn't change them, and the listener, the worker and
maintenance go on as they are. Once it is filled, it can [take their
place](#use-only-the-typed-tables).

1. Check the space. A complete dump needs about 170 GiB, and a load stops when
   less than 50 GiB is free. Commands need `DATABASE_URL` and, as the owner of
   the database, create the schema `galaxy`.
2. Load a complete dump. If this is interrupted, run it again with the same file.

   ```sh
   gzip -dc galaxy.json.gz | "$RUN_ROOT/bin/edda-galaxy-store" load 6
   "$RUN_ROOT/bin/edda-galaxy-store" finish
   ```

   The number is how many transactions write at the same time. On a slow disk
   more of them don't load faster, and the worker then waits long for each
   commit. Watch its lag, and start the load again with a smaller number if the
   lag keeps growing.

3. Copy what only the retained tables have, and then keep following:

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" copy-to-galaxy
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" follow-galaxy
   ```

   `follow-galaxy` merges the messages that the spool still has and the rolling
   dumps in `root/artifacts`, then waits for more. It only reads the root. Start
   it before the spool removes messages that are newer than the last dump. If
   there is a gap, merge a rolling dump that covers it, at any time:

   ```sh
   gzip -dc galaxy_7days.json.gz | "$RUN_ROOT/bin/edda-galaxy-store" merge spansh
   ```

4. Compare sampled systems. `not_newer_here` counts the differences that newer
   facts don't explain.

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" compare-galaxy --systems 1000
   ```

After an upgrade, run `edda-galaxy-store install` before the new programs start,
because the searches and `follow-galaxy` need the new tables and columns. If
migration 0076 was new, also store the values of the bodies that are already there:

```sh
"$RUN_ROOT/bin/edda-galaxy-store" values
```

It reads `galaxy.body` once, 32 MiB at a time, and says how far it is. Merges go on
between these steps. If it is interrupted, run it again. Until it is done, searches
for valuable bodies find only some of them. A release that changes the formula
says so, and then the same command starts over. To undo only this, go back to the
older programs and run:

```sql
DROP TABLE galaxy.body_value;
DELETE FROM galaxy.migration WHERE version = 76;
DELETE FROM galaxy.progress WHERE task LIKE 'values %';
```

To undo everything, stop `follow-galaxy` and run `DROP SCHEMA galaxy CASCADE`.

### Use only the typed tables

Until now dumps and messages are written twice. With this setting `maintain`
merges both into the typed tables, and the worker and `follow-galaxy` aren't
needed any more. Two programs stay: the capture process, which doesn't change,
and `maintain`. The retained tables keep their rows but get no new ones, so first
make sure that nothing you use still reads them.

The setting belongs to the root, in `root/store.json`. It needs a root with
`configure-scope --all` that is also the root of the capture process, because
`maintain` reads the spool there.

1. Fill the typed tables and compare them, as above. Let a merge of a dump that
   is still running finish. A dump with position 0 in `galaxy.source_position`
   counts as left out on purpose and is never merged.
2. Deploy. Then stop maintenance, the worker and `follow-galaxy`. Leave capture
   running. Messages wait in the spool, which keeps every message that isn't
   acknowledged.
3. Change the setting, with the `DATABASE_URL` of the owner of the schema:

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" configure-store typed
   ```

   It refuses to run while maintenance, the worker or an import holds its lock, or
   while a month dump is pinned. A `follow-galaxy` that still runs ends by itself. `dumps.covered_until` is the end of the dumps
   that the tables already have, and the next dump follows from there. If it is
   `null`, start maintenance with `MAINTAIN_BOOTSTRAP=month`. `without_manifest`
   lists dumps that another root downloaded; they don't count for the chain.
4. Start maintenance in the same way as before. Its `migrate` step now also
   updates the typed schema. It merges the messages after the typed tables' own
   position, 1,000 at a time. A dump waits while 4,000 or more messages do, and
   then goes on between them, so a backlog needs no extra step.
5. Settle the messages that the worker held in the spool:

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" replay --apply --limit 10000000
   ```

   `results` counts what became of them. Those about a system or station that is
   not stored yet count as `applied`, because they move from the spool to
   `galaxy.held_message`. They are merged when their place is stored, or
   [deleted after some days](../../docs/design/GALAXY-SOURCES.md#messages-that-come-before-their-place).
   Those in `still_held` are of a kind that this version does not know, or were
   rejected, and stay in the spool for a later version.

Check the result:

- `status` prints `"store":"typed"`, and `typed.messages_through` grows.
  `typed.messages_at` is the time of the last merge.
- This is 0 or a small number, and `updated_at` is less than a minute old:

  ```sql
  SELECT captured_through - ack AS waiting, updated_at FROM edda_galaxy.eddn_worker_status;
  ```

- Messages that wait for their place leave the table again. A count that stays at
  100,000 means that the oldest ones are lost, because the tables lack many
  systems or stations:

  ```sql
  SELECT reason, count(*), min(held_at) FROM galaxy.held_message GROUP BY reason;
  ```

- `maintenance.json` shows the next cycle without an error. The dashboard reads
  the same status tables as before.

If the disk reserve is reached, the watchdog now stops the merging of messages
too. Capture goes on, and the messages wait in the spool up to its quota.

To go back, stop maintenance, change the setting, and start maintenance and the
worker:

```sh
"$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" configure-store retained
```

The worker then begins with the first message that the retained tables don't
have. `deleted_messages` says how many of those the spool no longer has. It keeps
merged messages for 24 hours, or less if it fills up, so going back within a day
loses nothing. After that, the rolling dumps bring systems, bodies and stations
up to date, and the daily archives the rest, with
[`catch-up`](../../docs/GALAXY-SYNC.md#one-time-finalized-archive-catch-up).
`follow-galaxy` can also start again. The typed tables lose nothing either way.

`run-import.sh` is for a full import into the retained tables. Fill the typed ones
with `edda-galaxy-store load`.

### Drop the retained tables

Once nothing reads or writes the retained tables, they only take up space.
`drop-retained` drops them and records it as migration 82. **Only a backup brings
them back.** No other command drops them, and `migrate` accepts a database with
and without them. These tables go, and so do the cursors `backfill_cursor` and
`backfill_toast_cursor`:

`entity`, `evidence`, `system_record_chunk`, `system_record_location`,
`body_signal`, `body_value`, `body_footfall`, `body_organic`, `station_stock`.

The other tables of `edda_galaxy` stay: status, progress, receipts, coverage,
explorer tiles and query performance.

The typed tables have no place for observations of Legacy and of unknown game
versions. After the drop only the backup has those, so keep it if they matter.

1. [Use only the typed tables](#use-only-the-typed-tables), and let them run until
   you are sure that you won't go back.
2. Update every program that uses the database to a build that has this command:
   maintenance, API, tools and the example `migrate-online`. `migrate` of an
   earlier build stops with `galaxy schema drift` after the drop, so maintenance
   from a directory that `deploy.sh` kept can't start again.
3. Copy footfall and species once more. The worker may have written some after
   the first copy, and no source can give them again:

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" copy-to-galaxy
   ```

4. Make a [backup](../../docs/GALAXY-STATE-PLAN.md#back-up-and-restore) with the
   script of the same build, and limits that fit the database. Restore it into an
   empty database if there is room, to be sure of it.

   ```sh
   python3 scripts/galaxy-backup.py backup --database DATABASE --bundle DIRECTORY \
   	--max-bytes 1099511627776 --timeout-seconds 86400
   ```

5. Look at what would happen. This changes nothing:

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" drop-retained --backup DIRECTORY
   ```

   It prints the size of each table, its estimated rows, and `last_read`, the time
   of its last scan (PostgreSQL 16 or later). The backup reads every table, so a
   time after the backup ended means that a program still reads the table.
   `missing` has to be empty. It lists which of these are not met:

   - The root uses the typed tables, and they are ready and have systems.
   - Step 3 ran after the change to the typed tables.
   - The schema is as recorded, no migration is half done, and the database
     doesn't have the tiered layout.
   - No worker of another root has reported in the last two minutes.
   - The backup is of this database, began after the change to the typed tables,
     has all these tables, and none was written since.

6. Drop them, with the `DATABASE_URL` of the owner of the schema:

   ```sh
   "$RUN_ROOT/bin/edda-galaxy-sync" --root "$RUN_ROOT/root" drop-retained --backup DIRECTORY --apply
   ```

   This first reads the whole backup to compare its checksum, which takes as long
   as reading the file, and then checks everything again. The drop itself is one
   transaction. Maintenance and the API can go on, because it locks no other table.
   If one of the tables stays in use for two seconds, it gives up and changes
   nothing; find the transaction in `pg_stat_activity` and run it again.

Check the result: `status` prints `"retained_dropped":true`, `migrate` succeeds,
and maintenance goes on. PostgreSQL returns the space to the volume at the next
checkpoint. What still needs the tables fails with `the retained galaxy tables
were dropped from this database`: the worker, imports, `fill-gaps` and `replay` of
a root with the retained tables, and `configure-store retained`, `import-shards`,
`backfill`, `copy-to-galaxy`, `compare-galaxy`, `replay-footfall`,
`replay-organic-footfall`, `purge` and `compact-records`.

To get the tables back, [restore](../../docs/GALAXY-STATE-PLAN.md#back-up-and-restore)
the bundle into an empty database. It has both kinds of tables as they were at the
backup. To go on from there, point the programs to it. The typed tables then miss
what was merged since, which the spool and the rolling dumps give again as far as
they go back.

### macOS boot service

For reboot persistence, customize `galaxy-maintain.plist.example` and install
it as a system LaunchDaemon in `/Library/LaunchDaemons` with root ownership
and mode 644. Set the service account, its home, the maintenance paths and the
client tool search path. Use the service account's `HOME` for the mode-600
`.pgpass`, or set `PGPASSFILE` to an absolute path in the plist's
`EnvironmentVariables`. Keep the service URL password-free and omit
`PGPASSWORD` from the plist. The service account reads its password file after
reboot without workstation access. Restrict access to that account and its
backups.

macOS privacy controls block launchd from opening files on external or
removable volumes for a daemon. If the run root is on such a volume, the job
exits with code 78 (`EX_CONFIG`) before the runner starts, and the system log
reports `Unable to open stdout path ... Operation not permitted`. Before
loading the plist, grant Full Disk Access in System Settings > Privacy &
Security to `/bin/sh` and to the deployed `edda-galaxy-sync` binary. Grant it
again after a deploy replaces the binary, if macOS asks. Otherwise, keep the
run root on the boot volume or start the runner over SSH instead. Check the
result with `launchctl print system/<label>`: the `last exit code` must not be
78.

After deployment, load the customized plist with
`sudo launchctl bootstrap system /Library/LaunchDaemons/org.example.edda.galaxy-maintain.plist`.
Before a planned stop or upgrade, use
`sudo launchctl bootout system/org.example.edda.galaxy-maintain` to disable
automatic relaunch. The example sets `ExitTimeOut` to 60 seconds so the
runner can wait for the importer's 30-second shutdown deadline. Check the logs for shutdown and load the plist again after
the upgrade. Use only one launch method for the maintenance root.

### Upgrade to leased maintenance

Migration 0052 adds the maintenance lease and dashboard status tables. The
existing runner applies it through its normal `migrate` step. Keep the same root
and `MAINTAIN_BOOTSTRAP=month` to resume a pinned bootstrap. The runner needs no
new arguments. Use an updated migration-aware binary after 0052 is recorded.
Apply 0052 before enabling API-hosted maintenance. Grant the Bun dashboard reader
SELECT on `edda_galaxy.maintenance_status` to display the status in Backfill.

To host the same loop in the API, set `[edda-ingest-api.maintenance]` with
`root` pointing to the initialized, scoped root and give the API process the
writer `DATABASE_URL`. The API refuses to start if the table is invalid or
`DATABASE_URL` is unset. Paths are relative to the config file. Set
`bootstrap_month = true` to opt into a fresh month bootstrap. The API does not
apply schema migrations or configure scope. Stop the old runner before
transferring responsibility. The lease records ownership across hosts, while
files and checkpoints remain in the configured root. Prepare a valid root and
its storage guards on any standby host before enabling it. A failed cycle is
recorded in the status row and retried at the next interval. If maintenance
stops on an error or panic, the API records it in the status row while it still
holds the lease, keeps serving and restarts maintenance after 30 seconds. A
transient lease renewal failure is retried on a new connection; maintenance
stops only once the lease is lost or would have expired.

Maintenance polls immediately, then every six hours by default. Once a tier
has imported a generation, subsequent probes send its ETag and the saved
Last-Modified value when available. HTTP 304 skips that generation. A pinned
month bypasses discovery until it finishes. The database status is updated
during polling, download and import. Bytes describe the pinned compressed
artifact size and the ordinal advances as import transactions commit.
