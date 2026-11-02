# Bounded companion candidate enumeration v1

Lead-owned executable composition, compiled under tests only. This index is private
metadata over the existing journal authority, separate from the permanent system
directory. It retains no raw journal mirror or market inventory, adds no commodity
resolver/LRU, and supplies no VerifiedMarketContext or normalization caller.

## Checked input, epochs and publication

ContextIndex borrows an opaque ProcessedReadFence from the reviewed commander raw
reader. It starts with cursor0 even when that fence was captured after more history
was processed. apply accepts only a privately constructed ProcessedReadPage with
the same complete authority/open scope and exactly the current starting cursor.
Every record must be the next unsigned sequence and within the page's captured
extent; each page stays within256 records/4MiB logical raw bytes. Random-access
selected pages cannot skip the index's required prefix.

A first bounded pass computes key classifications, segment state, exact retained
slot count and admission without publishing slots/cursor. Only a fully admitted
page is replayed into preallocated slots, synchronously without awaits; slots,
segment and cursor publish together. Immutable checked inputs and deterministic
conversion make the second pass infallible apart from process/allocation failure.
Incorrect page order leaves the prior prefix unchanged. Capacity, malformed page
or authority loss invalidates certification; all later selections refuse. Old
metadata remains retained/charged until the owner discards the cache. A replacement
cache starts at0; it cannot relabel the old cursor as current.

The private fingerprint binds the key/candidate policy, canonical contract, index
source, raw-reader contract/implementation and existing commander archive/profile/
locator/SQL inputs. No dump source-run fingerprint or galaxy migration changes.
All data is volatile; no layout, pointer, fence or ABI memory is serialized.
Archive reopening invalidates the scope even on the same database connection.

## Key enumeration and original fence

R33's exact MarketID/original-instant keys and wildcard uncertainty are encoded
losslessly into fixed-size slots. World/system never filter enumeration. Slots
retain sequence, the exact event-identity hash and a possible complete-segment
starting sequence. Unknown event kinds, malformed JSON and incomplete Market keys
remain uncertainty; they cannot disappear while the cursor advances. Reviewed
non-Market kinds consume no slot, even when unrelated fields are malformed, but
still update segment continuity and remain subject to R30's full semantic checks.
Full raw authority remains in the archive.

select itself captures and validates fresh live scope through the owning archive
and connection. A caller cannot replace that check with a cached current fence.
The original immutable attempt fence must share that scope, be available in the
current processed extent and be fully covered by the index. For delayed attempts,
ProcessedReadFence::at_prefix narrows a server-checked extent to the original
captured cursor; widening refuses. Narrowing is not enrollment authentication or
proof that a collector claim is truthful. Those bindings remain the verifier's job.

A binary search bounds slots at the captured cursor; later matches or uncertainty
do not affect that original attempt. The retained prefix must fit the caller's
explicit examination budget, and all positive matches must fit its match budget.
The maximum retained slots is16384 regardless of larger caller budgets. Bounds
refuse rather than truncate. Matching uncertainty always prevents complete output;
nonmatching patterns remain retained for other keys. There is no age pruning.
An unknown original clock may conservatively block that market indefinitely; a
malformed unclassifiable record can block every key through later fences. This is
an explicit availability limit, not permission to discard adverse evidence.

An Enumeration privately couples the captured fence and borrowed slots. It returns
every matching positive CandidateReference and allocates no result list. Holding
the borrow excludes index mutation. This proves bounded key enumeration only.
References are not observation authority or permission to normalize. A future
verifier must freshly check each exact event identity and read its full bounded
raw segment, evaluate R30 against the original immutable snapshot, and require ALL
matching candidates to succeed and agree on one SystemKey. A favorable attachment
cannot select away another world/system or an unsupported candidate.

## Segment hints

