# Optional commander metadata and replay checkpoints

Status: verified operator foundation with an explicitly selected SQL API branch.
The default ingestion API still uses its filesystem Store. Pure reduction and
checkpoint encoding now live in `edd-commander-state`, reexported through
`edd-commander`; archive codecs live in `edd-journal-archive`. The optional SQL
branch passes real HTTP/audience/recovery proofs. No live migration, role,
credential, raw archive or server setting was changed by these proofs.

The immutable filesystem archive remains the single canonical raw-content and
receipt/replay authority. Migration 23 records sequence/event IDs, hashes and
relative artifact locators in `edda_commander`; it never copies journal lines or
payloads into SQL. The optional `edda_private` raw mirror remains a separate,
nonauthoritative legacy workflow. Nothing here expires or removes either raw
representation or automatically changes that workflow.

Migration 24 provides a separate immutable profile and four NOLOGIN identities.
The existing six public-service identities and their binding are unchanged.
These migrations run only through explicit commander setup, not the default
runtime migration command. [Backup format3](BACKUP-COMMANDER-RECOVERY.md) now
integrates the private profile, owners and replay metadata, with CONNECT-closed
restore and a separate [physical authority rebind](COMMANDER-REBIND.md).

| Capability | Granted access |
| --- | --- |
| `edda_cmd_owner` | Owns the private schema and fixed-path closed functions; cannot log in or be inherited by a service. |
| `edda_cmd_ingest` | Bounded metadata indexing/paging, receipt-prefix progress, active checkpoint writes and its configured profile; normalized active state only. |
| `edda_cmd_reader` | The fixed configured commander's normalized active checkpoint view. No raw index, artifact locator or raw mirror access. |
| `edda_cmd_interest` | The fixed configured commander's generation/revision, confirmed position, source times and incomplete-prefix flag. No context blob, inventory, transport identities or locators. |

Setup creates no LOGIN, password, API token or enrollment. Services authenticate
with distinct restricted logins. A separate explicit
[Rust enrollment command](COMMANDER-ENROLLMENT.md) binds those logins without
passwords, CONNECT grants or service activation. Startup audits inspect effective direct,
inherited, column, delegation, parameter and schema privileges. They reject
unrelated grants, owner inheritance, LOGIN capabilities and unsupported active
parser/reducer versions. Rejected audits do not strip or repair grants.

## Explicit offline workflow

The existing operator executable composes the workflow:

```text
eddington catalog --database <isolated-edd-db> runtime commander configure --profile-file <private-profile.json> --role-file <private-roles.json>
eddington catalog --database <isolated-edd-db> runtime commander bootstrap --archive-dir <offline-raw-dir> --max-seconds 60
eddington catalog --database <isolated-edd-db> runtime commander new-generation
eddington catalog --database <isolated-edd-db> runtime commander rebuild --archive-dir <offline-raw-dir> --generation-id <new-id> --max-seconds 60
eddington catalog --database <isolated-edd-db> runtime commander activate --generation-id <new-id> [--expected-active <previous-id>]
eddington catalog --database <isolated-edd-db> runtime commander audit
```

Use an explicit operator connection to an isolated dedicated database. A profile
document must supply a nonnil UUID, configured commander/collector/stream,
finite history-record, unique raw-byte, physical archive-byte and artifact
budgets, and all checkpoint byte/cardinality bounds. There are no default
history budgets. The role file supplies `owner`, `ingest`, `reader` and
`interest`; omitting it selects the four names above. Fresh profiles refuse
reused effective global roles and identities from the existing public binding.

Bootstrap and rebuild require the archive's existing exclusive `store.lock`,
matching enrollment, private directory permissions on Unix, regular bounded
artifacts and no `.restore-incomplete` marker. They read legacy single-record
files and version 1 batches without changing, compacting or deleting them.
Uncommitted `.tmp` files are ignored and retained. Unexpected files, conflicting
identities/hashes, unsupported archive formats and capacity failures stop the
operation visibly. The work deadline is cooperative; it cannot interrupt a
blocked filesystem call.

Bootstrap streams one artifact at a time into indexed metadata. Retrying from
the beginning is idempotent. Receipt-prefix advancement and replay pages are
limited to 256 records; a replay page contains at most4 MiB of referenced raw
data. At most one decoded artifact is cached. Artifacts are capped at8 MiB.
Bootstrap marks EOF complete only after its bounded inventory matches the SQL
artifact inventory. An interrupted or conflicting bootstrap cannot certify EOF.

