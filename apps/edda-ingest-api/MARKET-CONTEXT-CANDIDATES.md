# Private market context: semantic candidate kernel v1

Lead-owned executable contract; compiled under tests only. No upload route,
collector, storage, authorization or market query changes. The accepted additive
wire contract remains in crates/edda-journal-protocol/COMPANION-CONTEXT.md (R23).
This is one subroutine of the still-open authority verifier, not a verified context.

## Source evidence and declared policy

The historical [Frontier Journal manual v34](https://hosting.zaonce.net/community/journal/v34/Journal_Manual_v34.pdf)
(2022; PDF pages5,10,15,20,45–46) describes version fields in headers/LoadGame,
Docked's MarketID/SystemAddress, docked Location's station identity, and Market's
separate inventory file. It does not require SystemAddress on Market. The Market
example pairs an Outfitting event with a different timestamp, so it cannot establish
an exact association rule. These are source-field facts, not a guarantee of every
current client event. No manual example is copied into the shared fixture.

The [EDMC project's world documentation](https://github.com/EDCD/EDMarketConnector/wiki#supported-game-versions)
associates3.8 with Legacy and4.0 with Live after Update14. The linked Frontier news
page returned403 during this check. The kernel conservatively supports only numeric
3.8/4.0 version strings with2–4 components and timestamps on/after2023-01-01UTC.
That floor is an internal supported-observation policy, not an asserted exact split
instant. Betas, future versions and earlier headers defer. A valid LoadGame must
classify consistently with the file's header. Missing/unknown world stays unknown.

Station-specific association and the neutral/movement event sets below are lead
policy to be independently reviewed, not claims that the source authenticates the
game or proves no uncaptured history ever existed. No actual private journal/file
or source payload was opened for this work.

The subsequent [M6 source audit](../../docs/evidence/galaxy-tiered-v1/companion-source-shapes-m6.md)
confirms that mandatory LoadGame version presence, exact4.0 support and exact
journal/file timestamp matching are conservative support policies, not upstream
field-presence or synchronization guarantees. It changes no frozen mapping rule;
absent/unsupported evidence continues to defer pending a reviewed revision.

## Compiled contract

`market_context_candidate::evaluate(snapshot,attachment,records)` takes one original
v1 snapshot, a wire-valid bound v2 attachment, and a header-to-referenced-Market
segment inclusive. Output is a private `Verdict::Candidate(Candidate)` or an explicit
deferred reason; contradictory reference/raw identity returns error. Candidate has
only SystemKey and the original snapshot SHA; it implements neither Serialize nor
Deserialize and contains no private stream/event/collector/commander references.
It is NOT a `VerifiedMarketContext` and must never directly authorize normalization.

Admission: <=16,384 records, <=16MiB raw lines combined, <=1MiB each, file IDs<=256
bytes, event kind<=128 bytes, clock/version<=64 bytes. Admit size before record
hashing/semantic parsing. Internal smaller budgets exercise exact count/byte edges
without allocating oversized fixtures. Production entry always uses the frozen caps.
No filesystem, SQL, writer, clock refresh or current-position lookup occurs.

The referenced first/last record IDs and full source hashes must agree. The first
record begins at source byte0; same opaque file generation, consecutive unsigned
transport sequence and exact byte offsets are mandatory. Exact raw bytes include
CRLF; embedded extra lines reject. This does not establish enrollment, archive/SQL
agreement, full prefix availability or complete candidate enumeration.

Event clocks normalize without rounding, precision loss or invented receipt times.
They must be monotonic in the segment. The final supported Market has the exact
market identity and same normalized instant as the original file. Equivalent time
zone spellings are accepted; there is no nearest-event/tolerance heuristic. Original
snapshot bytes, timestamp spelling and capture clock remain unchanged.

A Docked record, or Location with Docked=true, can establish an explicit
MarketID/SystemAddress station anchor. Both IDs use lossless unsigned encoding;
canonical decimal strings are accepted alongside JSON unsigned integers. No station
name, generic commander XYZ, current location or ID-derived position supplies an
anchor. Market's optional source address is a consistency check, not a substitute
for this first policy's station witness. Both supported file address spellings must
agree. A mismatched market/absent anchor defers; conflicting addresses defer.

`neutral()` and `clears_station()` in the frozen Rust source are the complete event
policy, not extensible mappings. Known travel/uncertain movement/session events
clear station association; unknown events defer the segment. LoadGame clears the
anchor and rechecks world; Commander/Shutdown/Continued also clear inherited world
until a consistent LoadGame. A subsequent conclusive Docked/Location may establish
a new anchor. Remote/carrier interfaces with insufficient original evidence defer;
a matching station label or today's commander centre cannot repair the proof.

Known-field JSON duplicates, malformed IDs/events/clocks, gaps, replacement
files, unsupported revisions and invalid chronology never manufacture context.
Unknown journal fields remain private in retained authority; the kernel does not
convert or discard that authority. Commerce values stay in the original file for
the existing common market adapter/lifecycle after a future verified verdict.

## Mandatory authority gate before normalization

The future server-owned verifier must authenticate enrollment, establish a verified
contiguous retained prefix through the immutable fence, verify selected SQL facts
against raw archive authority, and enumerate ALL supported matching candidates
using a bounded, integrity-checked index/selection. The attachment is a hint, not
permission to select just its favorable event. Candidate keys must all agree;
conflicts, incomplete enumeration, unavailable relevant authority or resource limits
defer. Unsupported evidence cannot be silently asserted complete.

That selection/index contract and its allocation/retention lifecycle are NOT frozen
by this segment kernel. Do not rescan unbounded history per upload or trust mutable
convenience fields without raw verification. Do not create a second market store,
LRU, query resolver, budget or private normalized pool. Any retained market-specific
lookup metadata/staging/backups charge the approved single1GiB pool; shared original
journal/legacy authority remains charged to the fixed overall ceiling.

Only after the authority gate may the server pass verified SystemKey, unchanged
Market.json and its original SHA to companion_market, and preserve original clocks
through ReceiptClocks and the shared market lifecycle. Current commander position
remains query-centre input only. Private authority references never enter normalized
provenance or public responses. V1 captures without proof remain durable/deferred;
a delayed upload or world switch cannot recompute its original pending association.

## Requirement-to-test checklist

| ID | Expected result | State |
| --- | --- | --- |
| CAND-STATION | Docked/docked Location, explicit unsigned maximum, Live/Legacy, same observed instant, original zero stock/raw SHA/capture unchanged | Shared synthetic fixture and pure tests |
| CAND-BOUNDARY | Beta/old/unknown world, LoadGame disagreement, undock/jump/unknown event, backward/malformed clock, missing/mismatched station, explicit address conflict defer | Pure mutation fixtures |
| CAND-INTEGRITY | Sequence/byte gaps, replaced files, duplicate identity keys, raw tampering, count/byte/record limits refuse candidate | Pure mutation and bounded-budget fixtures |
| CAND-AUTHORITY | Authenticated enrollment, complete verified prefix/fence, all-candidate selection, agreeing/conflicting candidates, raw/mirror integrity, indexed resource bounds | OPEN; not established by this kernel |
| CAND-LIFECYCLE | Original clocks/private refs, idempotent receipts, file/DB crash replay, expiry/LRU/quota, backup/restore, delayed travel/world changes through real entry points | OPEN; no route/collector activation |

The shared fixture contains five generated records (<2KiB combined raw), with
independent Python SHA-256 event/file witnesses and fixed expected key. Negative
mutations reseal only synthetic identities to reach the intended semantic branch.
Largest pure negative is one1MiB+1 line (<2MiB fixture); no PG or live service is
started. These tests give no capacity, full authority or live acceptance claim.