The tracker processes every contiguous source record, including non-Market lines.
A byte0 record can start a possible segment; file identity, byte offsets and source
sequence must stay continuous. Interleaving, gaps, overflow, more than16384 records
or16MiB segment bytes remove the hint until another byte0 start. Only a hash of the
private opaque file generation is retained, not its label or raw content. A missing
hint on a matching Market prevents selection; the matching record is never dropped.

A hint is not a semantic header/world/station proof. R30 still checks the actual
first Fileheader and every intervening record, clocks and station anchor. New
background/page boundaries do not reset a valid segment. Refreshed selected/raw
reads use the exact enumeration fence. Absence remains conditional on the existing
cooperative immutable archive ownership assumptions, not WORM/stat attestation of
unrelated historical bytes.

## Resources and unreleased accounting boundary

Each retained Slot is fixed-size with no nested String/Value/container allocation.
The vector is preallocated once; its reported capacity is included in the logical
guard. The constructor checks explicit logical_byte_limit and entry count before
allocation, checks actual reported capacity afterward, and never grows the vector
while applying pages. Logical retained bytes include the index struct and vector
capacity, including unused slots. No fixed byte sub-pool or new allowance is granted.

This is NOT complete physical/allocation accounting. Borrowed fences and their
profile/Arc allocations, allocator overhead/retained arenas, raw pages, artifact
decode/classification scratch, proof segments and replacement overlap must also be
reserved/charged by the production owner. Failed allocation/refusal or dropping
objects does not prove allocator/physical reclamation. The logical limit cannot
substitute for a fresh aggregate ledger/reservation check or be called a quota.

Before any production consumer, every market-specific cost above and durable
attempt/receipt/file/backup metadata must fit the SAME approved1GiB market pool;
shared original journal authority remains inside236990713146 bytes overall. There
is no private/public normalized split. Physical reservation/admission and lifetime
cleanup are still OPEN and block promotion. The fixture's8192-byte logical guard
is synthetic test input, not an approved operational allocation.

Each apply handles one fixed page; select examines at most16384 metadata slots
plus binary-search work, never rescans raw history per upload. Owning-worker
scheduling/yield, timeouts/abort slots, raw proof limits and total replacement
admission remain required. No background loop, route or collector is started here.

## Requirement-to-test checklist

| ID | Demonstration | State |
| --- | --- | --- |
| IDX-ENCODING | Exact timezone equivalence/u64 maximum and independent wildcard matching matrix | Pure fixed-slot test plus R33 key regressions |
| IDX-SEGMENT | File/byte discontinuity, count/byte edges and overflow cannot restore missing hints | Pure bounded-budget test |
| IDX-PAGES | Actual checked pages, partial Building, skip/replay refusal, whole/split equality, atomic admission refusal and exact logical guard | Owned SQL composition |
| IDX-COMPETITORS | Both matching Live/Legacy events survive; fresh complete segments feed R30 and produce conflicting systems | Owned SQL composition, no promotion |
| IDX-FENCE | Delayed-prefix narrowing; later uncertainty excluded from earlier attempts; live same-session reopen rejects stale cache; rebuild restarts at0 | Owned SQL composition with R35 raw boundary |
| IDX-UNCERTAINTY | Known-ID/unknown-clock, unknown-ID/known-clock and malformed global evidence block every plausible query | Owned SQL composition |
| IDX-LIFECYCLE | Physical reservation, legacy Store equivalence, scheduling, authenticated immutable attempts, durable receipts/files/backups | OPEN; no production consumer |

The SQL fixture reuses the shared R30 synthetic segment and existing raw archive.
Fourteen generated records and at most2MiB per raw/encoded artifact use one owned
PostgreSQL cluster,120-second timeout and20ms cooperative256MiB logical/allocated
checks. Startup is not continuously sampled and transient peaks can be missed.
The fixture asserts that no normalized market schema exists, and cleans its owned
cluster. It opens no real source/report/private payload and proves no capacity fit,
live completeness, source retirement, activation or normalization acceptance.
