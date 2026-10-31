# Older service-profile upgrade review

`crates/edda-runtime/tests/service_upgrade_review.rs` installs the actual
versioned SQL through migration 15 or 19 into an owned PostgreSQL cluster, with
matching migration checksums. It then binds six conservative roles with public
reads and only already-installed closed capabilities. It does not create a
current schema and delete selected functions to imitate an older installation.

```sh
cargo test -p edda-runtime --test service_upgrade_review -- --ignored
```

The three ignored Unix-only cases establish:

- A healthy migration-19 profile upgrades while newer resource ports are
  initially absent. It preserves a legacy direct reader LOGIN and a permanent
  public system row, installs/grants the current required ports, and passes
  startup audits with actual distinct cache/importer logins and an actual
  legacy-reader query.
- On both migration-15 and migration-19 schemas, an absent allowed function
  produces a NULL OID. That NULL cannot hide an unexpected executable function
  through SQL three-valued logic. Upgrade refuses at the closed-function audit
  before installing any migration and preserves the offending grant. Explicit
  operator revocation permits the later upgrade.
- The older-profile preflight still requires grants for functions that are
  already installed. It refuses missing grants and direct public column writes
  without silently restoring/revoking them or installing migrations. Explicit
  operator correction permits setup afterward.

This is an older-schema compatibility and safety proof, not a reconstruction of
an unavailable historical setup binary. In particular, migration-15 importer
publication rights predate the later leased-import ports. An actual installation
with broad rights outside today's boundary requires explicit operator review;
the test does not declare those rights healthy or migrate them silently.

The tests cover the existing-profile preflight's allowance for not-yet-installed
ports. Ordinary startup and post-upgrade audits continue requiring the complete
current set. No live database, service, account, credential or source is used.
