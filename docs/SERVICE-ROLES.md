# Restricted SQL services

`edda-runtime` composes migration and credential checks. Catalog migration 0012
owns bounded retention functions, ingestion 0013 owns expiring job-interest
functions, cache 0014 owns policy-checked service functions, and runtime 0015
records one immutable role-name binding. Cache migration 0016 adds explicit
audited operator adoption of an interest generation. Catalog 0017 and ingestion
0018 close the leased importer path, 0019 fences unexpected interest generations,
and 0020/0021 enforce explicit resource admission. Migrations are checksummed and applied
in component dependency order; numeric version is an identity, not an ordering
claim. Migration 0002 remains the separately installed private journal mirror.

Cache and importer profiles are verified with real restricted PostgreSQL logins,
including public merge, forced-constraint attempts and process interruption.
See [LEASED-IMPORT-PORTS.md](LEASED-IMPORT-PORTS.md) for the bounded merge and plain
COMMIT contract. The separate [commander profile](COMMANDER-CHECKPOINTS.md)
provides an explicit-only private SQL API with bounded receipt recovery and
separate ingest/read/interest pools. [Private SQL login enrollment](COMMANDER-ENROLLMENT.md)
is a separate operator command; collector handover and credential rotation remain
open. These tests do not
configure live roles or services.

## Ownership and capabilities

| Role | Capability |
|---|---|
| `edda_catalog_owner` | NOLOGIN owner of public catalog, public read views and private retention functions |
| `edda_ingestion_owner` | NOLOGIN owner of source/job relations and functions |
| `edda_cache_owner` | NOLOGIN owner of private policy/interest/demand relations and functions |
| `edda_cache_runtime` | NOLOGIN capability: bounded demand writes, minimum interest acceptance, server-computed protection, admitted jobs, saved-plan execution |
| `edda_importer_runtime` | NOLOGIN capability: bounded source/job state and catalog-owned leased import functions; no direct public-table mutation |
| `edda_material_reader` | Public SELECT only; an existing restricted reader login can be preserved |

The cache login cannot write public catalog tables or read source paths, raw
journals, inventory or arbitrary commander state. Policy and pins remain
operator-owned. It cannot supply an arbitrary guard list, bypass configured
eviction permission, call raw ingestion admission, delete permanent identities,
or assume an owner role. RLS restricts minimum interest to the configured
commander. Demand triggers validate immutable frozen policy/scope and resource
budgets even if a runtime caller bypasses its Rust repository. Enrollment and
startup check effective table and column privileges, including dormant private
read grants that lack schema USAGE; allowed schema access cannot revive an old
source-path grant unnoticed.

Startup also audits the bound NOLOGIN capability directly, including its
attributes and complete privileges. A non-inheriting membership can still allow
`SET ROLE`; checking only the login's effective grants misses that access.
Managed owners must remain unshared, without outgoing memberships or elevated
attributes or privileged/delegating parameter grants. Enrollment checks the
bound capability and owners before creating or granting a login. Failed startup
verification restores its transaction-local metadata
settings before returning the connection. Public and private commander profiles
cannot reuse one another's bound identities, whichever is configured first.

The importer submits bounded original bytes and normalized records through a
private session. SQL verifies hashes, scope, source/tier, projection parity and
the exact current job/fence/deadline before public publication. Deferred checks
also reject incomplete or stale work at outer COMMIT. Arbitrary SQL updates,
unleased imports and forged completion receipts remain denied. The final
deadline check is inside COMMIT; it cannot guarantee the later WAL flush or
client acknowledgement arrives before that deadline.

Cross-owner functions have fixed `pg_catalog, pg_temp` search paths, qualified
relations, bounded arguments and revoked PUBLIC execution. Their owners cannot
log in and have no cluster administration attributes. The cache-owned guard
function reads pins, current persisted interest and active leases itself under
the writer lock; its caller cannot choose the protected set. Interest, pin,
policy and lease changes invalidate guards transactionally.

## Explicit operator setup

These commands illustrate setup; they do not run automatically when a service
starts. Use the dedicated Edda database and migration credentials:

```sh
cargo run --quiet -p edda-catalog-cli -- runtime migrate
cargo run --quiet -p edda-catalog-cli -- runtime configure-roles
cargo run --quiet -p edda-catalog-cli -- runtime role-status
```

Configuration transfers only managed schemas/objects to scoped owners, revokes
PUBLIC access to managed private objects and PUBLIC CREATE in the dedicated
database, then installs explicit capability grants. Repeated setup is verified;
changing bound role names in place is refused. Optional `--role-file` accepts
six distinct bounded `edda_` identifiers. Existing unsafe roles are rejected,
not silently stripped of unrelated cluster privileges.

Login enrollment is a separate explicit operation:

```sh
cargo run --quiet -p edda-catalog-cli -- runtime authorize-login \
  --login edda_cache_service --capability cache
```

It creates or verifies a restricted login and grants only the chosen capability.
It does not set, read or print a password or change `pg_hba.conf`; authentication
remains an operator deployment choice. It rejects owner/capability aliases,
elevated logins, unrelated memberships and unsafe existing private/write access.
No live service login was enrolled for this increment.

Existing public-role installations are audited before migrations or blanket
PUBLIC revocations can alter them. The [legacy upgrade proof](SERVICE-UPGRADE-REVIEW.md)
verifies supported old profiles and refuses dormant private grants or missing
installed ports without silently repairing ACLs. Metadata helpers refuse an
untracked literal `BEGIN`; nested SQLx transactions retain caller rollback.
Top-level backup/restore requires its own idle connection because external
dump/restore tools need independently committed preparation.

`edda-cache-controller` and `edda-import-work work` verify current and session identity, capability
membership, prohibited privileges, definer ownership and search paths before
binding. An operator connection fails closed by default. The explicit
`--allow-operator-credentials-for-development` bypass is for isolated development
only. Request handlers never migrate schemas or configure roles.

## Evidence

```sh
cargo test -p edda-runtime --test roles -- --include-ignored
cargo test -p edda-runtime --test service_capability_review --test commander_review -- --ignored
cargo test -p edda-runtime --test importer --test importer_bounds --test commit_boundary -- --include-ignored
cargo test -p edda-cache-controller --test service -- --ignored
cargo test -p edda-importer --test recovery -- --ignored
cargo test -p edda-mcp-server --test hydration -- --ignored
```

Tests create a disposable database and unique managed roles, use actual separate
login connections, then remove only those test resources. They verify allowed
admission/eviction, denied private reads/permanent writes/owner assumptions,
forged budgets and guard replacement, temporary-object/search-path attacks,
RLS, stale plans and disabled execution. The real controller process refuses
operator startup, preserves durable intent across graceful restart and rolls
back admission after a confirmed in-flight process kill. This proves controller
recovery. The restricted importer process proof additionally verifies SIGINT,
kill, natural lease expiry and a newer-fence retry. Isolated database recovery
has separate evidence in `edda-runtime/tests/database_recovery.rs`; consistent
backup/restore is a separate acceptance boundary.
