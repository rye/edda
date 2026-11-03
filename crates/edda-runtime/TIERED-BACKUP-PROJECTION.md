# Unused guarded single-row projection component

This private `cfg(test)` component reads at most one candidate row per call. It
does not collect a table, publish a state section, observe a sequence, or certify
capture/completeness, business validity, authority or restoration. No production
consumer or new dependency is introduced. This gate releases no extraction worker.

`Projection::new` accepts only a registered durable table name and builds explicit
columns from the unchanged registry. Scratch tables and arbitrary SQL/identifiers
are refused. The plan owns bounded compiled SQL/type metadata, not application
payload. A fixed 32-cell stack array holds borrowed/scalar decoded values.

An eventual consumer must first admit its actual caller-owned snapshot and run the
R51 catalog/privilege preflight, under externally established DDL/authority
exclusions. The single-row component deliberately does not run those audits for
every row or mint a reusable audit token. The fixture below bypasses them only
because it is explicitly a SQL-TYPE-ONLY fixture, not a canonical database.

`next` uses prepared/binary execution on the borrowed SQLx transaction. It changes
no settings or transaction boundaries. Explicit primary-key lexicographic seeks
use bytewise `"C"` text/domain ordering and native signed integer, bool and bytea
ordering. First-call typed NULL parameters are disabled by a separate boolean;
later keys must have exactly the registered arity/kinds. There is no OFFSET,
client sort, numeric interpretation of textual game IDs or source-driven SQL.
Cursor variable lengths are admitted before scanning/encoding them; bytea zero
escaping is included in the key budget. Encoded argument payload, SQLx argument
capacity and allocator/driver overhead are different quantities. The latter have
no accepted physical bound here.

Each candidate is projected in materialized server CTEs. Scalar outputs are cast
to exact built-in types, domains/JSONB to text, timestamps through the exact
`timestamptz_send(timestamptz)` signature to bytea, and cubes through dimension
plus three lower and three upper float8 coordinates. Timestamp bytes preserve the
stored PostgreSQL instant, not original input spelling. JSONB text preserves its
current server representation, including numeric scale and embedded source codec
strings, not original source bytes or cross-major compatibility. Cube values mean
the logical returned bounds; internal point flags/datum bytes and a dump/text
roundtrip are not certified.

Before raw values can be returned, SQL computes field payload lengths, exact
framed-row length, exact escaped composite-key length and the proposed binary
DataRow length. Variable fields use octet lengths of their actual projected text
or bytea, including timestamp-send output, rather than storage size. A bounded
bytea key counts zero bytes only when its length fits the field bound. SQL NULL
has a nine-byte envelope: one tag and eight zero length bytes. Non-NULL fields
have the same nine-byte envelope plus payload. Cube frame
payload is 49 bytes while its seven wire values total 52 bytes. A DataRow includes
its 7-byte header, four-byte length/null headers for every field, the 25 bytes of
four non-NULL admission/length fields, and admitted application payload.

Limits are explicit positive values: field at most 65536 bytes, framed row at
most 1048576, key at most 65536, DataRow from 1024 through 2097152 bytes. The key
must fit the frame bound, and field bound cannot exceed the frame bound. These
are prototype logical limits, not reservations or new budget allowances. The
plan is at most 65536 bytes. The 1024-byte minimum covers even the maximum fixed
32-column, seven-projections-per-column refusal envelope. An over-limit candidate
returns fixed-size admission/length metadata with EVERY application projection
NULL; it is a refusal, never EOF or a successful subset. No candidate returns no
row, but a single such result is not a complete-table or historical proof.

`decode` first checks result count, names and exact builtin SQLx type information
for all fields, including NULLs; permissive nullable scalar decoding cannot replace
that check. It requires binary value format, recomputes actual DataRow bytes,
checks admission/length metadata, then uses borrowed `&str`/`&[u8]` and checked
scalars. Timestamp output must be exactly eight bytes and finite under the frozen
codec; cube dimension must be three with finite ordered bounds. SQL NULL and JSON
`null` remain distinct. No owned source strings/bytes, JSON parser, decimal/f64
conversion, epoch float conversion, `ValueRef::to_owned` or payload Debug is used.

The decoder checks the exact frame length through the frozen representation
rules. An eventual consumer MUST also push the returned initialized column slice
through the unchanged ordered Framer before any report; that framer independently
checks actual escaped keys, strict order, counts and cumulative bytes. SQL key
metadata cannot authorize skipping, cursor advancement or completeness. A failed
operation must discard its reports, not turn a refusal into an empty table.

The owned precision proof mirrors all 26 durable table layouts, with domain/type
names and primary keys but WITHOUT canonical checks, FKs, identities, business
state or migrations. Its at most 46 generated rows include synthetic values that
would be invalid in a real canonical database. All 163 stored-column projections
in the 26 durable layouts are
exercised, with independent expected framing, NULLs, full-u64 text, worlds, exact
JSONB scale/source strings, signed-zero/adjacent floats, ancient/negative timestamp
instants, bytea zeros, composite/signed/bool seeks, and admission refusals. A forged
NULL VARCHAR result proves exact RowDescription checking. Infinity is refused.
These are representation/guard tests, not real-writer, snapshot or backup proofs.

The proof uses one disposable cluster, at most 64 generated application rows and
2 MiB of generated values, 256 MiB logical/allocated cooperative 20-ms monitoring,
and a 120-second whole-test timeout. Startup and synchronous scan pauses are
unsampled; there is no separate WAL sample or absolute/RSS/quota claim. Logging
is suppressed before fixture values are sent. Production logging/role integration
is not implemented by this component. Errors exposed by it are fixed strings.

These guards bound accepted DataRow application delivery under the stated trusted
catalog/server preconditions. They do NOT bound server CTEs, deTOAST, full JSONB
text materialization, sorting, spills, notices/errors, RowDescription or other
protocol messages. SQLx buffers entire frames, can retain receive/argument capacity,
and a previous row/cursor/next frame can overlap. Prepared binary mode, LIMIT 1,
work_mem and per-statement timeouts are not physical or total-work quotas. A corrupt
or malicious server, arbitrary metadata and concurrent DDL remain unsupported.

Whole-table/all-table orchestration, cumulative transfer/work/deadline admission,
read-only/context continuity, exact EOF/count-limit probing, real typed-writer
snapshot consistency, sequence observation/quiescence, role/private inventories,
full manifest, physical owner/reservation/freshness/exclusions, executor/SQL ack/
quarantine/coherent restore, capacity/cutover/full V1 remain OPEN. Neither fixed
budget changes: market 1073741824 bytes, overall 236990713146 bytes.
