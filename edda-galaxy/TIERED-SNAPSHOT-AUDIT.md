# Typed transaction structural audit bridge

The additive Rust port tiered::audit_tiered_snapshot_tx borrows a SQLx PostgreSQL
transaction and runs the existing registered legacy/tiered structural checks
inside it. It opens no transaction or savepoint, changes no settings, acquires no
explicit/advisory locks, calls no sequence function, and performs no migration,
repair, commit or rollback. Ordinary SELECT relation locks remain with the caller.
The existing idle-only audit_tiered body and its historical acceptance are unchanged.
No runtime backup/capture, route, grants or activation consumes the new port.

## Admission and meaning

The caller must configure the transaction, import a snapshot if applicable, and
establish operation exclusions before invoking the bridge. Admission requires:

- Actual repeatable-read or serializable isolation and READ ONLY.
- Explicit unquoted pg_catalog,public search path (ASCII whitespace accepted),
  with exactly those effective schemas; any implicit pg_temp namespace refuses.
  Nonexistent extra path entries also refuse, even if not currently effective.
- session_replication_role=origin and row_security=off. The latter makes applicable
  RLS filtering an error rather than proving complete SELECT visibility.
- Positive statement_timeout<=10,000ms and lock_timeout<=2,000ms.
- A stable active backend transaction, checked by two own PID/virtual-XID samples.

Admission metadata is queried through qualified pg_catalog functions, types,
relations and operators before trusting the caller's path. Timeout values use
direct current_setting reads, PostgreSQL's native interval/numeric conversion to
integral milliseconds and an explicit zero case; no custom duration parser or
pg_settings enumeration is used. Policy limits and the returned numeric types are
unchanged. A settings-view scan can materialize more than a filtered result and
spill even for a narrow request under low work_mem/zero temp allowance.
The [PostgreSQL executor](https://github.com/postgres/postgres/blob/REL_18_STABLE/src/backend/executor/execSRF.c)
uses a work_mem-backed tuplestore for table-function results; filtering the final
result count does not bound this intermediate work.
Only server-emitted built-in GUC values enter these conversions, never collector
timestamps or arbitrary caller duration strings. Other structural queries can
still spill/refuse; this change is not a metadata or server allocation envelope.
The source metadata statement itself precedes timeout admission. There is no
wall-clock cancellation/deadline guarantee and no memory/server-work quota.

The new generic edda_pg_session::ensure_active_transaction checks actual backend
continuity through a typed borrow. An SQLx handle can remain after a caller-issued
literal COMMIT/ROLLBACK; tracking depth alone cannot prove transaction continuity.
The existing bounded own-VXID query is factored without changing its SQL. Idle
validation still requires different VXIDs; active validation requires equal ones.
No global XID is assigned. These samples do not attest top-level ownership,
import/export, role, source identity, quiescence, future continuity or durability.
Nested typed savepoints are allowed; their snapshot remains the caller's.

The bridge reuses both historical checksum/shape checks, including exact41 delta
validation against saved40. It additionally requires registered schema41 and no
pending legacy online intent. A valid historical40 or pending online intent may
still pass the unchanged idle auditor but refuses this strict backup-eligibility
port. It never installs or completes either transition. Named-role grants remain
outside the structural checker; no new permission is provisioned or inferred.
Before returning success, all admitted context fields are read again and required
to equal the initial values. A mismatch refuses; it does not undo caller state.

Success is unit Result only, not a captured-state certificate. The checks use the
caller-selected transaction rather than opening a fresh data snapshot. They cannot
attest that a snapshot was imported from a particular keeper, or that all schema
metadata obeys one exported-data snapshot under concurrent DDL. Quiescence and
cooperative migration/writer exclusions must still be established externally.
It does not execute market age/current views or advance the market clock.

## Bounds and caller ownership

The bridge reuses existing metadata/shape queries, which may materialize metadata
and server deTOAST/sort/JSON results. Its finite per-statement settings are not a
complete client transfer, server temporary-work, end-to-end time or physical
allocation envelope. Unknown parts keep operational physical support unaccepted.
Complete table visibility/RLS/role/capability and migration/extension/private
inventories remain separate requirements for future capture.

Rust admission/shape refusals after successful SELECTs need not abort the caller's
transaction; SQL permission, timeout or other SQL errors may abort it. This port
does no rollback or cleanup and owns no socket. A cancelling executor must drop
its own future and manage only its owned connection/children. Socket close does
not promise immediate server cleanup of a blocked statement. No later COMMIT may
be queued after cancellation; a commit that wins remains authoritative elsewhere.

Sequence allocation is not frozen by an exported snapshot, and sequence setval
is not ordinary rollback state. The bridge only checks the registered definition;
it certifies neither sequence values nor allocation quiescence. Full capture and
fresh-target restore/quarantine proofs remain open.

## Owned validation scope

One exact ignored fixture uses one disposable owned PostgreSQL cluster, <=256MiB
logical/allocated20ms periodic monitoring and120seconds total, with <=64 generated
application metadata rows and <=2MiB stored generated shape metadata. Startup and
transient peaks are not continuously covered; samples are not quotas. No original
source/report/private/live payload, running service or operational CLI is used.

It proves RR/serializable/nested caller context and unassigned XID preservation;
imported-snapshot ledger consistency versus a fresh drift refusal; unchanged
histories/control/sequence; guard failures leaving caller work uncommitted; implicit
temp-shadow refusal before the unsafe catalog lookup; stale typed-handle refusal
with otherwise-valid session defaults; historical40/pending distinctions; and
owned task-abort during a held relation-lock wait followed by owned cleanup.
This is task abortion, not an executor-token or complete backup cancellation proof.
Pure controls cover old/new transaction sample policies, admission combinations
and frozen migration DDL. No broad test selection, source activation, data capture,
physical reservation, backup/restore or capacity/cutover acceptance follows.
