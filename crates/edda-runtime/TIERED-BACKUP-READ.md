# Bounded descriptive traversal prototype gate

R49's state wire, R51's catalog/privilege preflight and R53's corrected guarded
projection remain authoritative within their separate reviewed scopes. This gate
adds a pure logical work counter and freezes ONE existing worker's later private
test-only consumer. It creates no capture certificate, backup format, physical
reservation, production reader, operator command or restore executor. The worker
is not released until independent review of this gate passes.

The later prototype ports are private children of `state_inventory`:

```rust
async fn read_descriptive_rows(
	tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
	limits: ReadLimits,
) -> Result<Vec<RowReport>>;

async fn read_sequence_once(
	tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
	limits: ReadLimits,
) -> Result<SequenceState>;
```

Errors are fixed descriptions. Any error, timeout, cancellation or unavailable
input discards ALL reports for that invocation. There is no successful prefix,
empty substitution, retry under another snapshot or fallback role. Neither port
begins/commits/rolls back, changes GUCs/roles, locks explicitly, grants, migrates,
repairs, calls sequence allocation functions, or performs filesystem/process I/O.
Ordinary SELECT locks remain owned by the caller. The ports borrow a transaction
and own no connection: timeout/abort does not promise server cancellation, socket
closure, rollback or prompt backend cleanup. Caller owns safe cleanup before reuse.

## Frozen logical accounting

`ReadLimits` couples the existing Framer bounds and Projection limits: identical
per-row frame/key bounds; per-table rows cannot exceed the global row ceiling;
per-table byte bound cannot exceed the global framed-byte ceiling. Prototype caps
are 64 framed rows, 2 MiB global framed bytes, 4 MiB application DataRow bytes,
26..128 projection attempts and a 1..30000-ms monotonic operation deadline. The
existing per-field/row/key/DataRow caps remain unchanged. Expected PostgreSQL major
is explicit, within 15..18 and must match the actual session; host fixtures do not
attest other versions or cross-major representation compatibility.

The pure Budget allocates nothing. It requires exactly the compiled 26 durable
tables in registry order. Each query attempt is charged BEFORE SQL, including EOF
and count-limit probes. At most one attempt can be in flight. Its DataRow cap is
the smaller of the configured per-row cap and remaining global DataRow allowance.
If fewer than 1024 bytes remain, refuse even if the next result might be EOF.

After a fetched row, the factored Projection `data_row_bytes` checks the original
exact result count/names/types, including NULLs, and binary format before summing
actual DataRow bytes. Its complete old check/sum body is unchanged. Budget charges
that actual amount before decoding/publishing; a refused row is still a fetched
DataRow. Actual EOF charges zero DataRow bytes but keeps its query attempt. These
are logical delivery counters, not allocator reservation/reclamation/refund proofs.
Metadata/audit/settings queries, RowDescription, notices/errors and other protocol
messages are explicitly OUTSIDE these application DataRow/query counters.

A fetched candidate must pass Projection decoding and the unchanged ordered
Framer before its row/frame counts are accepted. On reaching any row/count/frame
cap, a further candidate refuses the WHOLE operation. Completion still requires
an actual bounded next query returning None for every table. A normal guarded
projection can be used for this last refusal/EOF probe; it may fetch one extra
bounded candidate, which must never be framed or returned as a successful prefix
after a cap is reached. The independent query/DataRow caps still apply.

Each table closes only after real EOF, no pending/in-flight row, and agreement of
Framer report name/row/byte totals with the counters. Finish requires all 26 tables
closed in order and a fresh deadline check. Errors poison the counter; checked
arithmetic/staged publication preserves prior counters. Its methods accept caller
assertions about SQL outcomes: the pure counter itself is NOT a completeness or
authority certificate. The later compiled consumer must supply those outcomes
only from the real guarded query and Framer branches.

## Transaction and server context

