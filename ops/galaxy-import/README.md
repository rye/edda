# Galaxy import operations

## One-time setup on the database host

1. Clone the repository to `~/eddington` and configure a read-only deploy key or other
   read access for `git fetch origin`. Install the repository's Rust toolchain
   and make Cargo and the PostgreSQL client tools available in the host account.
2. Copy `galaxy-import.env.example` to
   `$HOME/.config/eddington/galaxy-import.env` and customize it. Export
   `EDDINGTON_IMPORT_ENV` to use a different absolute path outside the clone.
   Set `EDDINGTON_ROLE=import` in existing import environments before using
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

For direct runs, give the account that runs the galaxy commands a mode-600
`$HOME/.pgpass`. To use a different file, set `PGPASSFILE` to its absolute path
in the process environment and give it the same permissions. Files that other
users can read are ignored with a warning. Add an entry in
`host:port:database:user:password` format. For a Unix socket, the galaxy
commands accept either the socket directory from `DATABASE_URL` or `localhost`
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
EDDINGTON_IMPORT_HOST=db-host RUN_ROOT=/mnt/galaxy/import \
  PGPASS_PORT=5432 PGPASS_DATABASE=galaxy PGPASS_USER=galaxy_writer \
  ops/galaxy-import/start-remote.sh
```

The launcher uses the first matching entry in the workstation's `~/.pgpass`
and sends the password through SSH standard input. Set `PGPASS_HOST` if the
password-file hostname differs from the SSH destination. Set
`EDDINGTON_IMPORT_CLONE` or `EDDINGTON_IMPORT_REMOTE_ENV` for alternate absolute paths
on the database host. Without these settings, the scripts use `~/eddington` and
`~/.config/eddington/galaxy-import.env`. If one of these does not exist, they
use `~/edda` or `~/.config/edda/galaxy-import.env` instead and print a warning.
The launcher waits for the deployed runner to publish its PID and reports
startup errors from `launch.log`.

The run root contains `run.log` for import and post-import stages,
`watchdog.log` for disk space, database size and checkpoints, and
`storage-report.json` for the completed storage report. The run logs
`ALL DONE` after the storage report succeeds. Set `REQUIRE_DONE_LOG` when an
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
2. Run `ops/galaxy-import/deploy.sh`. It stages the scripts and the `eddington` binary together, moves the previous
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

Deployments now contain one `eddington` binary instead of `edd-galaxy-sync` and
`edd-galaxy-store`. Before the first such deploy, change any other service or
wrapper that names those files in `bin/` to `bin/eddington galaxy` or
`bin/eddington galaxy-store`. The remaining arguments stay the same.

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
install -m 755 <same binary> "$RUN_ROOT/bin-<old short SHA>/<executable name>"
```

Use the executable name that `lsof` prints. Processes from deployments before
the single `eddington` binary ran `edd-galaxy-sync`.

Take the binary from the build that the process was started from, for example
from a backup or the Cargo target directory. A new build of the same commit can
differ. Make backups as copies and not as hard links, which can hide that a
fallback is in use.

On Apple silicon, check the result: `codesign -dvvv +<PID>` reads the running
process. It must find the process again and print the same `CDHash` as
`codesign -dvvv <binary>`. Later deploys keep the directory while the process
runs.

## Load a complete dump into empty tables

`run-import.sh` merges a dump, which works at any time but is slow for a complete
one. A first load goes directly into empty tables and builds the indexes
afterward. It needs about 170 GiB, and it stops when less than 50 GiB is free.
The commands need `DATABASE_URL` with the owner of the database.

1. Check that the dump is complete.

   ```sh
   gzip -t galaxy.json.gz
   ```

2. Load it. The number is how many transactions write at the same time. On a slow
   disk more of them don't load faster.

   ```sh
   set -o pipefail
   gzip -dc galaxy.json.gz | "$RUN_ROOT/bin/eddington" galaxy-store load 6
   ```

   At the end it prints a summary such as this one, and the pipeline exits with
   status 0:

   ```text
   Loaded { skipped: 0, batches: 37000, systems: 184990000, rejected: 0 }
   ```

   If the load is interrupted, run it again with the same file. It passes over the
   batches that are stored and counts them as `skipped`, without comparing them
   with the file. So a clean last run does not repair what an earlier one stored.
   Check **every** run, also those that were interrupted:

   - It rejected no record. `rejected` counts only the records of one run. Each
     rejected record is also a line on standard error that starts with
     `warning: batch`.
   - Its input did not end early. The load refuses a dump that ends without its
     closing `]` and does not store the incomplete last batch, so it can go on
     with the complete file. It cannot notice this for a file with only the
     records, and loaders from before this check did not notice it at all. For
     those, every run whose `gzip` or other source failed or was stopped can have
     stored an incomplete batch, even if nothing was rejected.

   If a run did not pass, or you are not sure, the store can lack systems that
   another run does not add. Rebuild it. This deletes everything in the `galaxy`
   schema, so do it only for a store that you are loading for the first time:

   ```sql
   DROP SCHEMA galaxy CASCADE;
   ```

   Then load the whole dump again.

