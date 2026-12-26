# edd-galaxy

What the galaxy programs share besides the [typed tables](../docs/design/GALAXY-STORAGE.md):

- **The `edda_galaxy` schema.** It holds operational state: import progress and
  receipts, coverage, the status of the worker and of maintenance, query
  performance, write timing, and the map tiles. It has no facts about the galaxy.
- **The format of the [map tiles](../docs/design/GALAXY-EXPLORER.md).**
- **The EDDN schemas and events** that Eddington reads, and the daily archives that
  have them.
- **The storage limit** that the capture process and the importer check.

## Schema

[`0085_galaxy_operations.sql`](../migrations/0085_galaxy_operations.sql) creates
the schema. `migrate` applies it in one transaction and records its checksum. Run
again, it compares the tables with the migration and refuses a schema that was
changed in another way. A change to the schema is a new migration file that
`migrate` applies after this one.

Run it with [`eddington galaxy migrate`](../docs/GALAXY-SYNC.md#create-or-update-the-schemas),
which also installs the typed schema. A database that still has the tables which
the typed schema replaced is refused, and the message says how to drop them.

`grant_reader` lets a login read the typed tables and the map tiles, and refuses a
login that has power over the database. `grant_dashboard` lets another login read the
reports and ask for Spansh dumps. The [search
guide](../docs/GALAXY-SEARCH.md#a-login-of-its-own) has the SQL for it.

The sizes of the tables are explained in `storage_descriptions.json`, which the
dashboard shows. A test checks that every table and index has a description.
