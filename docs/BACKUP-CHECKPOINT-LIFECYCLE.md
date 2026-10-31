# Checkpoint lifecycle backup evidence

An explicitly configured migration30 authority uses Commander snapshot
version2 inside the existing format3 recovery bundle. The snapshot records the
finite generation policy, total generation metadata, resident generation count
and pruned checkpoint count, plus the complete generation/checkpoint digest.
Earlier Commander snapshot version1 keeps its original four-generation boundary
and remains readable. Restore performs no implicit lifecycle upgrade.

Payload reclamation removes only explicitly selected retired checkpoint bytes.
Generation identities, versions, creation metadata, processed prefixes, state
hashes, declared original lengths and interest metadata remain. The active
checkpoint and generations referenced by the latest physical rebind are
protected. Canonical enrollment/raw files, artifact/index metadata and exact
receipt facts remain authoritative and are never reclaimed by this policy.

The operator first installs lifecycle support explicitly on a prepared archive.
Configuration requires the current authority/checkpoint/policy fence. Planning
and executing a reclaim uses the same frozen acknowledgement. There is no
automatic pruning, archive cleanup, metadata deletion, policy expansion or
service activation. Resident capacity remains at most4; configured metadata
capacity remains finite, at most128. The integration proof chooses metadata8.

`backup_lifecycle.rs` runs five real PostgreSQL custom dump/restore cycles in
self-owned clusters:

1. Start with two acknowledged raw records, inventory13 and one generation.
   Install migration30 explicitly, preserving its initial resident4/metadata4
   policy. Three backup/restore/rebind cycles reach four resident generations.
2. Acknowledge the current fence and configure resident4/metadata8. Plan and
   reclaim the two oldest eligible retired payloads. Their hashes, original
   lengths and all other checkpoint metadata stay byte-for-byte equivalent;
   only payload bytes and the payload-state marker change.
3. Capture Commander snapshot2 with two pruned payloads. Restore to a new empty
   database and raw directory with CONNECT closed and durable quarantine.
   Explicit rebind creates generation5, retaining the pruned history and keeping
   resident usage within4. One new material delta changes13 to15.
4. Back up the five-row history again, including the historical rebind proof
   and newer raw/checkpoint data. Restore/rebind creates generation6. A later
   delta changes15 to18. Repeating each reduction step adds no duplicate delta.

Each cycle independently compares canonical filesystem hashes, raw/index and
artifact rows, receipt extents/progress, retained generation identity/version
metadata and every old checkpoint row. Quarantined input refuses online open
before rebind. Each rebind gets a fresh authority and source-generation epoch.
All ten owner/capability roles remain NOLOGIN, database CONNECT remains closed
and no credentials, logins or services are activated.

The original cache projection is carried through all recoveries. Updating it
from generation1 to generation6 returns `reconciliation_required`, keeps the old
projection frozen and refuses protection recertification. Checkpoint lifecycle
does not silently adopt a different private source generation.

The existing `backup_rebind.rs` proof remains unchanged and separately passes
with legacy Commander snapshot1, including post-rebind append and another
backup/restore. Both proofs use bounded synthetic raw input and existing local
PostgreSQL tools. They do not establish full-scale history throughput, power-loss
durability, Windows behavior or physical resource quotas. No live database,
archive, policy, credential or service is changed.

```text
cargo test -p edda-runtime --test backup_lifecycle --test backup_rebind -- --include-ignored
```
