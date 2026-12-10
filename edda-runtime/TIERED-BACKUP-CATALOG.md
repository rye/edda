# Test-only closed catalog and read-privilege preflight

This private child of the pure state registry returns only a descriptive unit
result. It has no production consumer, reads no application rows or sequence
values, and grants no privileges. It does not release a capture or restore worker.

The caller supplies an admitted RR or serializable READ ONLY SQLx transaction.
The reviewed `audit_tiered_snapshot_tx` runs first, establishing its existing
context and structural preconditions before this additional catalog inspection.
All new queries are SELECTs using qualified catalog objects and types. No settings,
transaction boundaries, sequence allocation, migration, repair or explicit locks
are changed. SQL errors can abort the caller transaction; the borrowed port owns
no socket, cancellation mechanism or cleanup authority.

The closed registry contains 28 tables and 171 visible columns, including the two
UNLOGGED scratch definitions. Exactly three known views and the descriptor
identity sequence may accompany them. Ordinary indexes and TOAST relations are
left to the existing structural auditor; unknown relations, partitioned relations
or indexes, foreign tables, materialized views and extra sequences are refused.
Tables must be local ordinary heaps, with the registered persistence and neither
RLS flag, partition membership nor inheritance in either direction. Children
outside the three schemas also cause their registered parent to be refused.

Dropped attribute slots are ignored. Remaining columns must agree in visible
order, name, qualified type, nullability, unrestricted typmod, local/inheritance
flags, identity/generated flags and collation name. World, game-ID and instant
domains retain their exact qualified names and text base type. Collatable columns
require `pg_catalog.default`; this compares names, not cross-database locale or
collation implementation equivalence. Each table requires exactly one primary
key with the registered ordered column names. Defaults, checks, foreign keys,
domain constraints, views, routines, compression and registered index definitions
remain the structural auditor's responsibility; this is not a full object audit.

The one sequence must be a permanent int4 identity sequence, with start/increment/
minimum/cache 1, maximum 2147483647, no cycle, and exactly one ownership dependency.
That dependency must be internal to the registered descriptor `id` column with
GENERATED ALWAYS identity. Names alone cannot establish the link. Neither
`last_value` nor `is_called` is read by the preflight. A fixture independently
checks their unchanged initial values; no quiescence claim follows.

Effective schema USAGE is required on the three data schemas, `public` and
`pg_catalog`; effective SELECT on every stored column and on the sequence is
required. Per-column grants suffice. The four planned timestamp/cube projection
functions must exist at the exact signatures, be ordinary non-set-returning,
non-definer functions without configuration overrides, and permit EXECUTE.
This does not authenticate an operator, audit reachable role membership or private
authority, certify function binaries, or prove complete data visibility beyond
the explicit RLS/catalog checks. No grants are provisioned by the port.

New relation, column and key-name results have fixed one-extra-item refusal limits.
Identifiers are PostgreSQL catalog names; errors are fixed strings and contain no
row data. These limits do not bound server sorting, catalog scans, deparsing or
materialization in the reused structural auditor. Per-query timeouts are not an
operation deadline, memory envelope, physical reservation or RSS quota. This gate
supports only bounded generated metadata. Concurrent DDL, endpoint/role trust,
sequence quiescence and external exclusions remain separate requirements.

The exact owned fixture uses at most 64 generated application metadata rows and
2 MiB of stored tiered shapes, one disposable cluster, 256 MiB logical/allocated
cooperative 20-ms sampling, and a 120-second operation timeout. Startup and
synchronous scan pauses are unsampled. It checks fresh agreement, dropped slots,
extra relations/columns, RLS/inheritance, collation/type/domain/nullability/PK and
sequence drift, complete column-reader success and missing capabilities. Early
diagnostics are retained separately from accepted execution. No source, report,
private payload, live database or Edda service is opened.

Typed projections (including NULL result metadata), guarded keyset transfer,
lossless value extraction, total server/client work limits, sequence observation,
full manifests, role/private inventories, reservation/freshness/exclusions,
executor/acknowledgement/quarantine/coherent restore, capacity and full V1 remain
open. The fixed 1-GiB market pool and 236990713146-byte overall ceiling are unchanged.
