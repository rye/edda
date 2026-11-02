# Companion context key and uncertainty contract v1

Lead-owned, compiled under tests only. This extends the R30 candidate kernel with
the key classification needed for complete candidate enumeration. It creates no
index, authority certificate, backend port, upload route or normalization path.

The lookup key is the unsigned MarketID and the losslessly normalized original
observation instant. Equivalent timezone spellings are one key. World and system
are deliberately absent: different worlds or systems are competing proof results
which enumeration must expose, rather than filters which can hide a conflict.
Original timestamp spelling, raw bytes and capture/receipt clocks remain unchanged.

`market_context_keys::classify` accepts one complete UTF-8 raw journal line only
after its caller has verified source authority, hash, identity and sequence. It
returns a private `Market(LookupKey)`, `NotMarket`, or `Uncertain(pattern)`.
Neither key nor pattern is a serializable authority object. Parsing alone never
certifies enrollment, source continuity, completeness or observation location.

Each uncertainty component is either known or a wildcard. A malformed clock with
a known MarketID can match every instant for that market; an invalid ID with a
known instant can match every market at that instant. Missing/unknown event kinds
retain whatever key components are safely known. Malformed JSON, duplicate known
identity keys, unframed input, or lines exceeding the existing 1MiB protocol bound
produce global wildcard uncertainty. Unknown event names are not evidence of
absence. Only the fixed, reviewed non-Market event sets shared with R30 may return
`NotMarket`; this result says nothing about that event's validity inside a semantic
proof segment. R30 still checks the complete intervening segment.

Known scalar strings retain at most128 bytes; clocks admit at most64 and decimal
IDs at most20. Complex/oversized values are consumed without constructing their
complete Value trees and become unknown. The raw input and JSON parser's own
bounded scratch are still real memory costs, not an allocator quota. Escaped keys
and strings are decoded before classification; parser errors fail closed.

`fingerprint()` binds this source, the candidate source, canonical contract,
protocol and additive companion wire sources, mapping revision and key version.
It is a future private-cache invalidation input, not a change to the frozen dump
source-run binding. No source-import fingerprint input or historical migration is
changed by this contract.

## Obligations for the next index/authority implementation

A complete selection through an immutable captured fence must include every exact
key match AND every uncertainty pattern which can match it at or before that
fence. A favorable attachment cannot select away a deferred or conflicting event.
Later travel or later candidates cannot change the original fence. Every matching
event must independently satisfy the verified-authority and complete-segment
contracts and agree on one SystemKey before normalization can be considered.

Retain uncertainty with the same completeness significance as positive matches.
Capacity failure, partial-page application, missing authority, epoch/fingerprint
change or lost metadata cannot produce an apparently empty complete result.
Eviction may invalidate the entire certification and return it to Building; it
must not discard an adverse match while certifying a surviving favorable one.
Selective pruning and reservation/allocator accounting are not frozen here.

Reuse the actual OnlineArchive owning Ingest worker and legacy Store authorities
identified in the saved S8 audit. Do not use a second journal mirror, the market
query role, current commander location, labels, or an unbounded per-upload scan.
Archive absence certification remains subject to the existing cooperative
immutability/ownership boundary; selected positive checks cannot attest every
historical byte against arbitrary out-of-band mutation.

All market-specific entries, uncertainty, container overhead, proof buffers,
staging, durable attempt metadata and backups count within the approved single
1GiB market pool. This contract allocates no extra allowance or numeric sub-pool.
Shared original journal authority remains within236990713146 bytes overall.

## Requirement-to-test checklist

| ID | Demonstration | State |
| --- | --- | --- |
| KEY-EQUIVALENCE | Equivalent timezones, full unsigned maximum, different world/system retained as the same lookup key | Pure test |
| KEY-UNCERTAINTY | Known-ID/unknown-time and known-time/unknown-ID patterns match an independent expected matrix | Pure test |
| KEY-FRAMING | Duplicate keys, malformed/unframed/multiple lines and record overflow cannot certify absence | Pure test |
| KEY-EVENTS | Reviewed non-Market kinds distinguish enumeration from segment validity; unknown/complex identity remains uncertain | Pure test plus all six R30 regressions |
| KEY-COMPLETE | Authority epochs/fences, complete page publication and all-match selection, negative metadata retention and allocation reservations | Test-only bounded SQL-page index now exists; physical reservations, legacy adapter and production consumer remain OPEN |
| KEY-LIFECYCLE | Receipt recovery, bounded scheduling, source revalidation, collector/API/file/backup integration | OPEN |

Synthetic tests use at most64 records and2MiB total input; the largest negative
is1MiB+1. They start no database or application server, open no private payload,
and establish no capacity or normalization acceptance.
