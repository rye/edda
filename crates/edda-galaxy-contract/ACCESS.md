# Additive source import role contract v1

Owner: lead integrator. This extends operator preparation, not schema identity or
query visibility. Original identity/storage/market contracts remain unchanged.
No existing role is automatically promoted. New grants are an explicit operator
step, separate from migration, conversion, load approval and activation.

The dedicated source role receives CONNECT on the selected database and may SELECT the legacy migration ledger, all tiered
relations and the common market relations/views; mutate only source import
progress/scratch/deferred witnesses, directory/descriptors/metadata/chunk/detail
relations and market lifecycle tables; TRUNCATE only rebuildable Seen/lease;
use the source descriptor sequence; execute the frozen tiered/market functions.
It must not hold database CREATE (including PUBLIC-derived CREATE), modify migration ledgers or retained conversion progress, create
schema objects, own objects/databases, have memberships in either direction,
hold administrative/predefined roles, delegate object/parameter privileges or
access outside application relations/columns. It is not an HTTP query credential.
The existing query-role verifier continues to reject its broad write/raw access.

Before granting, audit the frozen tiered/legacy schema. Grants and post-grant
capability audit share one transaction and roll back on failure. Roles/credentials
are supplied by the operator; the helper creates none, changes no owners and
never SET ROLE. Missing/outside/column-level/definer capabilities are tested
explicitly. Executable user-defined SECURITY DEFINER functions across non-system
schemas are refused, matching the market reader policy. Functions in pg_catalog
and information_schema retain the existing audited system exception.

The source engine suppresses source-derived SQL errors/statements before payload
SQL. A restricted role needs SET for log_min_messages, log_min_error_statement
and log_error_verbosity. PostgreSQL15+ supports those explicit parameter grants;
the helper refuses earlier servers rather than granting superuser. Storage still
supports PostgreSQL14+ with LZ4; choosing an appropriately privileged dedicated
operator session on14 is a separate explicit operator procedure. No global log
configuration is changed. Other parameter ACLs, ALTER SYSTEM and delegation refuse.

Compiled operations in edda_galaxy::tiered:

```rust,ignore
pub async fn grant_import_writer(db: &mut PgConnection, role: &str) -> Result<()>;
pub async fn audit_import_writer(db: &mut PgConnection, role: &str) -> Result<()>;
```

The grant operation requires a dedicated idle operator connection and audits
structure. The capability helper is SELECT-only and also supports the grant's
transaction. Operators use galaxy-schema grant-import-writer / audit-import-writer;
these do not start processes, activate V1 or approve a real source load.

Acceptance ID ACCESS-SOURCE-1: owned fixture uses a real restricted connection to
SET the three logging GUCs, audit schemas, prepare MARKET, ingest a fresh source
system/details, ingest extracted commerce, rebuild scratch, commit and read exact
state. Private relations, legacy entity direct reads, migration/conversion writes,
CREATE and SET ROLE are denied. NOINHERIT membership, outside column privileges,
external-schema executable definer, dangerous parameter grants, missing function
permission and object grant options refuse audit. Idempotent grants preserve
schema audit. Bounds: one owned cluster,256MiB periodic allocation,120s; synthetic
charges/data only. Activation must run the audit again with actual operator role
configuration and a fresh complete ledger; the fixture is not a capacity proof.


R19 clarification: protected migration/conversion checks include effective
column-level INSERT/UPDATE/REFERENCES, not only table ACLs. Database CREATE and
schema CREATE are distinct checks. Invalid existing capabilities cause refusal;
provisioning does not silently revoke them. Database CONNECT is explicitly granted
and audited, including when PUBLIC CONNECT is absent. The actual restricted source
engine fixture tests that case before prefix/resume/terminal repair.
