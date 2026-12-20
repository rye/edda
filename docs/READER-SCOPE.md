# Public catalog reader startup scope

Each new MCP catalog connection runs the catalog-owned
`reader_scope::verify_public_reader` audit before entering the pool. Read-only
query transactions remain a separate protection. Read-only mode alone does not
make a credential safe if it can later select a more privileged role.

The reproduced gap used an ordinary reader login, a harmless `NOINHERIT`
intermediate role and an ancestor with a column-only `UPDATE` grant. The login's
effective update check returned false, while its membership still permitted
`SET ROLE`. The old startup check accepted an actual MCP catalog lookup. The
new check rejects that credential without attempting the role switch.

## Bounded capability inspection

The audit starts a read-only repeatable-read transaction with local
`search_path=pg_catalog,pg_temp`, a 1.5-second statement timeout and 250 ms lock
timeout. A two-second client deadline bounds the complete audit. All metadata
objects and privilege functions are schema-qualified. Success commits and error
rolls back these local settings; the audit does not change current/session role.

A recursive membership walk starts from both `current_user` and `session_user`.
It inspects at most 64 roles and refuses a larger closure. The closure includes
all transitive memberships, even where `NOINHERIT` or newer membership options
currently hide a capability. This is a conservative superset of selectable
authority; it does not depend on the server version's membership-option columns.
Each reachable role is checked explicitly rather than checking only effective
rights of the login.

The audit refuses:

- Superuser, role/database creation, replication or RLS-bypass attributes, and
  memberships in predefined `pg_` capability roles.
- Database/schema/object ownership, database or non-system-schema creation,
  mutations on user tables/columns and mutable sequence privileges.
- Schema usage, table/column reads, sequence reads or callable capabilities in
  Eddington's private/operational ingestion, cache, retention, runtime, journal and
  commander schemas, even if schema usage would currently make a grant dormant.
  It also refuses reads of the operator-only catalog source sphere table.
- Role `ADMIN OPTION`, object grant options, and explicit privileged/unknown or
  delegating parameter ACLs. Parameter ACL inspection is conditional on that
  catalog existing, preserving older PostgreSQL compatibility.
- Callable security-definer functions in `public`, `edda_catalog` or `edda_read`.
  Ordinary invoker functions such as the public `cube` extension remain allowed;
  this audit does not claim to prove arbitrary invoker functions pure.

Ordinary temporary-object permission is retained. Temporary namespaces are
excluded from ownership/DDL inventory, while the metadata scope resists a
temporary object shadowing `pg_roles`. This is a startup check of existing
capabilities, not continuous monitoring of later operator grants or a complete
audit of unrelated data outside Eddington's defined schemas. Errors returned through
the MCP pool are generic and do not expose role names or raw metadata.

## Legacy compatibility and readiness

The helper does not import `edd-runtime`, require its role-binding table, run
migrations or require a `NOLOGIN` capability. The historical reader itself may
be a `LOGIN` role, and another login may inherit it. A generated schema containing
only catalog migrations 0001/0003/0004/0005/0006/0007/0011 and the established
reader setup passes actual MCP lookup and public cube-search checks for both
forms. No live reader role or schema was changed by this proof.

`Catalog::ready()` separately acquires this audited pool and reads only the
singleton catalog generation. Missing or negative state refuses readiness. Its
read-only transaction uses a 250 ms statement timeout, 100 ms lock timeout and
750 ms outer deadline. It scans no catalog entities and admits no background
demand. Transport-level readiness owns the overall route budget and which
configured dependency to probe.

## Disposable evidence

```sh
cargo test -p edd-mcp-server --test reader_scope -- --ignored --nocapture
```

The four proofs cover actual MCP rejection of direct column/private grants and
the dormant ancestor mutation; an actual-role matrix for ancestor attributes,
private schema/column access, column mutation, schema/database DDL, sequences,
column/function grant options, closed functions, membership delegation and
protected parameter grants; temporary metadata shadowing and local-setting
restoration; session authority after selecting a harmless current role; and
legacy direct/inherited `LOGIN` compatibility. All use generated disposable
databases, derived temporary role names and synthetic token files. The tests
read no live journals, launch no audio, and make no provider or private API call.

No role enrollment, privilege repair, credential rotation, service restart or
deployment occurs automatically. An unsafe credential remains refused until an
operator deliberately changes its capabilities and establishes a new connection.
