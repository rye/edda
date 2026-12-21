# Explicit private SQL login enrollment

`runtime commander authorize-login` enrolls one distinct PostgreSQL login into
one fixed private Commander capability. Its required profile UUID acknowledges
the configured immutable profile before any role mutation:

```text
eddington catalog --database <dedicated-db> runtime commander authorize-login --login <distinct-login> --capability reader --expected-profile-id <profile-uuid>
```

Capabilities are `ingest`, `reader` and `interest`. Both current and authenticated
session identities must have operator authority. Public and private bound role
names cannot be reused as login identities. Enrollment audits the bound owners,
capabilities and existing candidate before granting membership; it refuses
unsafe grants instead of stripping or repairing them. An unfinished SQL physical
rebind blocks enrollment.

A reused login must be restricted, inheriting and unshared. Elevated attributes,
unrelated role memberships, ADMIN options, delegation grants, private/public
scope crossover and missing effective inheritance are rejected. Explicit object
or ACL dependencies in another database and shared-object dependencies are
rejected. The own-database ACL exception permits separately granted CONNECT;
other own-database privileges still undergo the capability audit. Other
databases' PUBLIC access policies remain an operator responsibility.

Persisted settings are checked independently of the current operator connection.
Applicable global/current-database role settings and database-wide role0
settings must name known `pg_settings` entries with context `user`. Privileged
and unknown extension settings cause refusal. The audit checks setting names
and context without returning or logging values. Existing normal timeout
defaults remain unchanged. New logins receive the documented bounded
database-specific timeouts only after the guards pass; refusal rolls back their
creation and membership together.

This matters for cold connections: a previously assigned
`session_replication_role=replica` can affect an ordinary login even while the
operator's current connection remains in origin mode. The isolated proof reads
that setting from an actual new connection, performs no writes under it and
closes it. The library-setting negative uses an empty value, so the test never
loads a library. Unknown extension settings do not load an extension.

The command creates no password or authentication secret, grants no database
CONNECT, changes no raw/SQL authority, starts no service and selects no default
API backend. Authentication and restored-target access remain separate explicit
operator work. Reusing a safe existing login preserves its settings. Role DDL
and membership remain inside an outer SQLx transaction when supplied; rollback
removes the enrollment. Raw SQL BEGIN contexts are refused before role changes.

Independent actual-role review found and reproduced two gaps before fixes:
shared ACL dependencies for another database were omitted, and applicable
persisted privileged/unknown defaults were omitted. The corrected implementation
is covered by `commander_enrollment_review.rs`:

- Explicit CREATE, CONNECT and TEMPORARY grants on another owned database are
  refused without removing the grant. A real candidate connection demonstrates
  foreign schema creation inside a rolled-back probe. Own-database CONNECT is
  a positive control.
- A real ordinary session switches to a granted superuser role. Enrollment
  still refuses because its authenticated session lacks operator authority.
- Global/current-database replica defaults, an empty privileged library default
  and an unknown extension setting are refused without changing role state;
  safe existing timeout defaults are reused exactly.
- Database-wide replica/library defaults refuse a fresh candidate and leave no
  new login or membership behind.

The main `commander_enrollment.rs` tests additionally cover all three real login
capabilities, idempotent reuse, role aliases, unsafe memberships and grants,
NOINHERIT/ADMIN options, raw and SQLx outer transactions, absent password
material and unchanged database access/authority. Tests use generated databases
and synthetic roles in self-owned PostgreSQL clusters. No live enrollment,
credential or service is changed.

```text
cargo test -p edd-runtime --test commander_enrollment --test commander_enrollment_review -- --include-ignored
```
