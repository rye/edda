# Context prepayment arithmetic and wire seed v1

Lead-owned compilable seed following the read-only P9 intake at2236382. This
freezes charge arithmetic and bounded publication data only. It does **not**
implement physical allocation admission, a supported allocator profile, an epoch
owner, file publication, quiescence or startup integration. There is no nonzero
context CLI option or consumer activation path. Existing calculate explicitly
supplies Some(0), preserving its original output and strict VerifiedCharges wire.

The descriptor/codec lives under cfg(test) in src/ledger/context_contract.rs.
WireMatched means exact-byte/shape matching, never ReservedCharges, an ownership
handle, VerifiedMarketContext or permission to normalize. Its fields cannot attest
that declared costs are physically covered or that original attempts are durable.

## Disjoint charge formula

F/D/E retain their existing meanings: deduplicated allocated filesystem bytes,
physical market relations, and external physical market files. H/B/S are physical
history/backups/staging. Let L=min(SQLbefore,SQLafter), U=max(...), and R be a
separately established aggregate **non-filesystem** context prepayment.

```text
delta         = max(D - L, 0)
staging_wire  = S + delta + R
overall_other = F - D - E + remaining_download_reservation + 20GiB

market_check  = U + H + B + staging_wire + 64MiB
overall_check = overall_other + market_check
```

R enters both ceilings once through the market subtotal. It is not an inode,
not part of E and not also added to overall_other. Actual context files, pending
files, metadata and backups still enter their physical categories separately.
Consumer audits substitute their freshly measured SQL relation size for U.

For a future opt-in epoch this is an additive aggregate interpretation of
staging_bytes: the existing strict wire needs no extra field. Nonzero audit data
retains the physical S, physical-minus-SQL delta and non-filesystem R separately.
Zero-context output retains its original keys/formula verbatim. None is unknown
and refuses; it is not zero. All sums are checked. The fixed1GiB market ceiling,
236990713146-byte overall ceiling, separate64MiB backend reserve,20GiB margin and
existing free-disk checks remain. RAM prepayment is not additional disk demand;
unallocated future files need their own applicable disk reservation.

This chooses no operational R. The4096-byte unit fixture is synthetic arithmetic,
not an approved allowance or physical measurement. No new pool, private/public
split or change to dump-wide index/region18 scope is introduced.

## Bounded descriptor and exact-byte sidecar

Descriptor version is context-prepaid-descriptor-v1. Its strict fields bind:

- Installation and checked endpoint fingerprints, database name/OID and canonical
  server-start instant; an epoch nonce is separate from those physical identities.
- Compiled context-policy and allocator-profile fingerprints.
- Complete finite configuration: index entries, queue/handle counts, page/artifact/
  encoded-work limits, matching/segment limits and original-snapshot bound.
- Declared disjoint domain, external, retired/replacement, response and allocator-
  overhead components. Every component must be known; their checked sum must
  equal positive prepaid_peak_bytes and leave the64MiB backend reserve intact.

These are declarations, not measurements. A hash-shaped allocator profile is
not a supported or audited allocator. There is presently **no operational profile
registration or allocator-capability constructor**. R40's count limits and R38's
encoded work do not establish that these physical components are covered. A future
profile must include fence/profile/Arc/channel/decoder/page/segment overlap,
allocator-retained arenas, consumed outputs/send buffers and replacement failure;
unknown coverage must refuse actual allocation.

Publication version is context-prepaid-publication-v1. It contains the full
descriptor, SHA256 of the exact ledger bytes, physical staging and physical/SQL
delta. seal requires those components and R to match both the producer audit and
staging_wire. match_wire requires the entire expected descriptor to match; it
does not accept an uploaded descriptor as its own expected authority. It checks
the original bytes' SHA, not reserialized JSON. Whitespace-only ledger changes
therefore require a new matching sidecar. Missing costs, unknown/duplicate fields,
epoch/profile/config mismatch, omitted R and component overflow refuse.

Ledger input admits at most64KiB, sidecar16KiB before parsing/hashing. Descriptor
strings and numeric limits are finite; serialization uses the existing bounded
writer. Neither data type serializes raw journal references or credentials. Copying
the data can produce another WireMatched value: **that cannot create another
owner or spend a reservation**. This seed supplies no ownership authority at all.

The matcher does not audit current SQL allocation, ledger freshness, roles, file
integrity/namespace ownership, allocator coverage or quiescence. Those mandatory
ports remain unimplemented; this deliberately is not load_prepaid_market_ledger.
The normal load_market_ledger and audit_allocation interfaces remain unchanged.

