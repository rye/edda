# Tiered V1 operator preparation

Status: implementation validation in progress. No live load, conversion, schema
installation, application activation or source retirement has been executed.
Dump-wide index and region-18 details remain the approved initial scope. The
market allocation is one 1 GiB pool, inside 236,990,713,146 total bytes.

## Single-system residency

Use the [residency runbook](GALAXY-TIERED-RESIDENCY.md) to exercise schema
registration and pack/unpack on synthetic data in a throwaway database.

## Shared allocation admission

`galaxy-ledger` produces a strict bounded `VerifiedCharges` file from explicit
source/overall/latest/history/staging/backup roots, PostgreSQL data/WAL/tablespace
and temp inventory, reservations and current market SQL allocation. All roots
and intentional absent categories must be declared. Do not use fixture charges
or zero an unknown category. Follow the producer's CLI help and retain its
inventory report. The operator's actual root inventory is not yet verified.

The source engine takes `--ledger "$LEDGER"` explicitly. The HTTP tiered query
pool uses its configured ledger path and the same bounded reader. Legacy sync
capture/worker/import can be explicitly bound to the same file with:

```sh
cargo run --release -p edda-galaxy-sync --bin edda-galaxy-sync -- \
	--root "$SYNC_ROOT" bind-ledger --ledger "$LEDGER"
```

This writes only that root's `allocation-ledger.json` binding. It does not change
EDDN scope, writers, query selection, schemas or running processes. An already
running capture or worker refuses an observed budget-mode change; the operator
must stop/restart their affected processes deliberately at the cutover step.
Re-running configure-budget does not remove the independent binding. Do not
remove it as a way to bypass failed admission.

Bound mode replaces the old incomplete filesystem/galaxy sum with the producer's
F-D-E charges plus current market relation allocation. Adding both sums would
double-charge storage. A stricter old operator margin above 20 GiB is retained
as an additional charge. A bound capture requires a database for admission;
unknown, stale, malformed, over-cap or missing charges refuse operation. The
binding is a bounded regular-file input. API/engine reads reject leaf symlinks.

Enforcement is cooperative admission, not a filesystem quota. Market mutation
serializes under MARKET and checks the 1 GiB allocation including a 64 MiB in-flight
reserve. Overall admission includes the producer's 20 GiB operational margin and
all explicit reservations. Deleted/rolled-back rows may leave allocated files;
they still count. Sources and hardlinks are charged by allocated device/inode once.

Measured capture polls at most 30 seconds and at half the remaining ledger life
when shorter. The previous admission also expires while a refresh is pending;
blocked/slow refresh cannot extend that admission. A failed refresh cancels only
this invocation's owned capture reader. Workers/importers check before work and
after bounded batches; an admitted in-flight transaction and filesystem writes
can grow before the next check. Uncooperative writers, WAL bursts, table/index
allocation granularity, blocked filesystem calls and sampled peaks remain risks.
Stop on failed admission, stale/unpublishable inventory, exceeded reservations,
unknown growth or insufficient free space. Reconcile actual allocation before
resuming; rollback does not establish free-space recovery.

## Pending cutover requirements

The source command requires permission to suppress PostgreSQL payload error and
statement logging before any payload SQL. It deliberately refuses otherwise.
On PostgreSQL15+, prepare an existing dedicated restricted import role and then
run these explicit operator commands against the intended database:

```sh
cargo run --release -p edda-galaxy-sync --bin galaxy-schema -- grant-import-writer --role "$IMPORT_ROLE"
cargo run --release -p edda-galaxy-sync --bin galaxy-schema -- audit-import-writer --role "$IMPORT_ROLE"
```

They use DATABASE_URL for the operator connection (not printed). The role must
already exist, own no objects, have no memberships/admin/CREATE/outside private
capabilities and no grant options. The helper grants only the frozen source/market
capabilities plus SET on the three logging parameters. No roles, credentials,
server settings or migrations are implicitly created. Do not use the HTTP reader
identity. PostgreSQL14's lack of parameter-level SET grants means this helper
refuses14; core storage support is unchanged. See contract ACCESS.md. No real
role has been provisioned by this task.

Migration registration, retained baseline/overlay conversion, market transport
and file lifecycle, application grants, coherent backup/restore and application
activation are distinct remaining steps. Preserve old stores and newer retained
facts until conversion and verification pass. Existing EDDN scope/name resolution
must remain unchanged while its overlay continues to serve reads.

Capacity has not passed:
no substantial load command is ready for approval. Its eventual package must pin
the integrated SHA, exact source/report/checkpoint/ledger/database/scope, measured
storage/throughput and forecasts, fresh affected-filesystem free space, bounded
peak/reserves, recovery, cutover and rollback limits. Source retirement needs its
own explicit approval after conversion and integrity verification.

## Query coverage selection at cutover

The query integration reads durable source-run receipts in the same
snapshot as system details or commodity matches. With no explicit pin, exactly
one supported run for the request world can supply coverage; zero or multiple
runs produce Unknown. Table size, search hits and an arbitrary latest timestamp
do not select a run. A complete artifact index still says nothing about complete
market availability or a complete galaxy survey.

At cutover the operator may set the approved source run's canonical binding hash
as the query role's database-specific `edda.galaxy_coverage_binding` default. This
is a separate operation from choosing `edda.galaxy_layout=tiered-v1`. Resolve the
actual role/database/hash in the final operator package; no default is installed
by the implementation. Existing pooled sessions need deliberate recycling through
the user's application restart for changed role defaults to take effect. An
invalid, missing or wrong-world explicit pin refuses the request; it never falls
back to another import. Keep old receipts for recovery instead of deleting them
to make selection appear unambiguous.
