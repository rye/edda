# Tiered backup component/order contract seed

This is a compiled, test-only plan beside the existing runtime backup executor.
It freezes the component partition and SQL producer ordering only. Formats 1–5,
the Python format1 implementation and all production backup/restore code retain
their existing behavior. No format2/6 bundle can currently be captured or restored
through this seed. It releases no implementation worker or operational command.

## Component partition

A future explicitly quiesced galaxy format2 bundle has exactly two SQL components:

| Component | Exact path | SQL scope | Accounting |
| --- | --- | --- | --- |
| Galaxy | galaxy/galaxy.dump | edda_galaxy and edda_galaxy_v1 | Overall ceiling |
| Market | market/market.dump | edda_market | Market pool and overall ceiling |

A future runtime format6 bundle replaces the galaxy component with
core/database.dump: the existing strictly audited dedicated-database scope,
excluding edda_market. It preserves the existing runtime private authorities,
archive/companion protections and inert-role recovery obligations. That broad
scope is not permission to accept previously unknown schemas or owners.

Both custom-format dumps use the exact same exported snapshot argument from one
still-open verified keeper transaction. The pure planner only bounds that argument;
it does not certify its PostgreSQL syntax, ownership, existence or keeper lifetime.
Separate successful exports with different snapshot identifiers are insufficient.
Component output is staged separately and published only as one durable bundle.
The paths are fixed relative names; safe private-root handling remains the existing
file executor's responsibility. A plan does not authorize filesystem access.

Galaxy2 emits --no-owner and --no-acl on both dump and SQL-output restore
producers. The dump-side --no-owner is ignored for custom archives; enforcing it
on pg_restore is mandatory. Runtime6 retains the
existing audited owner/ACL policy for both. The runtime schema/role auditors must
be extended before runtime6 execution; this seed makes no such extension.
An operator-only galaxy restore must explicitly revoke unsafe PUBLIC/default
capabilities before subsequent provisioning; omitting ACLs alone is insufficient.

The first component excludes DATA for exactly:

- edda_galaxy_v1.import_seen
- edda_galaxy_v1.import_seen_lease

Their definitions remain present. Logged source runs, deferred witnesses, all
canonical/detail authority, migration history and nullable conversion bindings
remain ordinary component data. Missing scratch after restore always requires
the existing prefix reconstruction before source resume. This does not assert
that a source artifact is available or that its binding is compatible.

A schema-selected dump does not include all external dependencies automatically.
The target must have separately verified matching extension prerequisites such
as cube. No additional extension or source authority is invented by this plan.

## One SQL restore transaction

The compiled RestoreOrder accepts exactly this sequence for either profile:

1. BEGIN in one owned target SQL session.
2. First component pre-data, then market pre-data.
3. First component data, then market data.
4. First component post-data, then market post-data.
5. TRUNCATE both rebuildable scratch tables; SET CONSTRAINTS ALL IMMEDIATE.
6. Explicit COMMIT only after every producer and SQL sink acknowledgement succeeds.

Every section is a separately bounded pg_restore SQL-output producer selected by
an audited TOC. All six feed the same session. No per-component --single-transaction,
--create, --clean, trigger disabling, or automatic commit at input EOF is allowed.
Future execution must use no shell pipeline, sanitized verified local endpoints,
fixed tool majors, bounded stdout/stderr, deadlines and cancellation ownership.
The current endpoint helper does not allow psql; this seed changes no tool allowlist.
Generated SQL preambles/directives (including tool-major-specific psql restrictions)
must be audited before the future streaming protocol is accepted.

Completion's two booleans are assertions supplied to a pure order guard. They are
not opaque proofs or capabilities. A real executor must establish successful child
exit AND SQL acceptance using a reviewed acknowledgement protocol on that same
transaction, without unbounded buffering or accepting output from another job.
The planner cannot verify either assertion. It performs no I/O, closes no socket
and guarantees no PostgreSQL rollback itself. A failed producer/sink completion, mismatched completion, failed constraint
acknowledgement or explicit abort poisons further publication. Calls made before
their prerequisites return an error without emitting SQL; an actual executor must close its own uncommitted SQL session and
reap only its own children. A commit that wins cancellation remains authoritative.

Target CONNECT closure, inert roles and the durable quarantine marker precede SQL
restore. They are separately committed global/filesystem preparation. Even atomic
SQL success is not restore acceptance: postflight schema/shape/FK/receipt/head/
clock/source-progress/private-authority/role and allocation audits must pass while
the target remains closed. A later audit or filesystem failure retains quarantine.
No service starts, source replay, commander rebind or activation follows.

## Gates still required

The next contract must freeze a bounded strict manifest and exact inventories,
including migration39/40/41 identities and source/market summaries; the reservation
and <=60-second freshness protocol throughout capture/restore; exclusion order and
quiescence; accepted owners/grantees/reachable-role audits; TOC filtering and SQL
acknowledgement; and the final quarantine/publication boundary. The full format6
companion revision and file lifecycle are not settled by this component partition.

The market component, all market-attributable staging/backups/restore temporaries,
retained companion copies and shared overhead use the same 1,073,741,824-byte pool.
Everything also uses the fixed 236,990,713,146-byte overall ceiling, including WAL,
rollback sources, backup plus restored database and margin. An unpartitioned mixed
artifact must be conservatively charged in full where attribution is unavailable.
A Charge enum is a category label, not an amount or reservation. Compression,
logical deletion, an initial free-space check and cooperative locks provide no
physical budget guarantee. This seed creates no operational reservation or R.

Before implementation release, independent review must cover the remaining frozen
contracts. Later owned fixtures must prove same-snapshot cross-component round
trips, nonempty scratch exclusion with durable witnesses retained, failure of every
section and SQL acknowledgement, cancellation, postflight quarantine, unsafe grants
and dependencies, malformed/hash/path/TOC/downgrade refusal, freshness and accounting.
Existing formats must remain readable within their original scopes. No live source,
private payload, database or server action is authorized by the pure tests here.

The option behavior above was checked against primary
[pg_dump documentation](https://www.postgresql.org/docs/18/app-pgdump.html) and
[pg_restore documentation](https://www.postgresql.org/docs/18/app-pgrestore.html).
They document imported snapshots, custom-archive ownership behavior, SQL output
and the three restore sections. These references establish tool semantics only,
not execution or acceptance of this proposed executor.
