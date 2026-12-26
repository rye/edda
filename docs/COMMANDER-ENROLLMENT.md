# Explicit private SQL login enrollment

The optional SQL API uses three distinct LOGIN identities, each inheriting one
bound NOLOGIN capability: `ingest`, `reader`, or `interest`. The separate Rust
operator command enrolls those identities after profile setup. Service startup
never enrolls a login, migrates SQL, or repairs grants.

```sh
cargo run --quiet -- catalog runtime commander authorize-login \
  --login edd_private_reader_service --capability reader \
  --expected-profile-id PROFILE_UUID
```

Use the operator connection configured for the catalog CLI. `PROFILE_UUID` is
the exact immutable profile ID returned by `runtime commander audit`; a stale
or different ID is refused. Commands here illustrate a separately authorized
deployment operation. They have not been run against the live installation.

With [several commanders in the database](COMMANDER-DATABASE.md) the profile ID also
chooses the commander. A login that is enrolled for one commander is refused for
another.

Both current and session identities must have database-operator authority.
Enrollment audits every bound private owner/capability before creating or
granting anything. It refuses unfinished SQL physical rebind, public/private
owner or capability aliases, elevated or non-inheriting candidates, unrelated
memberships, ADMIN/delegating grants, other private projections, raw metadata,
and explicit ownership/grant dependencies in other databases. Ambient PUBLIC
policies on other databases remain an operator responsibility. A candidate login cannot itself
have members: granting it access must not enroll an unrelated principal.
Existing unsafe roles and grants are refused without repair, inside one
rollback-safe metadata transaction.

Applicable persisted role/database defaults must name known USERSET parameters.
Privileged or unknown extension defaults are refused before cold-session
activation, without logging their values. [Independent review](COMMANDER-ENROLLMENT-REVIEW.md)
reproduces the foreign-ACL and persisted-default gaps and verifies their fixes.

A new restricted LOGIN inherits exactly the selected capability and gets
database-local five-second statement and 500-millisecond lock defaults. A
reused valid LOGIN retains its existing defaults. An existing non-inherited
membership is refused rather than rewritten. The same supported enrollment is
idempotent. A literal caller `BEGIN` is refused before mutation; a SQLx-owned
outer transaction retains control of commit or rollback.

Enrollment does not create, read, print, or rotate a password; PostgreSQL
authentication remains separately managed. It does not modify database CONNECT
ACLs, the authority marker, collector enrollment, active generation, HTTP
bearers, files, or running services. In particular it cannot reopen a restored
database whose CONNECT grants remain closed. [HTTP bearer overlap](HTTP-CREDENTIAL-ROTATION.md) now has its own explicit
workflow. Database-password rotation, collector handover and production
activation remain separate contracts.

The [owned real-login tests](../edd-runtime/tests/commander_enrollment.rs)
cover all three scopes, idempotence, NULL password storage, unchanged database
ACL/profile, atomic refusals, and caller transaction integrity. The actual
[SQL HTTP process proof](COMMANDER-HTTP-ACCEPTANCE.md) now uses this enrollment
helper for its three service identities and still passes all four scenarios.

```sh
cargo test -p edd-runtime --test commander_enrollment -- --include-ignored
cargo test -p edd-runtime --test commander_enrollment_review -- --include-ignored
cargo test -p edd-catalog-cli --test commander_enrollment -- --include-ignored
cargo test -p edd-ingest-api --test sql_process -- --include-ignored
```

These are local Unix/PostgreSQL proofs with generated identities and synthetic
data. They do not establish production authentication, remote PostgreSQL/TLS,
Windows ACLs, or a live credential migration.

## Read-only existing-login audit

```sh
cargo run --quiet -- catalog runtime commander audit-login \
  --login edd_private_reader_service --capability reader \
  --expected-profile-id PROFILE_UUID
```

`audit_commander_login` and the CLI verify an existing login; they never create a
missing role, add membership, repair a grant, change a password/default or open
CONNECT. The output reports `commander_login_audited`, the exact configured
profile/capability and `mutations_performed=false`, without reading credentials.
The identity, foreign-dependency, persisted-default, owner and effective-grant
checks are shared with enrollment. A login must already inherit exactly the
selected bound capability and must not itself be a shared capability. Missing,
misdeclared, elevated, unrelated, unsafe or stale-profile input is refused.

Current and session operator authority are required. Lock ordering remains
public-runtime then private-profile. Raw caller BEGIN is refused; SQLx-owned
outer work remains controlled by its caller. The audit does not stop services,
select an authority, grant backup exceptions or change the default backup ACL
refusal. [Explicit source-service CONNECT capture](BACKUP-SERVICE-CONNECT.md)
is a separate opt-in workflow that reuses this audit.

Five owned enrollment/audit tests, four enrollment boundary reviews, the actual
Rust CLI case and scoped strict Clippy pass. They cover exact no-mutation
metadata comparisons, all three scopes, missing/misdeclared roles, unsafe CREATE
and persisted settings, unprivileged callers and caller rollback. Private log:
`.eddington/results/commander-login-audit-runtime-2026-10-31.log`.
