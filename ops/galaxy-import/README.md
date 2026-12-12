# Galaxy import operations

## One-time setup on the database host

1. Clone the repository to `~/edda` and configure a read-only deploy key or other
   read access for `git fetch origin`. Install the repository's Rust toolchain
   and make Cargo and the PostgreSQL client tools available in the host account.
2. Copy `galaxy-import.env.example` to
   `$HOME/.config/edda/galaxy-import.env` and customize it. Export
   `EDDA_IMPORT_ENV` to use a different absolute path outside the clone.
   Keep credentials out of this file and out of `DATABASE_URL`. Direct runs
   inherit an exported `PGPASSWORD` or use the host account's `~/.pgpass`.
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

## Planned stop and upgrade

1. Run `"$RUN_ROOT/bin/stop.sh"` on the database host. It sends SIGTERM to the
   runner and waits for it to exit. Check `run.log` for the stop.
2. Run `ops/galaxy-import/deploy.sh`. It stages the scripts and both binaries together, moves the previous
   `bin/` to `bin-<old short SHA>/`, and records the full new SHA in
   `bin/DEPLOYED`. A preexisting manual install without a commit marker moves
   to `bin-unknown/`. The default retention is one fallback directory. Deploy
   prints each removal. If the target already exists as a fallback, move that
   directory outside the fallback names before retrying.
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