Rebuild starts an inactive generation or resumes its last committed checkpoint.
One transaction commits the applied prefix, capped normalized state blob and
typed minimum-interest fields together. Inventory deltas are applied to the
rebuild state, never added to the live projection. The active state remains
visible until a locked compare-and-swap validates the target blob, raw-prefix
hash, receipt prefix, EOF status and expected prior generation. Retired
generations are retained; the baseline allows at most four generations and does
not silently prune them. Optional [lifecycle30](COMMANDER-CHECKPOINT-LIFECYCLE.md)
adds operator-configured finite metadata capacity and explicit retired-payload
reclamation, preserving raw facts, identities, hashes and protected references.

The normal CLI/runtime supports parser 1/reducer 1. It refuses future declarations
rather than interpreting or writing their state with old code. A separate
trusted Rust parser-callback API exists for operator simulations and tests; its
custom semantics are not a supported deployed parser upgrade. SQL cannot attest
which binary or parser produced arbitrary private checkpoint bytes.

## Integrity and remaining work

Canonical checkpoint JSON is stored as capped bytes with a SHA-256 checksum,
preserving unsigned counts and escaped NUL without PostgreSQL JSONB conversion.
Encoding stops at the configured byte limit, at most1 MiB. Decoding checks the
byte envelope/hash and finite normalized state/cardinalities. Typed interest is
stored separately in the same transaction; fixed views derive commander identity
and generation rather than accepting a caller-selected commander.

These hashes detect corruption and mismatched raw prefixes. They are not
signatures, a hostile-administrator defense, or authentication of arbitrary
Rust checkpoint semantics. SQL indexing trusts the private writer to have
durably stored the referenced filesystem artifact. Offline bootstrap/replay
verifies that correspondence by reading and hashing the files.

The default Store's history-sized maps and startup replay remain unchanged.
Optional migration27 adds the receipt/authority core and explicit asynchronous
API branch below; no default/live authority was switched. Scoped SQL enrollment,
consistent backups and bounded derived-payload lifecycle now have separate
acceptance. Collector handover, raw budget-policy revision and aborting abandoned
builds remain open. This increment does not
measure million-record throughput, aggregate RSS/CPU, Windows durability,
encryption/OS credential facilities, or physical disk quotas. It does not emit
SSE or speech during replay and introduces no public-catalog writes.

Acceptance:

```text
cargo test -p edd-commander
cargo test -p edd-commander -- --ignored
cargo test -p edd-runtime --test commander_profile -- --ignored
cargo test -p edd-ingest-api --lib
```

The isolated proof uses 305 mixed legacy/batch records, a checkpoint interruption
after 256, exact 49-record resume, corrected inactive generation/CAS activation,
NUL/unsigned fidelity, unchanged raw bytes and explicit overflow refusal. The
restricted-login proof verifies the four scopes, dormant grants, unrelated
views, immutable identity, version refusal and absence of private-to-public
promotion. These samples establish the stated bounded foundation, not the
remaining deployment and scale acceptance.

## Optional online receipt core (migration27)

`runtime commander prepare-api --archive-dir ... --max-seconds 60` is an explicit
offline operation after a compatible active generation exists. It owns
`store.lock`, repeats complete bounded inventory/hash/checkpoint validation,
refuses unpublished legacy scratch and incomplete-restore markers, then publishes
a private no-replace `.commander-authority` marker before committing the immutable
SQL authority binding. A failed SQL bind leaves the marker in place so legacy
Store cannot resume writes. An explicit retry requires the exact same profile,
generation and raw proof; it never replaces conflicting markers. Legacy Store
checks authority both before and after acquiring its lock, closing the handover
race. Once bound, SQL generation activation is refused until a separate audited
authority-rebind contract exists.

The marker and SQL binding also record the root and lock file's Unix device/inode
identity. An archive copied to different inodes cannot take over the same authority
after an old process disconnects. A database-session advisory fence `734781944` excludes
another writer even when it uses a different filesystem lock. Online write ports
check the current backend owns that fence under the shared `734781943` transaction
lock. `OnlineArchive::close` releases it explicitly; dropping without closing
leaves it fenced until that physical SQL connection ends. These checks protect
cooperative scoped clients and accidental copies; a trusted filesystem/SQL
administrator can still alter storage or arbitrary checkpoint semantics.

`OnlineArchive` owns that lock for its entire lifetime and reads only fixed
enrollment/authority plus one bounded recovery intent at startup. A receipt first
commits its SQL token and at most256 locator facts, making minimal interest report
uncertainty. It then syncs one matching metadata-only filesystem intent, publishes
and syncs one immutable raw artifact (at most8 MiB stored/4 MiB logical), commits
SQL metadata and clears/syncs only the metadata intent. SQL write ports require
`synchronous_commit=on`; the Rust path sets it locally and refuses a server with
fsync/full-page writes disabled or recovery mode active. No successful receipt is
issued before both content and metadata are durable. SQL still trusts the scoped
private writer's claim about filesystem existence; it cannot inspect or certify
arbitrary files through those ports.