## Required next boundary before any physical owner

The lead accepts P9's initial single cohosted owner with constant prepaid R for
one epoch, established under explicit operator quiescence. A live reservation
broker is unnecessary for this initial scope. This is a design constraint, not
evidence that current producers/consumers are quiescent or a released file API.

Before first activation or any increase, participating producers/consumers must
be quiesced and drained, including cached old GUC/ledger values and in-flight
operations. No lower-charge old-but-valid ledger may remain usable. The current
producer publication lock alone cannot prove that. The agent never stops services
or terminates other actors to establish the precondition.

The future publisher must fsync/publish the charged ledger before its exact-byte
sidecar. A crash in between leaves a conservative charge; mismatched pairs refuse
context work. Every subsequent producer refresh must retain the active descriptor
and R, or refuse. This protection must apply to the ordinary producer path too;
the current CLI has no ownership-aware refresh and cannot host an active epoch.
Its ordinary-producer refusal guard is specified below.

A checked stable owner-lock namespace and durable active-epoch latch must prevent
two processes spending one receipt. Queue closure, lock availability/expiry, PID,
socket loss or Drop cannot authorize reuse, lowering or replacement while old
workers/arenas/replies may remain. Failed cleanup retains the charge. Replacement
overlap must already fit R or wait for separately established quiescence. No copied
receipt or restored lock/epoch is active proof. Cross-host coordination is outside
this initial cohosted scope and requires another reviewed protocol.

The future MarketAllocationPort must use the existing audited market-query pool
and SELECT-only audit_allocation, separately from private Ingest raw authority.
No grant helper may widen Reader/Interest/market-query raw access. Fresh role,
schema, SQL allocation and ledger/sidecar checks plus a supported physical profile
and actual exclusion are all necessary before vending a non-clonable reservation.
Their exact compiled interfaces must be frozen/reviewed before dependent owner
implementation. Startup, restoration and backup inventories must include the new
metadata files; restore remains quarantined until a new admitted epoch is proven.

## Acceptance of this seed only

Four exact pure tests demonstrate R charged once to each ceiling, unchanged
zero-context bytes/audit, F-D-E/delta/reserve preservation, checked overflow,
unknown/free-space/market/overall refusal (including the exact overall edge),
strict descriptor/component limits and exact ledger/sidecar mismatch refusal.
The original exact formula regression still passes. No PG, real ledger/source/
report/private payload, filesystem publication or owner activation is exercised.

The shared optional snapshot_scoped test helper only gains a targeted dead_code
annotation for default-only harnesses; its body is unchanged. This permits strict
Clippy across ledger test targets without a new runtime/contract lint exception.
Source/base/stage/adapter fingerprint inputs and migrations remain unchanged.
R41 independently passed this seed at aae01b296424a31fbbba028b3de669240683068f.
Physical reservation and all operational gates stay open.

## Ordinary-producer durable stop guard v1

For output `<parent>/<name>`, the reserved stop-marker pathname is
`<parent>/.<name>.context-epoch.json`. Ordinary Publisher::acquire, staging and
pre-rename commit all check this path under the existing producer lock and checked
parent/lock identities. ANY directory entry refuses: empty/malformed files,
directories, hardlinks and dangling symlinks. No receipt parsing is attempted.
Only NotFound means absent; other metadata errors refuse. The guard never creates,
removes, rewrites, trusts or expires this marker. Dropping a producer or obtaining
its now-free lock cannot authorize takeover or lowering the charge.

A future ownership-aware publisher MUST use the same stable producer-lock namespace
for marker creation and every ledger/sidecar transition. It must preserve R or
refuse, retain durable stop state across crashes and require separately established
quiescence for replacement/removal. This change implements only the ordinary
producer's refusal side; no ownership-aware caller, marker creator, cleanup or
activation API exists. The private filesystem acquisition helper grants no public
ownership capability. Out-of-band namespace mutation is outside the cooperative
private-directory/producer-lock trust boundary; these checks are not WORM storage.

Publication's original time-window, database-clock freshness, byte bound, exclusive
pending creation, file fsync, atomic rename and directory fsync remain. Shared
stage/commit helpers are the actual public publish path. Two owned filesystem
regressions prove acquisition/staging/rename refusal, prior-output preservation,
identity-safe pending cleanup and absent-marker compatibility. Three prior exact
filesystem/formula regressions pass. These tests invoke common FS helpers with
synthetic bytes; they do not execute full async publish/database freshness, an
owner protocol, physical reservation or activation. Independent guard review is due.
