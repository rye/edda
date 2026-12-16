# Query performance

`edda-galaxy-sync` records which SQL statements use the galaxy database, which
component sends them, and what looks wrong. It stores five-minute windows and
findings in `edda_galaxy`, and prints them with `performance report`.

The collector runs inside `maintain`, on its own connection. If it fails, it logs
one line, waits and tries again; maintenance goes on. Only one collector runs per
database.

## Set up

Collection needs PostgreSQL 17 or later and migration 0060
(`edda-galaxy-sync migrate`). Without the extension, the session and table rules
still work and the report says what is missing.

### Server settings

Edda reads these settings and never changes them.

| Setting | Why |
| --- | --- |
| `shared_preload_libraries = 'pg_stat_statements'` | Counts calls, time, reads and temporary files per statement. Needs a server restart. Keep libraries that are already listed. |
| `compute_query_id = on` | Gives each statement the id that links its counters to the sessions running it. `auto`, the default, also works once the library is loaded. |
| `track_io_timing = on` | Measures time spent reading, which separates a slow disk from an expensive plan. `pg_test_timing` shows whether the clock is cheap on the host. |
| `pg_stat_statements.track = 'all'` | Also counts statements inside functions and triggers. |
| `track_activity_query_size = '4kB'` or more | A statement the server cut short cannot be planned. Needs a server restart. |
| `track_wal_io_timing = on` | Optional. Adds WAL write times to each window. |

### Extension

Run this once in the galaxy database, as a superuser:

```sql
CREATE EXTENSION pg_stat_statements SCHEMA public;
REVOKE ALL ON pg_stat_statements, pg_stat_statements_info FROM PUBLIC;
```

The `REVOKE` is required. The extension lets every login read its views, and the
[reader audit](READER-SCOPE.md) refuses a tiered galaxy reader that can read any
relation in `public`. Migrations neither create nor require the extension.

### Grants for a collector that is not a superuser

The collector uses the same login as `maintain`. A superuser needs no grants.
Otherwise:

```sql
GRANT pg_read_all_stats TO collector_login;
GRANT EXECUTE ON FUNCTION pg_stat_statements_reset(oid, oid, bigint, boolean) TO collector_login;
GRANT SET ON PARAMETER log_min_messages, log_min_error_statement TO collector_login;
```

It calls the function `pg_stat_statements(boolean)` rather than the view, so the
`REVOKE` above does not affect it. Without the first grant it sees only its own
statements. Without the second, the longest call of each window is unknown.
Without the third, plans are missing. The report names the first two gaps, and
each statement says why it has no plan.

Only statements of the collector's own login get a plan. Planning can run
functions that another login wrote, and they would run with the collector's
privileges.

### Grants for the report

A login needs `USAGE` on schema `edda_galaxy` and `SELECT` on its `query_*`
tables. It does not need the extension's views. Migration 0060 grants nothing to
the restricted galaxy reader.

## Read the report

```sh
edda-galaxy-sync performance report
edda-galaxy-sync performance report --rule slow_statement --hours 4
edda-galaxy-sync performance report --format json --limit 100
```

It prints the collector's state, open findings with the most severe first, and
the statements with the most execution time. It is read-only.

The dashboard shows the same report at `/backend/query-performance`, for the last
24 hours and with up to 30 findings and 30 statements.

### API

