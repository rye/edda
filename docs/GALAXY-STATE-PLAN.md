# Galaxy state and updates

One PostgreSQL database holds what is publicly known about the galaxy, and answers
questions such as "where can I buy this commodity nearest my confirmed position?".
Complete Spansh dumps, rolling dumps, EDDN archives and live EDDN messages are
merged into the same tables by the same rules. The API and the MCP bridge read
committed rows and never ask an upstream service.

## Ownership

- [`edda-galaxy-store`](../edda-galaxy-store) owns the `galaxy` schema and is the
  only writer of facts. [Galaxy storage](design/GALAXY-STORAGE.md) describes the
  tables and the rules of a merge.
- [`edda-galaxy`](../edda-galaxy/README.md) owns the `edda_galaxy` schema of
  operational state.
- [`edda-galaxy-sync`](GALAXY-SYNC.md) downloads dumps, captures messages and
  merges both. It can't write commander data.
- The API and MCP only read these schemas.

Coverage of the regional material catalog (`edda_catalog`) is independent of the
galaxy tables.

## Data semantics

The tables hold reported knowledge, not a survey of every system. A new dump can
contain old observations, so the time of each observation decides and not the order
of import. A field that a message lacks erases nothing, and a place that a rolling
dump leaves out was not deleted. Observations of Legacy, of tests and of unknown
game versions are not merged. Stable IDs take precedence over names.

A carrier keeps its market ID when it jumps. Stock and prices carry the time of
their observation. Unknown stock is not zero stock.

## Capture and maintenance

1. Capture EDDN messages before downloading a dump, so that the two overlap.
2. [Load a complete dump](../ops/galaxy-import/README.md#load-a-complete-dump-into-empty-tables).
3. Let `maintain` merge the captured messages and the rolling dumps. An outage that
   is longer than a rolling dump covers needs a wider dump.

EDDN can't be asked for old messages. Times without capture are recorded as
possible gaps and [filled from daily
archives](GALAXY-SYNC.md#fill-capture-gaps-from-finalized-archives).

## Back up and restore

[`scripts/galaxy-backup.py`](../scripts/galaxy-backup.py) writes a local bundle of
`edda_galaxy` and, if the database has it, the [typed `galaxy`
schema](design/GALAXY-STORAGE.md). One `pg_dump` reads both, so they are from the
same moment. It needs `pg_dump` and `pg_restore` in `PATH` and takes the
connection from the `PG*` variables:

```sh
python3 scripts/galaxy-backup.py backup --database DATABASE --bundle DIRECTORY \
	--max-bytes 1099511627776 --timeout-seconds 86400
python3 scripts/galaxy-backup.py restore --database EMPTY_DATABASE --bundle DIRECTORY \
	--max-bytes 1099511627776 --timeout-seconds 86400
```

- The limits default to 2 GiB and an hour, which is too little for a whole
  galaxy. A backup starts only if the volume of the bundle has `--max-bytes` free.
- The manifest lists the schemas in the bundle, and so does the output. Check that
  `galaxy` is there before relying on the bundle to undo a change to the typed
  tables.
- A backup can run next to imports and merges. It is one long transaction, though:
  until it ends, vacuum can't remove rows that were replaced meanwhile, and
  migrations that change a table wait.
- The manifest also lists the tables, and says which database the bundle is of and
  how many rows of each table had been written when it began.
- A restore checks size and checksum, runs in one transaction, and refuses a
  database that has either schema. Bundles with only `edda_galaxy` still restore.
- A bundle has the tables that the database had. One from before version 85 of
  `edda_galaxy` needs the programs of that time.

A bundle has no grants, statistics, source artifacts or capture queue; keep the
artifacts and the queue separately. After a restore, run `VACUUM (ANALYZE)` and
grant the readers again ([typed tables](GALAXY-SEARCH.md#a-login-of-its-own),
[dashboard](../apps/edda-ui/README.md)). The backup of the whole runtime
([BACKUP-RESTORE.md](BACKUP-RESTORE.md)) refuses a database with either galaxy
schema, so it is not a backup of the galaxy.
