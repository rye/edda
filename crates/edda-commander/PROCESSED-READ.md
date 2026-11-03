# Fenced processed raw reads v1

Contract ID: `edda-commander-processed-read-v1`. Lead owns this additive Rust
boundary. It reuses OnlineArchive, the existing Ingest connection, existing SQL
ports and immutable artifact verifier. There is no second journal mirror, new
database object/grant, schema migration, HTTP route or market normalization caller.
Existing read_processed_records behavior and construction consumers are preserved.
The shared reader now accepts an optional additive work allowance; existing calls
use the original path. See [PROCESSED-READ-WORK.md](PROCESSED-READ-WORK.md).

## Interfaces and scope

`OnlineArchive::capture_processed_read_fence(db)` returns an opaque, cloneable,
nonserializable ProcessedReadFence. Its private scope contains the full immutable
CommanderProfile (including enrolled collector/stream), ApiAuthority (profile,
authority, generation and physical root/lock identity), owning backend PID,
database OID, backend/server start timestamps, and the captured processed cursor.
Each successful archive open additionally creates an ephemeral, reference-counted
identity allocation. Every captured fence retains that allocation and compares
its identity, rather than its value. Closing/reopening the archive on the same
connection therefore invalidates every old fence, including an empty-prefix
fence. A retained fence keeps its old allocation alive, preventing pointer reuse
while it can still be presented. This is a private process-lifetime capability,
not a durable identifier or new SQL generation, and has no serialization.

The timestamps distinguish recycled PIDs and database restarts; settings that
change their text representation conservatively invalidate an existing fence.
Constructors and deserialization
are unavailable outside this module. This is private raw authority, never market
provenance or a public response type.

Admission requires an idle connection already holding the existing commander
writer-session exclusion acquired by OnlineArchive::open. The read port refuses
an outer transaction or a borrowed connection; it does not acquire an additional
session lock. It verifies physical ownership, the exact current Ingest profile,
SQL authority/generation/physical binding and canonical unsigned cursor. The
existing archive owns filesystem exclusion. No current commander location or
market payload is consulted.

`same_authority` compares the whole scope except the processed cursor. New records
may advance the cursor without changing the scope. A changed enrollment/profile,
generation, physical rebind, database/backend or restart requires a new ephemeral
fence/cache epoch. This is intentionally stricter than merely comparing UUIDs.
Fences are not durable restore certificates. A future context cache must also bind
its compiled mapping/key/reader versions and re-establish authority after restore.

`fence.at_prefix(through)` narrows an existing server-checked extent to a historical
cursor no greater than its current bound, preserving the complete private scope
and open incarnation. This supports delayed immutable attempts whose original
captured cursor precedes today's processed checkpoint. It cannot widen authority
or authenticate a collector claim by itself; the caller must bind the original
attempt under enrollment and verify complete indexed coverage through that cursor.

`read_fenced_processed_page(db,fence,after)` verifies one existing bounded replay
page, clipped to the original fence. The result couples that fence, original
starting cursor and checked records in a privately constructed ProcessedReadPage.
At the fence it returns an empty page; beyond the fence it refuses. `after` can be
a random-access hint and does not certify that the caller verified the skipped
prefix. A complete context index must separately enforce contiguous page application
from its validated starting point.

`read_fenced_processed_record(db,fence,sequence)` selects exactly one positive
sequence within the fence. Zero and sequences beyond it refuse. The sequence is
a hint, not trusted identity. This method verifies the established bounded replay
page starting immediately before that sequence and returns its first exact record.
It does not scan prior history to locate it. Thus verification may conservatively
refuse because of a later corrupt row in that bounded page, even when that row
would not be returned under the old fence.

Each read reuses read_processed_records and OfflineArchive::artifact, including
SQL locator/artifact SHA, length/count, slot, full record metadata/event identity,
consecutive sequence and final processed-watermark checks. Previously cached
caller records never bypass fresh artifact verification. Capture rechecks before
and after selection additionally require identical live scope and processed cursor;
a change during retrieval refuses the result rather than mixing observations.
New records committed before a read may coexist with an older captured fence;
records after that fence are never returned. No checkpoint, receipt, canonical
fact, source progress, market clock or raw authority is written by these methods.

This is a cooperative-owner integrity boundary, matching the existing archive.
Selected checks cannot certify absence after arbitrary out-of-band modification
of unrelated historical bytes. Holding locks and stat metadata is not WORM storage
or a replacement for complete source validation. Caller timeouts/cancellation must
retain the owning worker slot until blocking work actually ends; these methods do
not spawn background work or promise preemption of filesystem calls.

## Bounds, capabilities and market integration gate

The existing SQL page admits at most256 rows and4MiB logical raw lines; artifacts
admit at most256 records/4MiB raw and8MiB encoded bytes. Selected record reads reuse
that page, rather than adding a SQL port or grant. Decoding, metadata, output
vectors and overlapping artifact/page copies are additional allocations. These
logical bounds are not an allocator quota or a complete peak measurement.
The new budgeted variants separately charge every artifact cache miss before I/O;
the unbudgeted variants do not provide that per-operation aggregate work bound.

Only the existing owning Ingest worker may use this boundary. No Reader, Interest
or market-query capability is widened. An owned fixture exercises a login granted
only the existing profile/status/raw-page functions and active-context view, with
raw-table SELECT denied. It is not a replacement for the runtime's complete role
auditor or an operational role provisioning test.

For companion use, all added market-specific fence/index/selection metadata and
temporary proof buffers must be reserved/accounted inside the accepted single
1GiB market pool. Shared original journal authority remains in the overall
236990713146-byte ceiling. This generic raw reader grants no additional memory or
disk allowance. Fresh ledger/reservation admission, complete indexed matching
events AND uncertainty before the fence, bounded scheduling, original-snapshot
binding, R30 full-segment semantics and receipt/file recovery remain mandatory
before normalization. Neither a selected record nor an empty raw page establishes
game-world/location authority or completeness of semantic candidate enumeration.

## Focused acceptance

| ID | Demonstration | Status |
| --- | --- | --- |
| RAW-FENCE | Empty prefix, captured cursor, unprocessed receipts, later processed records, old/new selection and exact returned bytes/clocks | Owned SQL fixture |
| RAW-SCOPE | Borrowed connection refuses without acquiring a lock; literal outer RR refuses; new backend cannot reuse old fence | Owned SQL fixture |
| RAW-INTEGRITY | Selected slot mismatch, changed raw artifact after successful read, restored source exact readback | Owned SQL fixture |
| RAW-RACE | Actual raw-table lock barrier; authority changes between admission and locator retrieval; final checker refuses | Owned SQL fixture |
| RAW-CAPABILITY | Existing-port-only login, default READ ONLY session, raw-table SELECT denied | Owned SQL fixture; full runtime capability audit remains separate |
| RAW-COMPLETE | Complete prefix/index application, all-candidate/uncertainty enumeration and legacy Store adapter equivalence | OPEN |
| RAW-LIFECYCLE | Charged reservations, bounded scheduler/abort slots, receipt/collector/file/backup integration | OPEN |

The exact ignored fixture has three generated records, at most2MiB per raw/encoded
artifact, one owned disposable PostgreSQL cluster, a120-second deadline and20ms
cooperative256MiB logical/allocated checks. Startup is not continuously sampled;
walks can miss transients or block, and periodic checks are not an absolute quota.
It cleans only its own cluster, archive and roles. No live server, private payload,
retained report, original dump or operational command is used.