The whole invocation, including admission, final audits and publication, shares
one immutable monotonic deadline. Row traversal obtains it from Budget; the
separate sequence port uses `ReadLimits::start_deadline` once, without constructing
or pretending to finish a table Budget. Wrap the future in `timeout_at` for that same
deadline and check it between reads, after synchronous framing and immediately
before success. This is cooperative cancellation/late-result refusal, not a hard
CPU, server-work, real-time latency or process-kill guarantee.

Before application queries, validate input limits and capture a private context
stamp, then call the unchanged R51 preflight in the supplied transaction. Repeat
preflight and compare a final stamp before success. A stamp includes actual own
PID/VXID, RR snapshot text, session/current users, expected major, encoding and
the admitted settings. Sample own granted virtualxid metadata with a two-row
refusal bound; require one nonempty VXID. Snapshot text must be at most 4096 bytes
BEFORE being returned by SQL (CASE/length admission), or refuse. Do not serialize,
publish or describe this private stamp as snapshot/role authentication.

R50's RR/serializable READ ONLY, exact safe path/no implicit pg_temp, origin,
row_security off and finite statement/lock timeouts remain mandatory. The later
port additionally REQUIRES, never sets: UTF8 client/server encodings; work_mem
64..4096 KiB; hash_mem_multiplier exactly 1; temp_file_limit 0..16384 KiB;
max_parallel_workers_per_gather 0; jit off; log_min_messages panic,
log_min_error_statement panic and log_error_verbosity terse. Capture and compare
these and R50 settings across the operation. Only qualified catalog relations,
types/functions/operators may be used before context admission. A missing setting,
unknown value, changed stamp or stale typed handle refuses. The role/log settings
are prototype admission, NOT a complete logging, role-closure or private-policy
audit. No provisioning is added.