Recovery examines only the single pending descriptor and referenced artifact.
Present matching raw bytes are committed idempotently. Absent raw bytes allow
only unacknowledged preparation to abort. A committed token disambiguates a lost
COMMIT acknowledgment before clearing the metadata intent. Corrupt/conflicting
raw, mismatched intents or unfinished deterministic publication scratch are
retained and fail closed for explicit recovery; there is no raw deletion,
overwrite, silent fallback or repeated random-scratch accumulation. Authoritative
raw remains exclusively in the filesystem archive.

Exact receipt progress uses SQL-owned disjoint sequence intervals, capped at
100000, with indexed adjacent merges for each at most256-record batch. Closing a
large gap therefore does not scan/reduce history before acknowledgment. Hash and
applied cursors advance in separate at most256-record/4 MiB steps. Interest and
private context mark either pending receipt or reduction lag incomplete. Logical
record/artifact/byte counters remain finite; these are not physical filesystem
quotas, free-space/RSS measurements or an adjustable live capacity policy.

[Several commanders](COMMANDER-DATABASE.md) can share the database after an explicit
upgrade. Both advisory locks are then separate for each commander, and everything above
applies to each commander alone.

## Explicit SQL API branch

`eddington ingest-api --commander-sql-config /private/sql-api.json` selects the optional
branch alongside the existing data directory, commander/collector IDs and three
HTTP audience credential files. The config must be a private regular file without
symlinks/hard links, at most 16 KiB. Its JSON fields are:

```text
version: 1
authority: complete ApiAuthority object returned by prepare-api, unchanged
socket_dir: absolute local PostgreSQL Unix socket directory
port: explicit PostgreSQL port
database: explicit dedicated Eddington database
writer: { username: dedicated ingest LOGIN, password_file: absolute private file or null }
reader: { username: separate reader LOGIN, password_file: absolute private file or null }
interest: { username: separate interest LOGIN, password_file: absolute private file or null }
```

Password files are independently bounded at 4 KiB; null supplies an empty password
for an explicitly configured local authentication policy. The app never consults
pgpass, refuses inherited `PGOPTIONS`, pins metadata/statement/lock settings and
never provisions roles, changes HBA, migrates schemas or falls back to legacy
authority. This first branch supports local Unix sockets; remote PostgreSQL/TLS
requires separate operator work. SQL login enrollment is an explicit independent
operator command. Transaction
pooling middleware is outside this direct PostgreSQL session contract. Retained
legacy mode remains the default and refuses any authority/quarantine marker.

The writer owns one SQL connection pool slot, one archive lock and a queue of two
bounded requests on a dedicated blocking worker. Upload permits stay in queued
jobs until their receipt work ends even when HTTP disconnects. Durability
acknowledgment uses the exact receipt extent and current applied cursor; it does
not wait for an entire newly closed gap to reduce. An independent bounded tick
drains available contiguous work. Idle recovery checks run at most once per
second; faster steps occur only while contiguous applied work remains.

Private reads use a separate two-connection reader pool; minimum interest uses a
one-connection interest pool with only its fixed DTO view. Each new connection
repeats its fixed-role/authority audit. Private and interest tasks retain their
own two/one permits through HTTP cancellation and a two-second response timeout;
SQL statement/lock/pool waits are independently finite. No writer or controller
call runs inside those read transactions. Retained checkpoint reads remain
available with an explicit gap/pending flag while reduction lags; readiness
reports writer failures separately.

SSE stays live-only. Fanout follows committed checkpoints, excludes all raw facts
at or below the process's startup watermark, and never speaks or replays an old
history. Exploration snapshots clear stale eligibility while incomplete. This
does not establish automatic speech in ChatGPT or any particular voice client.

```text
cargo test -p edd-runtime --test commander_online -- --ignored
cargo test -p edd-runtime --test commander_online_review -- --ignored
```

Owned subprocesses exit at five durability boundaries (SQL prepare, metadata
intent sync, raw sync, SQL commit and intent clear). Restricted-login recovery
proves exactly-once fact indexing and lost-ack confirmation; a suffix through 600
closes immediately when sequence 4 arrives while the hash cursor remains 0, then
bounded ticks converge. Further samples cover immutable failed preparation,
corrupt raw retention, direct interval/index mutation refusal and asynchronous
commit refusal. [API HTTP acceptance](COMMANDER-HTTP-ACCEPTANCE.md) and
[consistent backup authority support](BACKUP-COMMANDER-RECOVERY.md) now pass
isolated process and recovery proofs, including the separate
[five-cycle lifecycle backup](BACKUP-CHECKPOINT-LIFECYCLE.md). Production
activation and platform/scale acceptance remain separate.
