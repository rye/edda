# Several commanders in one database

The optional [SQL store](COMMANDER-CHECKPOINTS.md) can hold several commanders in one
schema, `edda_commander`. Each has its own journal archive, generations, checkpoints,
authority history and service logins. A database with one commander needs none of this
and works as before.

## Upgrade a database

Migration 90 is not installed by default. It needs the migrations of
[the checkpoint lifecycle](COMMANDER-CHECKPOINT-LIFECYCLE.md),
[abandoned builds](COMMANDER-ABANDONED-BUILDS.md) and
[parser upgrades](COMMANDER-PARSER-UPGRADE.md) first.

1. Stop the API. Take a [backup](BACKUP-RESTORE.md) and restore it into another database
   to verify it.
2. Check that the history is within the limits: at most 1,000,000 records, 32,768 archive
   files, and 60 seconds for one comparison. A larger one is refused and stays as it is.
3. Run the setup. The limits file is the one that
   [the rebind](COMMANDER-REBIND.md) uses.

   ```sh
   eddington catalog --database <database> runtime commander setup-several \
     --archive-dir <private-archive> --limits-file <audit-limits.json>
   ```

4. Update every program that opens this database, then start the API.

The setup compares the archive with the database, changes the schema in one
transaction, compares again and commits only if every count, digest, checkpoint and
authority is the same. An error leaves the database as it was. A second run changes
nothing.

No journal row is copied, but the indexes and foreign keys are built again. The tables
are locked for all of that time and for the second comparison; the output gives the time
as `locked_ms`. On a laptop the schema change took under 2 seconds for 400,000 journal
records, so expect a few seconds for each million. The comparison
after it takes up to half as long again as the one before it, and at most `max_seconds`
of the limits file. Until the commit the old indexes
stay on disk beside the new ones: allow about 250 MB for each million records, and as much
for the write-ahead log.

There is no way back inside the database. To go back, restore the backup from step 1. An
older program can't collect journals into an upgraded database: the database refuses its
writer lock.

## Add a commander

Enroll it with a profile file and its own archive, exactly as the first one:

```sh
eddington catalog --database <database> runtime commander configure --profile-file <second.json>
eddington catalog --database <database> runtime commander list
```

Enrolling is permanent, and a [backup](#back-up-and-restore) fails until the new commander
is prepared too. Take a backup before you enroll one, and don't stop before `prepare-api`.

`commander_id` and `profile_id` must differ from those of the others. Every other command
under `runtime commander` then needs the name, for example:

```sh
eddington catalog --database <database> runtime commander --commander second audit
```

With one commander the name can be left out. With several, a command without a name fails
and lists the IDs. A command that takes `--expected-profile-id` or an authority file is
clear without the name.

Continue with `bootstrap`, `new-generation`, `rebuild`, `activate` and `prepare-api`, then
authorize three logins and give the commander its own `commander_sql_config` in
[the API settings](COMMANDERS.md). The limits on generations and records count for each
commander, and each has its own policy. `lifecycle setup` and `parser setup` change the
schema, so they are done once for all commanders.

## How the rows are kept apart

Each table is named `<name>_all` and has the commander's `profile_id` in every primary,
unique and foreign key. A row can't refer to the generation, checkpoint, artifact or
history of another commander, whoever writes it.

Under each old name is a view that shows only the rows of
`edda_commander.current_commander()`. All functions use the views, so each call works with
one commander. That is the commander whose profile ID is in the setting `edda.commander`,
or the only one if the setting is empty. With several and an empty setting, every call
fails.

A login can change its own settings, so the setting alone gives no access:

| Login | Can choose |
| --- | --- |
| Service login (ingest, reader, interest) | Only the commander whose role it inherits |
| Operator (superuser or member of the database owner) | Any |

Every commander has its own ingest, reader and interest role. If the enrollment names no
role file, their names are those of the first commander with the first eight digits of the
profile ID. The owner role is shared, because it owns the schema. A login may inherit one
role only, so it belongs to one commander. This protects one commander's service from
another's. It does not protect against an operator, the owner role or anyone who can read
the archive directories, and it doesn't limit which commander a holder of the API's reader
token may read.

Two advisory locks were global and are now separate for each commander: the writer lock
`734781944` and the metadata lock `734781943`. The key is the old number in the upper 32
bits and the commander's number in the lower 32 bits. One commander's writer, rebuild or
audit doesn't wait for another's. The enrollment of a commander still uses the plain
`734781943`. PostgreSQL lets any login take any advisory lock, so a login of one
commander's service could keep another's writer from starting. It could not read or change
anything.

## Back up and restore

A backup always covers every commander in the database, at most 16. If one of them isn't
prepared or its archive is damaged, there is no backup; the error names that commander.
With several, name each archive:

```sh
eddington catalog --database <database> runtime backup ... \
  --commander-archive first=<first-archive> --commander-archive second=<second-archive>
```

`runtime restore` takes the same option with the new directories. Each archive stays
quarantined until [its own rebind](COMMANDER-REBIND.md). Repeat
`--commander-service-connect-file` for each commander whose logins may keep their access
to the source database. Such a bundle has format 6, which an older program refuses. The
limits on files, records and bytes of an archive hold for each one, not for their sum. The
limits on the database and its dump hold for all commanders together.
