# Offline prepared Commander recovery

Format3 extends the bounded offline backup with an explicitly prepared
Commander23/24/27 authority. It retains the original canonical raw archive,
SQL artifact/index/receipt metadata, bounded generations/checkpoints, immutable
profile, four private role bindings and `.commander-authority` marker. It does
not activate a restored API. The normal
[trusted-bundle and offline boundary](BACKUP-RESTORE.md) applies.

With [several commanders](COMMANDER-DATABASE.md#back-up-and-restore) all of this applies
to each one, and every one must be prepared before a capture. The bundle then has format 6
and one archive for each commander.

Capture refuses a Commander schema without the complete prepared marker/SQL
binding. There is no fallback to the legacy filesystem profile. It requires the
existing raw `store.lock`, the Commander transaction fence, no other database
clients or online writer session, no SQL pending receipt, no filesystem receipt
intent and no unfinished marker/raw publication scratch. The exact receipt,
hashed prefix and highest sequence must agree with the active compatible
checkpoint. Source private identities are inert NOLOGIN roles. The legacy
public-reader LOGIN exception remains supported; separately enrolled service
logins require the explicit source-only authorization described below.

The owning Commander audit reads one bounded artifact and pages at most256 SQL
locators at a time. It verifies every raw record against artifact/index identity,
hash, ordinal and prefix, plus exact receipt extent, profile/authority binding,
all generations (at most4) and decoded bounded checkpoints. Migration23/24/27
checksums are recorded separately from the public migration inventory. Snapshot
digests contain no raw values or paths. Actual file/record/byte/time limits come
from `BackupLimits` and are also constrained by the frozen profile. This proves
the small tested slice, not a full-scale backup benchmark.

Copy validation runs against the same exported SQL snapshot. The unpublished
copy receives an exclusively created temporary lock and exact private quarantine
marker. An explicit marked audit must equal the source snapshot before those two
owned temporary files are removed and the bundle is published. This binds copied
raw bytes to the SQL snapshot without treating a copied physical identity as
active. An optional private journal mirror is checked exactly as before. Only
when that mirror exists is a legacy bounded `ArchiveIndex` constructed; that adds
a linear record map within the configured maximum (default100,000, hard1,000,000),
and does not imply constant-memory mirror validation.

Restore verifies ten distinct public/private identities, creates or accepts only
inert target NOLOGIN roles and retains ownership/ACLs by those names. It does not
copy service logins, memberships, passwords or credentials. PUBLIC and all ten
bound roles lose target database CONNECT before raw publication or SQL restore;
database-wide access/property TOC entries remain excluded. Default capture
refuses source database ACL grants to unrelated service logins, even when they
grant only CONNECT. The [explicit format4 capture path](BACKUP-SERVICE-CONNECT.md)
audits a bounded profile-bound list of existing services and permits only their
nondelegating CONNECT grants on the source. It preserves source grants and does
not widen target owner, object ACL or access allowlists.

Postflight compares the entire Commander snapshot, exact marker and optional
mirror while the restored directory carries the command's exact quarantine
marker. The copied source physical root/lock identity may differ only in this
explicit marked audit. Success reports `restored_commander_quarantined`,
`commander_rebind_required=true`, `quarantine_marker_retained=true` and
`activated=false`. It preserves `.restore-incomplete`; both online authority and
legacy readers refuse that input. No physical rebind, source-generation change,
CONNECT grant or service startup occurs. A separate operator CAS/rebind and
downstream-generation recovery contract is still needed before activation.

Wrong role aliases fail before raw publication. Any tool, ownership or snapshot
postflight failure retains target CONNECT closure and durable raw quarantine.
Failed targets are not deleted or reused automatically. A fully verified source
marker is preserved byte-for-byte; copying it is never permission to serve a new
physical archive.

The isolated integration proof covers real scoped writer receipt/tick activity,
SQL pending-receipt and filesystem-scratch refusal, two source/target pairs with
and without a private mirror, embedded NUL source identity, CRLF and unsigned64
values, exact checkpoint/receipt/progress and projection equality, all ten target
roles, source reader LOGIN containment, no copied writer login, role-alias
refusal, changed snapshot failure and durable quarantine. All tests use generated
databases and owned private archives; no live data or service is changed.

```text
cargo test -p edd-runtime --test backup_commander -- --include-ignored
```

The [full copied-history SQL recovery harness](JOURNAL-SQL-REPLAY.md) now also
passes 33,369 actual copied records through backup, closed quarantine restore,
physical rebind and one generated post-restore delta. Exact checkpoint bytes
(including body receipts), every raw artifact and all ten inert target roles are
verified. The harness additionally verifies explicit source-only service CONNECT
capture. Million-record, pressure, Windows and power-loss acceptance remain open.