3. When the load has ended and every run passed, finish the store.
   `--expect-batches` is `skipped` + `batches` from the last summary:

   ```sh
   "$RUN_ROOT/bin/eddington" galaxy-store finish \
     --expect-batches 37000 --database-volume /path/on/the/database/volume
   ```

   The store is ready when this prints `The galaxy store is ready.` and exits with
   status 0.

### What finishing does

It checks that all the batches are stored, builds the keys and indexes, restores
the everyday settings of the tables, stores the values of the bodies, vacuums and
analyzes the tables, checks that every index is valid, and reads one system back.
It says on standard error which step it is at. For the progress of a large index,
use another session:

```sql
SELECT phase, blocks_done, blocks_total, tuples_done, tuples_total
FROM pg_stat_progress_create_index;
```

- **Wrong or missing batches:** it changes nothing if the number is 0, if no batch
  is stored, if there is a gap from an interrupted load or a sample, or if the
  number is not the stored one. A sample of a dump that fits in one batch looks
  complete, so use only the summary of a load without `every`.
- **Interruption or an error:** run the same command again. It goes on with the
  first index and the first part of the values that are missing, and vacuums again.
  If only the client was interrupted, the server can go on with an index for a
  while, and the command refuses to start until that has ended. To end it sooner,
  find the session with
  `SELECT pid, state, query FROM pg_stat_activity WHERE application_name = 'edd-galaxy-store'`
  and use `pg_terminate_backend(pid)`.
- **A load that is running:** a load refuses to run at the same time as a finish or
  the first `install`, and the other way around.
  Loaders from before this check don't hold the lock. `finish --expect-batches`
  recognizes them by the name of their sessions or by what they write, and checks
  the batches again at the end. Let such a load end before you finish the store
  with a newer binary, and don't start one meanwhile. A session that sets its own
  `application_name` or `PGAPPNAME` may not be recognized.
- **Disk:** at least 50 GiB must be free before each index, the values and each
  vacuum. It does not check during a step, so watch the disk if little more than
  that is free. `--database-volume` is any existing path on the disk of the
  server, for example a mount point. Without it the command asks the server for
  `data_directory`, which needs a superuser or `pg_read_all_settings`. With
  `--expect-batches` it refuses to start if it cannot measure the free space.
- **Another version:** it changes nothing if the program that loaded the tables
  lacked a change to them that this one needs. Finish the store with the program
  that loaded it, or load the original dump into a fresh database. Running a
  new loader over old batches would skip them.
- **Between attempts:** leave `install`, `migrate` and index creation until the
  load is complete. Building indexes between attempts prevents resuming.
- **Memory:** with `--expect-batches` an index build uses up to 256 MiB and two
  extra processes, which suits a host with 4 GiB.

`finish` without options still works. It finishes whatever is stored without
checking the batches, and uses up to 1 GiB and four extra processes.
`galaxy-store values` only stores the values of the bodies, and goes on where it
stopped.

### The time between the dump and the capture

A finished store has what the dump had. Start the capture of messages before the dump is made, or merge a rolling dump
that covers the time between:

```sh
gzip -dc galaxy_7days.json.gz | "$RUN_ROOT/bin/eddington" galaxy-store merge spansh
```

## Continuous maintenance

