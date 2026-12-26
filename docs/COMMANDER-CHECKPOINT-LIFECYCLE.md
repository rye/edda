# Bounded derived checkpoint lifecycle

This optional operator workflow reclaims retired checkpoint payloads while
retaining every generation identity, version, raw receipt, raw artifact, prefix
and checkpoint hash. It never expires journal input or resets a collector stream.
API startup and default migrations do not enable or configure it.

`runtime commander lifecycle setup` audits an already prepared SQL authority and
its physical archive, then explicitly installs migrations28 and30. A prior
restore is unnecessary. Existing limits remain four resident generations and
four metadata identities, with unconfigured policy revision0. Increasing the
metadata limit requires a separate operator compare-and-swap request. The resident
limit can never exceed four, and the metadata limit can never exceed128.

All lifecycle commands require an idle, writable operator connection, the
prepared archive path and an explicit audit-limits document. They verify current
and session authority before filesystem work, hold the raw store lock and SQL
writer-session fence, and repeat the full raw/index/checkpoint audit. They refuse
quarantine, pending receipts/rebinds, stale physical authority or corrupt input.
An active API must be stopped explicitly; the commands do not stop it.

```text
eddington catalog --database <database> runtime commander lifecycle setup \
  --archive-dir <private-archive> --limits-file <audit-limits.json>

eddington catalog --database <database> runtime commander lifecycle status \
  --archive-dir <private-archive> --limits-file <audit-limits.json>
```

The audit-limits JSON uses the same required fields as
[physical rebind](COMMANDER-REBIND.md): `max_files`, `max_records`,
`max_archive_bytes`, `max_seconds`. Status returns the current authority,
checkpoint and policy fence plus resident/metadata usage.

The limits and usage are those of one commander. With
[several commanders](COMMANDER-DATABASE.md), name one with `--commander`.

To configure capacity, prepare a JSON request with `version:1`, the exact `fence`
from status, and explicit `resident_limit`/`metadata_limit` values. No example value
is an approved production tuning choice. Configuration refuses limits below
current usage and rejects a stale authority, checkpoint or policy revision.

```text
eddington catalog --database <database> runtime commander lifecycle configure \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --request-file <reviewed-policy-request.json>
```

Resident usage includes active and building generations, even builds without a
checkpoint, plus retired generations whose payload remains resident. Pruned
retired rows consume only the finite metadata budget. A building generation is
not abandoned or deleted by this workflow. Optional
[migration31 abandonment](COMMANDER-ABANDONED-BUILDS.md) supplies a separate
reviewed terminal transition for orphaned builds while retaining their metadata.

Select one to three retired generation UUIDs from retained operation reports or
operator metadata. Planning and execution are separate commands:

```text
eddington catalog --database <database> runtime commander lifecycle plan \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --generation-id <retired-uuid> <another-retired-uuid>

eddington catalog --database <database> runtime commander lifecycle reclaim \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --plan-file <reviewed-plan.json>
```

The bounded plan records candidate hashes/lengths, authority, active checkpoint
and policy revision. Execution recomputes it under the SQL fence. Active,
building and latest rebind-referenced generations are protected. Stale/tampered
plans, unavailable raw prefixes and changed policies are refused. A matching
execute retry reports `coalesced`; it does not delete metadata or reapply data.
Hashes detect stale/corrupt input and are not signatures or an administrator
security boundary.

Pruning sets `payload_state='pruned'` and only clears `state_bytes`. Recorded
length, generation UUID, parser/reducer versions, processed prefix, state hash,
typed position and observation/receipt times remain unchanged. SQL guards prevent
moving checkpoint identities, deleting their metadata, rewriting retired state
or turning a retired identity into a new build. Reading a pruned payload returns
an explicit error rather than an empty projection. Rebuilding uses retained raw
input in a new generation with an available compatible parser.

The reported byte count is logical payload removed. PostgreSQL may reuse space
after vacuum; immediate database/filesystem shrinkage is not promised. No vacuum,
raw cleanup, service activation, LOGIN/CONNECT grant or cache adoption occurs.
Physical rebind freezes the lifecycle policy revision/hash across its phases;
lifecycle changes refuse an unfinished rebind.

Backups use Snapshot version2 only after30, with explicit policy/resident/pruned
counts. Legacy Snapshot version1 omits those fields unchanged. The audit reads
at most four bounded state blobs and up to128 compact generation rows. Pruned
metadata survives restore; an explicit rebind rotates the active authority and
source generation without replaying old deltas. See the
[actual backup/lifecycle acceptance](BACKUP-CHECKPOINT-LIFECYCLE.md).

```text
cargo test -p edd-runtime --test commander_lifecycle -- --ignored
cargo test -p edd-runtime --test commander_lifecycle_review -- --ignored
cargo test -p edd-runtime --test backup_lifecycle -- --ignored
```

These isolated samples cover direct SQL admission, policy/plan CAS, protected
references, idempotent reclamation, reader allocation bounds, retained identities
and repeated real dump/restore/rebind cycles past the former four-row ceiling.
They do not establish unlimited history, raw expiry/handover, aggregate RSS/CPU,
million-record throughput or Windows/power-loss acceptance.
