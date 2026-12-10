# edda-pg-session

Read-only PostgreSQL session guards shared by the owning application crates.

`ensure_idle_connection` refuses both SQLx-owned transactions and a literal
`BEGIN` before an operation can open and commit its own transaction. It samples
the current backend's exclusive virtual transaction lock in two independent
statements, requiring one stable backend and different virtual transaction IDs.
It neither assigns a global transaction ID nor commits, rolls back, changes
settings, or acquires component locks.

`ensure_typed_or_idle_connection` also permits an explicitly SQLx-owned
transaction, for callers whose read-only audits intentionally compose through
savepoints. Literal `BEGIN` remains refused. Owners choose which guard applies
and retain their own deadlines, authorization, metadata search path, advisory
locks, migrations, and business SQL.

The actual PostgreSQL proof covers all supported default isolation levels,
read-only sessions, both transaction APIs, preservation of caller work, and a
hostile caller search path. Run it with:

```text
cargo test -p edda-pg-session -- --include-ignored
```

The test starts and stops its own private Unix-socket PostgreSQL cluster. The
virtual transaction lock contract is documented in PostgreSQL's
[pg_locks reference](https://www.postgresql.org/docs/18/view-pg-locks.html).
