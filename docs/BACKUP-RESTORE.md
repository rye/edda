# Quiesced bounded-core backup and restore

The Rust runtime operator can capture the current bounded catalogue/job/cache core and one filesystem journal authority as an offline recovery bundle. It does not stop services, replace databases or archives, restore credentials, enroll logins or activate services. It supports the legacy filesystem authority and an explicitly prepared Commander23/24/27 SQL profile. The latter restores into durable quarantine pending a separate physical-identity rebind contract; it cannot yet be activated by this command. Online backup, multiple historic raw authorities and external tablespaces/WAL volumes require separate contracts. BroadScan22 progress is supported with explicit restore-review migration26; unfinished scans remain inactive until reviewed. See [Broad recovery](BACKUP-BROAD-RECOVERY.md) and [Commander recovery](BACKUP-COMMANDER-RECOVERY.md).

Only use trusted, locally produced bundles. Hashes detect corruption and inconsistent files; they do not authenticate a maliciously replaced bundle. PostgreSQL restores execute stored SQL. This implementation is not an untrusted-archive sandbox. PostgreSQL documents [custom archives and exported snapshots](https://www.postgresql.org/docs/18/app-pgdump.html) and [transactional restores and stored-code risks](https://www.postgresql.org/docs/18/app-pgrestore.html).

## Capture boundary

The caller explicitly attests an untunneled same-host Unix socket and supplies a local PostgreSQL binary directory. The operator verifies the socket/cluster identity, matching tool/server major versions and direct operator identity. Ambient startup options are refused; child environments are cleared, connections do not prompt for passwords, and child time/output limits are enforced. Endpoint verification currently requires passwordless local operator authentication. No network/installation fallback exists.

Capture takes the existing raw archive's `store.lock` exclusively. An active journal server, other connected database clients, unexpired importer leases/running attempts or outstanding acquisition reservations cause refusal. The operator never terminates them. It pins a repeatable-read, read-only exported database snapshot while holding the shared writer lock, validates role configuration, and checks that the optional private SQL mirror's contiguous facts exactly match the locked archive. Another enrolled SQL stream is refused because this first slice cannot silently omit that stream's filesystem authority.

The bundle contains a custom-format whole dedicated-database dump with ownership and object ACLs retained. It includes permanent IDs, retained detail/provenance, policy/migration versions, demand/job/attempt history, fences/completed receipts and the optional private raw mirror. The raw archive copy contains enrollment identity, legacy `records`, immutable `batches` and optional `processing.jsonl` metadata. Raw bytes, CRLF, unknown/malformed payloads, unsigned IDs and receipt identity remain exact. Processing metadata is derived and is rebuilt by the journal server after restart.

Only the known archive layout is accepted. Unexpected files, temporary leftovers, symlinks, hard links, unsafe paths, changes during copying and excessive counts/bytes cause refusal. The operator never cleans an existing source archive. It writes a fresh private staging directory, hashes bounded streams, syncs files/directories and publishes a new bundle without replacing an existing path. Temporary cleanup is restricted to directories it created itself.

## Restore quarantine and ownership

Restore requires an explicit empty generated database (`edd_restore_` or the legacy `edda_restore_` plus 32 hexadecimal characters; disposable tests use `edd_test_` plus the same suffix) and a nonexistent raw output directory. It refuses existing objects or other database clients. Source and target PostgreSQL major versions and existing operator names must match. It never creates the operator login.

Only the six public bound owner/capability names, plus the four separately bound Commander identities when that profile is present, are precreated or verified. All names must be distinct across the profiles. Each target role must be inert `NOLOGIN`, with no privileged attributes, parent membership or stored role startup settings. A legacy source public reader may have `LOGIN`; the target receives that ACL name as `NOLOGIN`. An existing target reader login is refused rather than globally modified. No passwords, unrelated global roles, service memberships or role credentials are copied.

Object ownership and ACL inventories are bounded to the operator, bound roles, `PUBLIC` and PostgreSQL's database-owner pseudo-role. Managed definer owners/search paths, grants and the configured-commander RLS policy are checked without repairing them. Unsupported namespaces/extensions, foreign servers/mappings, replication objects, event triggers, large objects and external tablespaces are refused.

Before publication or SQL restore, target `CONNECT` access is revoked from `PUBLIC` and all bound roles and committed. Database-wide creation/property/ACL/comment/security-label TOC entries are excluded, so source database settings/names/access cannot replace the target boundary. `pg_restore` retains ownership/object ACLs and runs with `--single-transaction --exit-on-error`, without `--clean`, `--create`, `--no-owner` or `--no-acl`.

The fresh raw directory is published with a synced `.restore-incomplete` marker and its store lock held. The journal server and private archive projector refuse marked input. A failed tool, audit or postflight leaves the marker and private restored files in place for explicit operator recovery; it never deletes the failed target or retries into existing data. A successful legacy restore verifies migrations, catalogue checkpoint, role/grant boundaries, raw/mirror hashes and input membership, then removes/syncs the marker. A successful Commander restore deliberately retains it because the copied authority still names the source physical root and lock. Both databases remain offline to services.

Prepared source files are not included. The ingestion-owned recovery port invalidates old filesystem observations and marks available prepared paths missing, retaining references/digests/scopes and completed receipts. Expired leases follow monotonic fenced recovery rather than resetting their fences. Unexpired leases/reservations remain a refusal. Missing source bytes mean safe waiting, not an implied redownload or loss of public identity.

Format2 and format3 bundles also validate a bounded digest of private Broad plans/progress.
Restore preserves completed EOF history, fences/rotates unfinished execution
identities, and requires explicit target resource-policy review before resume.
Frozen selection/limits/hash and committed prefixes are preserved. Legacy
format1 bundles remain readable when Broad progress is empty, including old22
schemas; restore performs no implicit migration. Catalog25's strict whole-body
projection and its evidence hashes are retained with the database snapshot.
New captures use format3; legacy format1/2 bundles remain readable within their
original authority scope. A present Commander schema is accepted only with its
fully prepared matching SQL/filesystem authority and explicit format3 snapshot.

## Capacity and activation limits

Default finite bounds are: 256 MiB source database, 128 MiB dump, 64 MiB raw archive, 16 MiB per archive file, 4,096 files, 100,000 raw records and a 60-second tool deadline. A bounded JSON limits file can select larger supported values. These defaults describe the tested small slice, not evidence that a full-scale 32–64 GB restore has passed.

Before writes, actual available space is sampled on canonical private output/staging parents. The reservation includes declared maximum dump/raw bytes, 8 MiB manifest allowance, 1 MiB diagnostics and a default 64 MiB free margin. Restore also checks its attested PostgreSQL data volume using source database bytes times a bounded expansion factor (default four) plus margin. Requirements are summed when both locations share a device. Compressed dump size is not substituted for database expansion. Unknown/low headroom refuses before publication/restore. These are advisory observations/estimates, not an OS quota or a promise about all future WAL/index-build growth.

Activation is a separate operator action. For a legacy restore, review the target host/resource policy and paths, reverify any prepared sources, then explicitly grant required target database `CONNECT` rights and enroll service logins. In particular, the `NOLOGIN` ingestion owner needs metadata `CONNECT` before its database-size admission function can run. The existing `authorize-login` command alone assumes database access already exists and does not open this quarantined target. Commander activation additionally requires a separately reviewed physical rebind port, which this slice does not provide; do not remove its quarantine marker as an activation shortcut. Credentials remain in independent secret facilities. No restore command performs these activation steps.

The server can reconstruct acknowledged journal state from the restored raw authority without collector re-upload. Unacknowledged collector spool/journal files and unrelated external secret/configuration files are outside this server recovery bundle.

## Operator entry points

Use the existing `eddington catalog --database <dedicated-name> runtime backup` or `runtime restore` subcommand. Both require `--pg-bin-dir`, `--pg-socket-dir` and `--same-host-untunneled-unix-socket`. Backup additionally requires `--archive-dir` and a new `--output-dir`; restore requires `--bundle-dir` and a new `--archive-dir`. Optional `--limits-file` is a bounded `BackupLimits` JSON document. Output parents must already be private directories. Never pass a password in these arguments.

If the database holds [several commanders](COMMANDER-DATABASE.md#back-up-and-restore), both take `--commander-archive ID=DIRECTORY` for each commander instead of `--archive-dir`.

## Evidence

Tests use only self-owned isolated PostgreSQL clusters, generated databases, private synthetic archives and owned loopback API children. They never back up live user data or stop user services. Coverage includes:

- complete persisted job receipt/fence, stable public identity/material/coverage queries, expired lease advancement and missing-source pause;
- exact private SQL bytes/checkpoint and filesystem enrollment/raw metadata, including malformed/NUL/CRLF/large unsigned values;
- actual journal API state rebuild (material inventory 15) with an exact duplicate receipt and no repeated delta;
- configured RLS, original definer owners, preserved `PUBLIC EXECUTE` denial, legacy reader login containment and closed target access;
- source database ACL/property TOC variation and durable failed-postflight quarantine;
- interrupted Broad checkpoint/complete-history restoration, pure operator review CAS, source re-verification and real zero-replay resume without duplicated detail;
- prepared Commander SQL/raw/authority snapshot equality, real scoped writer append, NUL file identity and large unsigned values, optional private mirror, all ten inert restored identities, pending receipt/scratch refusal and retained physical-identity quarantine;
- active archive/client/lease refusal, nonempty target refusal, byte/headroom bounds, corrupt hashes, path traversal and symlink input refusal.

```text
cargo build -p eddington
cargo test -p edd-runtime --test backup --test backup_review --test backup_broad --test backup_commander -- --include-ignored
cargo test -p edd-ingest-api incomplete_restore_marker_refuses_store_open_without_touching_raw
```