PostgreSQL documents work_mem per query operation and temp_file_limit per process;
neither bounds the complete memory used by CTEs, deTOAST, JSONB text, metadata,
driver buffers, previous/next rows, argument copies, allocator retention or the OS.
These settings and 20-ms fixture sampling establish no arbitrary-database byte
envelope, RSS quota or physical reservation. See [PostgreSQL resource settings](https://www.postgresql.org/docs/18/runtime-config-resource.html).
External DDL/authority exclusions, source quiescence, physical ownership and fresh
allocation admission remain separate OPEN contracts.

The lead's fresh schema41 metadata gate on PostgreSQL18 measured five generated
metadata rows, largest saved-shape text 65509 bytes and total saved-shape text
198222 bytes. This is host evidence only, close to the 65536-byte field cap; a
different installed representation that exceeds it must refuse, not raise caps.
Canonical fixture limits may use field65536, frame131072, key65536, DataRow262144,
per-table total2097152, global rows64/frame2097152/DataRow4194304,128 attempts and
30000ms. Pure counter examples use smaller fields and are not canonical metadata
profiles. No numeric setting is an operational capacity or reservation approval.

## Later worker implementation

Rows traverse ALL 26 durable tables, every stored column, every world, in compiled
registry order using the reviewed Projection and Framer. No scratch data, views,
sampling, row predicate, semantic repair, world filtering or dropped record is
allowed. Scratch definitions and read capabilities remain checked by R51. Use
fixed borrowed cell/key arrays or bounded borrowed key vectors. Retain the prior
PgRow only as needed across the next await; never clone full application payloads,
reparse JSON, cast decimals through float, or duplicate the frame/key codec.
Both previous and next driver buffers can coexist; physical coverage is unproved.

Return exactly 26 RowReports only after every EOF, context comparison, final R51
preflight and Budget finish succeeds. Keep StateSection, manifests and existing
wire constructors PRIVATE AND UNCHANGED. New private caller assertions are not a
backup, canonical-business audit or proof against out-of-band mutation.

The separate sequence port performs exactly ONE application-value SELECT of the
fixed qualified identity sequence, with explicit int8/bool casts and exact binary
result metadata/length checks (24-byte DataRow), followed by SequenceState range
validation. Reuse input/context/deadline/preflight admission; field cap must allow
8 bytes. It returns only one descriptive observation. It neither uses the 26-table
Budget to fake completion nor calls nextval/setval, infers max(id), reads twice as
a quiescence proof, or claims sequence state belongs to the RR snapshot. Sequence
state is not MVCC: two invocations in the SAME snapshot may correctly differ.

## Bounded assignment, conditional on independent gate PASS

Reuse the existing S checkout/thread, no new worktree. Worker owns ONLY two new
files `state_sql_rows.rs` and `state_sql_rows_tests.rs`, plus a new bounded aggregate
evidence directory. Lead owns the single appended cfg(test) child declaration in
state_inventory.rs; tests may use that exact uncommitted wiring, retained losslessly.
The existing Galaxy/contract Runtime dev dependencies are lead-owned and frozen;
no worker Cargo/shared helper/visibility/codec/schema/grant/API/manifest edits.

Before merging dispatch, verify the old pending S12 wiring against its retained
patch and dispatch, then remove ONLY that exact already-integrated duplicate.
Merge preserves all existing commits/inputs. Escalate substantive shared-policy
conflicts; do not reset/rebase or silently choose a different contract. No real
report/source/private payload, CLI/server/activation/adoption/retirement work.

Implement only the two private ports above using the reviewed helpers. Worker may
add private test barriers/control wrappers inside its two owned files; public
ports use the no-op path. No test hooks in shared production components. No new
dependencies, parallel agents, profile changes, silent fallbacks or helper copies.

Run only exact named pure controls and these TWO new ignored proofs, sequentially:

```
backup::tiered_plan::state_inventory::state_sql_rows::tests::descriptive_snapshot_rows_and_sequence
backup::tiered_plan::state_inventory::state_sql_rows::tests::descriptive_limits_abort_and_refusals
```

Each proof: ONE fixture-owned cluster, 256 MiB logical/allocated periodic bound,
20-ms inode-deduplicated sampling, 240-second test timeout. No more than 64 generated
application rows at any time across its databases; at most 2 MiB generated values
per artifact. Assert counts/byte bounds. Startup/transient sampling limits must
remain explicit. Stop on resource/timeout failure; do not expand limits or reduce
the declared target to claim success. Clean up only fixture-owned resources.
PG slot must be granted for these selections; no other fixture/server action.

Required proofs: all26 complete reports and zero scratch traversal; restricted
complete-reader READ ONLY success and missing schema/column/sequence/function/RLS
refusal; unchanged caller context/clock/progress/sequence under reading; exact
row/frame/query/DataRow limits including final EOF/sentinel and global refusal;
oversize/unsupported/mismatched value refusal without any returned prefix; bad
isolation/read-only/settings/major/context refusal; held-lock deadline and owned
task abort with no partial result, safe caller cleanup and cooperative backend
unwind. Never promise backend/session-lock release while a blocker remains held.

Use REAL migrated schema41 and actual typed storage/market publication for the
positive snapshot proof: empty MARKET preparation, one combined source-storage
call, actual commerce, then witnesses/progress and outer commit. Preserve the
normal ledger/admission/constraint order. A fixture-only logged-progress SQL row
may use compiled valid binding/accounting types where app-private save APIs are
unavailable; label this as atomic state-fixture evidence, NOT a new engine proof.
Pause an imported-snapshot reader between directory and market reads across a
writer commit; its full reports must match old state, and a fresh reader changes.
No invented directory preinsert, source locks or query-role raw access.

Cover precise embedded extension JSON, NULL/JSON null and unknown clocks through
valid writers where supported; existing R53 precision tests remain the scalar
reference. SQL-type-only negative fixtures must be labeled. Populate bounded Seen
scratch and prove it remains unchanged/absent from reports. Demonstrate sequence
ahead-of-rows/is_called=false and a changed one-shot observation in an older
snapshot using ONLY fixture-owner setup allocation; no rollback/quiescence claim.
No restore or sequence mutation belongs to the reader.

Use isolated owned Cargo target/build directories, --offline, strict Runtime
lib/tests Clippy with no new suppressions, cargo fmt --all and diff checks. No broad
test selection or inherited report/parser fixtures. Worker evidence <=32768 bytes;
lead gate <=24576; combined <=65536. Preserve exact commands/exits/lossless logs,
preliminary failures, source/test/wiring hashes and owned executable0700 copies.
Only fixed aggregates/counts/digests/table names, no row keys/values/provenance or
source-derived SQL errors. Return commit, sole exact pending wiring and cleanup/
PG-slot release. Lead integration and independent result review remain required.

Full inventories/manifest, operator/private authority, external exclusions and
sequence quiescence, physical owner/R/reservation/fresh audit, executor/TOC/SQL ack/
quarantine/coherent restore, transport/lifecycle/capacity/cutover/full V1 remain OPEN.
The market 1073741824-byte pool and overall 236990713146-byte ceiling are unchanged.

## S13 resource stop and conditional recovery correction

Worker diagnostic7013771 is incomplete and unaccepted. Its old-state read stopped
with SQLSTATE53400 in the bulk pg_settings stamp query; the original backend
message was not retained. New lead METADATA-ONLY reproductions at identical64KiB
work_mem/zero temp_file_limit return the bounded message that a temporary file
exceeds temp_file_limit, both for that exact query and the audit's unsorted scalar
settings-view subqueries. This establishes the reproduction, not a retrospective
attestation of the missing historical message. Removing only ORDER BY is not a fix.

The lead-owned state_direct_settings::read_direct_settings now reads exactly18
fixed values in one binary row using current_setting, with native PostgreSQL
interval/numeric conversion for integral ms and pg_size_bytes for integral KiB.
Zero and the unlimited-temp sentinel remain explicit; policy still refuses an
unlimited temp_file_limit. It neither changes settings nor uses a custom duration
parser, caller-provided setting names, a settings-view scan or a sort. The shared
snapshot auditor similarly replaces only its two timeout lookups; original
returned numeric types, admission limits and transaction behavior are unchanged.
The worker must consume this reviewed port rather than reproduce its converters.

The full auditor still resource-refuses the minimum64KiB/zero-temp profile after
the direct-timeout correction in the generated metadata diagnostic; its remaining
internal failing statement is not pinned by this probe. Keep that result as refusal;
the declared admission range never promised every allowed configuration could
complete every schema. The direct-setting change grants no server memory bound.
PostgreSQL's table-function executor can materialize before a filtered result is
returned; see [PostgreSQL18 executor source](https://github.com/postgres/postgres/blob/REL_18_STABLE/src/backend/executor/execSRF.c).

After independent correction PASS, lead authorizes an EXPLICIT positive-fixture
configuration change from the failed64KiB/zero-temp setup to work_mem1MiB and
temp_file_limit8MiB, the original R54 lead metadata profile. This changes the test
configuration; it does NOT expand the frozen allowed ranges (up to4MiB/16MiB),
256MiB whole-cluster ceiling, application row/byte caps, deadlines or either fixed
architecture budget. Preserve the original failed proof and keep a minimum-profile
negative read/no-result check; do not relabel that profile as successful. The reader
itself still NEVER sets or relaxes caller GUCs.

S13 remains stopped until that correction review passes and lead explicitly
regrants its two named PG selections. No automated resource retry, target reduction
or larger cap is authorized by this appendix. Existing diagnostic commit/history
and packet stay immutable. Follow-up worker evidence must fit its remaining
32768-byte combined worker allowance. Original gate plus correction must fit
24576bytes; all lead/worker stage evidence stays within65536bytes. Actual consumer
proofs/result review and all listed operational objections remain OPEN.
