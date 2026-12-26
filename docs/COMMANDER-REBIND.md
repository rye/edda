# Quarantined commander authority rebind

Migration28 is an explicit offline restore step. A commander backup restores its
original SQL/marker authority into a different physical directory and keeps
`.restore-incomplete`. The rebind operation verifies that restored archive, then
establishes a fresh physical authority and generation epoch. Default API startup
and ordinary restore never invoke it.

Use the original `manifest.commander.authority` object from the trusted backup as
the expected-authority document. Retain it separately: the target's authority
marker changes during the operation and is not a substitute for that expectation
when resuming. The backup ID must match the exact existing
`edda-restore-v1:<backup-id>\n` quarantine marker.

```text
eddington catalog --database <restored-database> runtime commander rebind-physical \
  --archive-dir <restored-private-directory> \
  --expected-authority-file <original-authority.json> \
  --expected-backup-id <backup-uuid> \
  --limits-file <explicit-limits.json>
```

The authority document names the commander, so this command needs no `--commander`
if the database holds [several](COMMANDER-DATABASE.md). Each one is rebound alone.

The limits document has four required fields: `max_files`, `max_records`,
`max_archive_bytes` and `max_seconds`. They have no production defaults. Supported
operator audit maxima are 32,768 files, 1,000,000 records, 128 GiB and 60 seconds.
All four limits must be positive.
The limits cover metadata files as well as raw artifacts; leave room for the
bounded rebind intent. Changing an audit limit on retry does not change any
frozen identity, record, checkpoint or prospective token.

The canonical Rust entry points are
`edd_runtime::rebind_commander_physical[_with_hook]`. They audit immutable role
bindings, owners, effective permissions and current/session operator authority
before migration or filesystem publication. Operator SQL ports are invoker
functions with no service grants; the operator must already possess the required
underlying SQL privileges. There is no automatic escalation or role repair.

The operation requires an idle, stable PostgreSQL backend. It rejects both SQLx
transactions and raw `BEGIN` before the role audit: two separate read-only
queries must observe exactly one own exclusive virtual-XID lock, the same backend
PID and different virtual transaction IDs. The probe assigns no global XID,
commits none of the caller's work and preserves the caller's search path.
Missing or ambiguous metadata fails closed. Transaction-pooling middleware is
outside this session contract.

With several commanders both fences below have a key for each commander.

The raw `store.lock` and database-session fence `734781944` remain held throughout
an attempt. SQL phases use transaction fence `734781943`, bounded lock/statement
waits and synchronous durable commits. Caller-owned session-lock levels are
preserved. A full archive/index/extent/checkpoint audit must pass while the exact
quarantine marker is present. A four-generation history is refused before
installing migration 28 or publishing a new intent; no retired identity is deleted to make
room.

One metadata-only filesystem intent (at most 16 KiB) and one bounded SQL receipt
freeze the original and prospective authorities, checkpoint hash, raw prefix,
counts, role/profile fingerprints and quarantine hash. Retrying uses the same
operation, authority and generation UUIDs. The durable phases are:

1. Sync the frozen filesystem intent.
2. Commit the SQL preparation.
3. Atomically clone the verified checkpoint into one new generation, retire the
   previous generation and change SQL authority/physical identity.
4. Replace only the matching old authority marker and sync it.
5. Repeat the full audit against the new marker and verify identical raw prefix,
   counts and checkpoint bytes; record SQL verification.
6. Clear and sync the metadata intent.
7. Remove only the exact quarantine marker and sync the directory.

No raw delta is replayed during the transition. Commander/collector/stream
identities and raw facts are part of the compare-and-swap proof. Both authority
and generation UUIDs rotate; the minimum-interest source-generation hash changes
even when its numeric revision remains the same. Existing cache consumers must
record a pending generation and require their separate explicit adoption step.
An old root, token or API configuration cannot reconnect as the new authority.

Unknown commit outcomes and completed retries use the same SQL receipt. A retry
after quarantine removal confirms the matching SQL/physical authority and
returns that operation's historical receipt without creating another generation.
Reserved authority-metadata scratch containing a known byte prefix can be repaired
from the frozen prospective authority. Corrupt/conflicting intents, unknown
scratch or raw discrepancies remain quarantined; raw artifacts are never
rewritten or removed. Interrupted initial intent publication that has no complete
frozen intent remains an explicit operator recovery case.

Quarantine clearance does not grant `CONNECT`, create or enable a LOGIN, start a
service, change API credentials or adopt cache state. Restored access stays closed
until separate operator activation. The returned authority object is the value
for a deliberately updated SQL API configuration.

Acceptance:

```text
cargo test -p edd-runtime --test commander_rebind -- --ignored
cargo test -p edd-runtime --test commander_rebind_review -- --ignored
cargo test -p edd-runtime --test rebind_transaction -- --ignored
```

Seven owned subprocess exits cover the durable phases, including a partial known
authority-metadata write. The new checkpoint's bytes equal the original; material
inventory stays at 13 through all retries and becomes 15 after one new delta.
Independent tests cover source-generation adoption fencing, stale/wrong
expectations, complete-history capacity refusal, preserved unsafe preexisting
ACLs, actual restricted logins, current/session authority, session-lock ownership
and outer-transaction refusal. These local isolated PostgreSQL samples do not
establish power-loss, Windows, remote-filesystem, million-record throughput or
aggregate RSS/CPU acceptance. Bounded filesystem calls may still outlast the
cooperative deadline if the operating system stalls.