1. Copy `galaxy-maintain.env.example` to
   `$HOME/.config/eddington/galaxy-maintain.env` and export `EDDINGTON_IMPORT_ENV` with
   that absolute path for all host commands, including deploy and stop.
   Set `EDDINGTON_ROLE=maintain` and create a dedicated `RUN_ROOT` with its own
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
   Set `MAINTAIN_FILL_GAPS=1` to [fill capture gaps](../../docs/GALAXY-SYNC.md#fill-gaps-during-maintenance)
   too, if the listener captures into the same `RUN_ROOT/root`.
4. Run `"$RUN_ROOT/bin/run-maintain.sh"` as the host account. For an SSH
   launch, use the same workstation settings as the full importer, with
   the maintenance `RUN_ROOT` and `EDDINGTON_IMPORT_REMOTE_ENV` set to the absolute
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
Run `"$RUN_ROOT/bin/eddington" galaxy --root "$RUN_ROOT/root" status --spansh-coverage`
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
binary to run `eddington galaxy maintain --rebootstrap month --once` with the same root, writer
connection, database volume, and reserve settings. Repeat that command to
resume an interrupted recovery before starting the runner again. The
[coverage documentation](../../docs/GALAXY-SYNC.md) also describes full-dump
recovery.

The runner checks the database volume before any startup step. A low-space
check or watchdog stop creates `RUN_ROOT/disk-floor.stop` and exits cleanly.
Restore free space above the reserve, remove that marker, and start the runner
again. For launchd, use `sudo launchctl kickstart system/org.example.eddington.galaxy-maintain`
if the job is still loaded.

After a short failed run, the runner waits 60 seconds before the next startup.
The delay doubles for successive short runs up to one hour. The runner logs
each wait in `run.log`. A run that lasts at least ten minutes resets the delay.
An SSH launch may time out while the runner is waiting.

Use `"$RUN_ROOT/bin/stop-maintain.sh"` before upgrading, then run `deploy.sh`
with the maintenance environment and restart using the same root. A full
import can run at the same time from its own root, with its own deployment and
state, against the same database. Root-local locks keep the two runners apart,
and a database advisory lock lets only one of them write at a time. Newer observations win
regardless of which writer applies them first. The shared disk reserve does
not allocate capacity between the two roots, so leave room for both.

### What maintenance needs

`maintain` merges both the rolling dumps and the captured messages, so `listen`
is the only other program. It needs a root with `configure-scope --all` that is
also the root of the capture process, because it reads the spool there. Its
`migrate` step creates or updates both schemas, so `DATABASE_URL` has to name
their owner.

Messages are merged up to 1,000 at a time. A dump waits while 4,000 or more
messages do, and then goes on between them. Check the result:

- This is 0 or a small number, and `updated_at` is less than a minute old:

  ```sql
  SELECT captured_through - ack AS waiting, updated_at FROM edda_galaxy.eddn_worker_status;
  ```

- Messages about a system or station that is not stored yet wait in
  `galaxy.held_message` until it is, or are
  [deleted after some days](../../docs/design/GALAXY-SOURCES.md#messages-that-come-before-their-place).
  A count that stays at 100,000 means that the oldest ones are lost, because the
  tables lack many systems or stations:

  ```sql
  SELECT reason, count(*), min(held_at) FROM galaxy.held_message GROUP BY reason;
  ```

- `maintenance.json` shows the next cycle without an error.

If the disk reserve is reached, the watchdog stops the merging of messages too.
Capture goes on, and the messages wait in the spool up to its quota.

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
Security to `/bin/sh` and to the deployed `eddington` binary. Grant it
again after a deploy replaces the binary, if macOS asks. Otherwise, keep the
run root on the boot volume or start the runner over SSH instead. Check the
result with `launchctl print system/<label>`: the `last exit code` must not be
78.

After deployment, load the customized plist with
`sudo launchctl bootstrap system /Library/LaunchDaemons/org.example.eddington.galaxy-maintain.plist`.
Before a planned stop or upgrade, use
`sudo launchctl bootout system/org.example.eddington.galaxy-maintain` to disable
automatic relaunch. The example sets `ExitTimeOut` to 60 seconds so the
runner can wait for the importer's 30-second shutdown deadline. Check the logs for shutdown and load the plist again after
the upgrade. Use only one launch method for the maintenance root.

### Maintenance in the API

The API can host the same loop. Set `[edd-ingest-api.maintenance]` with
`root` pointing to the initialized root and give the API process the
writer `DATABASE_URL`. The API refuses to start if the table is invalid or
`DATABASE_URL` is unset. Paths are relative to the config file. Set
`bootstrap_month = true` to opt into a fresh month bootstrap, and
`fill_gaps = true` to [fill capture gaps](../../docs/GALAXY-SYNC.md#fill-gaps-during-maintenance)
if the listener captures into the same root. The API does not
apply schema migrations or configure scope. Stop the old runner before
transferring responsibility. The lease records ownership across hosts, while
files and checkpoints remain in the configured root. Prepare a valid root and
its storage guards on any standby host before enabling it. A failed cycle is
recorded in the status row and retried at the next interval. If maintenance
stops on an error or panic, the API records it in the status row while it still
holds the lease, keeps serving and restarts maintenance after 30 seconds. A
transient lease renewal failure is retried on a new connection; maintenance
stops only once the lease is lost or would have expired.

To show the status in Backfill, grant the login of the Bun dashboard `SELECT` on
`edda_galaxy.maintenance_status`.

Maintenance polls immediately, then every six hours by default. Once a tier
has imported a generation, subsequent probes send its ETag and the saved
Last-Modified value when available. HTTP 304 skips that generation. A pinned
month bypasses discovery until it finishes. The database status is updated
during polling, download and import. Bytes describe the pinned compressed
artifact size and the ordinal advances as import transactions commit.