`GET /v1/dashboard/galaxy/query-performance` on the Rust API returns the report
under `report`. It takes `hours`, `limit` (at most 50), `rule` and `query_id`,
which selects one statement and the findings that name it. It uses the dashboard
database login, which needs the [report's grants](#grants-for-the-report), and the
dashboard's access rules. Besides `available`, `status` can be `not_configured`,
`migration_required`, `permission_required`, `busy` or `unavailable`.

### MCP

`get_query_performance` reads that route with the reader token. Its list cuts
statement text to 300 characters and leaves plans out, with `has_plan` in their
place. Call it again with a `query_id` for the full text, the plan and the
statement's findings. `get_write_timing` gives the time spent in each write phase.
Both only read stored measurements.

MCP cannot alert. For a scheduled check, use `--fail-on` below.

### Use as a check

With `--fail-on critical`, `warning` or `info` it can serve as a check:

| Exit status | Meaning |
| --- | --- |
| 0 | Nothing at or above the severity |
| 1 | The report failed, no window ended within six window lengths, or a judged rule was not evaluated |
| 2 | Invalid arguments |
| 3 | At least one open finding at or above the severity |

On a host that does not run `maintain`, `performance collect` measures one window
in the foreground (`--window-seconds`, 300 by default) and stores it.

### Collector states

| State | What to do |
| --- | --- |
| `never_ran` | Start `maintain`, or run `performance collect`. |
| `starting` | Wait for the first window to end. |
| `collecting` | Nothing. `detail` lists settings or grants that limit the data. |
| `extension_missing` | Run the [extension step](#extension). |
| `extension_outdated` | Use PostgreSQL 17 or later, then run `ALTER EXTENSION pg_stat_statements UPDATE`. |
| `not_preloaded` | Add the library to `shared_preload_libraries` and restart the server. |
| `permission_denied` | Grant the collector's login `EXECUTE` on the function `pg_stat_statements(boolean)` and `USAGE` on its schema. PostgreSQL grants both to every login for an extension in `public`, so something revoked them. |

`migration_missing` means migration 0060 has not been applied.

The state is the last one reported. If it is older than a few windows, the
collector has stopped. `skipped_rules` names rules whose queries the server
refused in the last window; they keep their earlier findings.

### Components

Each `edda-galaxy-sync` command sets its own `application_name`, for example
`edda-eddn-worker`, `edda-spansh-maintain`, `edda-backfill-stations` or
`edda-explorer-tiles`. A name in the database URL or in `PGAPPNAME` takes
precedence; keep the `edda-` prefix.

Sessions whose name does not start with `edda-`, such as `psql`, are labeled ad
hoc. They appear in the report, but their findings never exceed `info`. Very short
statements can be missed by every session sample, so they may show no component.

### Findings

A finding stays open while it holds and resolves after six windows without it. If
it comes back, it reopens and counts another occurrence.

| Rule | Reported when | Where to look |
| --- | --- | --- |
| `top_total_time` | A statement uses at least 10% of all execution time, in a window with at least 30 s of it. | Improvements here have the most effect. Being first is not a fault. |
| `slow_statement` | The mean is at least 1 s over three calls, or a single call took 10 s. | Compare the mean with the maximum: a high maximum alone is an occasional stall. |
| `incomplete_statement` | A statement was seen running for 5 s or more, far longer than any completed call, and then ended. `info` if it has run for 30 s and has not ended. | It was probably canceled, for example by a timeout. See [canceled statements](#canceled-statements). |
| `regression` | The mean at least doubled against the statement's median of the last seven days. | Check what changed: data size, statistics, plan or storage. |
| `temp_spill` | A statement wrote 64 MiB of temporary files in a window. | Sort or hash less data, or raise `work_mem` for that statement. |
| `sequential_scan` | A large table was read without an index. | The finding names statements whose stored plan scans the table, if any. |
| `unused_index` | An index of 10 MiB or more has no recorded scan. `warning` after seven days. | Check replicas and rare jobs before dropping it. |
| `redundant_index` | Another index starts with the same columns and covers the same rows. | Drop the smaller one if nothing depends on its name. |
| `dead_tuples` | At least 100,000 rows and 30% of a table are dead. | Check autovacuum and long transactions. |
| `stale_statistics` | At least 50,000 rows and 25% of a table changed since the last `ANALYZE`, or it never ran. `info` from 2 million changed rows. | Run `ANALYZE`. If plans suffered, lower the table's `autovacuum_analyze_scale_factor`. |
| `long_transaction` | A transaction was idle for a minute, or open for 15 minutes. | An open transaction keeps dead rows from being removed. |
| `lock_wait` | A session waited 5 s for a lock. | The finding names the blocking component. |
| `io_stall` | In at least two samples, three sessions running different statements waited on storage together. | Check what else uses the database volume. The finding does not name a cause. |

A statement that only takes an advisory lock, such as `SELECT pg_advisory_lock(...)`,
spends its time waiting for other sessions. `slow_statement` and `regression` leave
it out, and `top_total_time` says that the time is waiting. `lock_wait` names who
blocks.

Temporary tables and their indexes are never reported: autovacuum can't analyze
them, and they end with their session.

For slow statements, the evidence separates waiting for storage from other work:
`read_blocks_per_call`, `read_ms_per_call` and `read_share`. When reads take at
least half the time, the next step is to read fewer blocks or look at the
storage. Otherwise it is the plan.

Plans come from `EXPLAIN (GENERIC_PLAN)`. They are estimates: the statement is
never run, and the plan used for particular values can differ.

### Canceled statements

`pg_stat_statements` counts only completed calls, so `incomplete_statement`
relies on session samples, five seconds apart.

- A timeout of 5 s or less is usually missed. A longer one can be missed if it
  falls at the edge of a window, or if another call of the same statement ran
  longer.
- Time up to the end of the last lock wait does not count, nor does writing a
  commit. See `lock_wait` and `io_stall` for those.
- Some programs cancel their own statements and try again: the Explorer tile
  build does, with a smaller range. The finding is correct, and needs no action
  if the program finishes.
- A deferred trigger that runs for seconds, or a message with several
  statements, can look like a canceled statement.

### Autovacuum settings

Tables in the galaxy schemas accept `autovacuum_*` storage options: the schema
checks ignore them and refuse any other changed option. Migration 0066 sets
`autovacuum_analyze_scale_factor = 0.02` on `edda_galaxy.entity`, replacing any
earlier value.

Builds without migration 0066 refuse every one of these options. To go back to
such a build, `RESET` each option you set, and run:

```sql
BEGIN;
ALTER TABLE edda_galaxy.entity RESET (autovacuum_analyze_scale_factor);
DELETE FROM edda_galaxy.migration WHERE version = 66;
COMMIT;
```

## What is captured

- **Counters**, every five minutes: the change of each statement's calls, time,
  rows, reads, temporary files and WAL. At most 100 statements are kept per
  window, and the report says how many were left out.
- **Session samples**, every five seconds: which component runs which statement,
  for how long, and who waits for whom. This is the only source for statements
  that never finish. Anything shorter than the interval can be missed.
- **Storage counters**, every five minutes, for the whole server.
- **Table and index statistics**, every five minutes, from PostgreSQL's catalog.

A running transaction adds its counters only when it ends. Do not attribute reads
to a statement by comparing counters while it is still running.

The collector resets the minimum and maximum times of `pg_stat_statements` at the
end of each window, so that a maximum belongs to one window. Other tools reading
`max_exec_time` from the same database see these resets. The totals are never
reset.

### Privacy

- Every literal in a statement is replaced with `?`, and comments are dropped,
  before the text is stored. If a literal's end is uncertain, the rest of the
  text is dropped.
- To plan a statement, its original text is held in memory, only if an Edda
  component sent it. It is never stored, and the server does not log it if
  planning fails. Conditions in a stored plan go through the same replacement.
- Findings hold statement ids and numbers, not text, parameter values or client
  addresses.
- Table, column, index and component names are stored.

`auto_explain` is not used. It writes statements with their literal and parameter
values to the server log, where none of this applies, and it can only be tuned
with server or session settings.

## Cost

| Table | Most rows | Kept for |
| --- | --- | --- |
| `query_window` | 403,200 | 14 days |
| `query_window_summary` | 4,032 | 14 days |
| `query_statement` | 5,000 | 14 days after it was last seen |
| `query_component` | 16 for each statement | With its statement |
| `query_finding` | 2,000 | 30 days after it resolved |
| `query_collector_status` | 1 | Always |

A full `query_window` takes about 85 MB with its indexes when freshly written;
allow 150 MB for dead rows. Statement text and plans usually take a few
megabytes; each statement is limited to 8 kB of text and 32 kB of plan. The
managed backup leaves the extension out, so a restore does not need the library.

Each session sample is one bounded read of `pg_stat_activity` that takes no locks
on Edda's tables. With 15 busy sessions it took less than 1 ms in a local test.
The server's own cost is the library's shared memory, sized by
`pg_stat_statements.max`, and the clock reads of `track_io_timing`.

## Turn it off

1. Stop collecting: `DROP EXTENSION pg_stat_statements` ends statement collection,
   and the other rules go on. Open findings about statements stay open, because
   nothing can show that they ended; delete them from `edda_galaxy.query_finding`
   if `--fail-on` should ignore them. Removing the library from
   `shared_preload_libraries` needs a server restart.
2. To remove the stored data but keep the schema, truncate the
   `edda_galaxy.query_*` tables.
3. To run a build that does not know migration 0060, stop `maintain` and remove
   the migration. That build must know every other
   migration that was applied.

```sql
BEGIN;
DROP TABLE edda_galaxy.query_component, edda_galaxy.query_window, edda_galaxy.query_statement,
	edda_galaxy.query_window_summary, edda_galaxy.query_finding, edda_galaxy.query_collector_status;
DELETE FROM edda_galaxy.migration WHERE version = 60;
COMMIT;
```
