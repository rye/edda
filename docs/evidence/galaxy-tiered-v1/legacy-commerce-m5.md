# M5 read-only legacy commerce intake

Received audit of immutable lead4d043209c78e3bd4872121893477f829cd1b1ffa,
compared with original1d813ca0268a27ebc2cb210daed9b5c6966cb622. Worker checkout
stayed b57a486c3984b42534a6888e78ab78b112cbdb74 with its known two-line validation
wiring unchanged. No edits, builds, tests, SQL, payload reads or service actions.
These are inspected code facts and recommendations, not runtime acceptance.

## Verified findings

- chunks.rs:119–161 reconciles market wrappers recursively. Commodity array and
  wrapper leaves have separate `[clock,source]` stamps; no whole-wrapper stamp.
  Null does not delete prior winners. The same walker exists at the original base.
- lib.rs:600–623 reconciles entity.market as one top-level atomic field. The retained
  shape is `{system:label,commodities:{symbol:item}}`. expand_provenance(:531–557)
  selects that field's actual revision, including exception indices.
- Spansh projection selects the incoming market.updateTime (:515–524); EDDN uses
  the original message timestamp (:286–303). chunks.rs:239–254 projects incoming
  observations, not a stitched old baseline. evidence.observed_at is the MAX clock
  over an entire patch batch (:635–644), not the market field's clock.
- The original observation hash seals world plus sorted whole patch batch. Remaining
  entity fields cannot generally reconstruct it. Preserve as LegacyObservation;
  neither field rehashing nor a surviving evidence row proves original raw bytes.
- Market's system is a label. Position/address is separately reconciled, sometimes
  only label-bearing; shared batch hash does not establish historical association
  because repeated station patches can share a batch. Existing current name joins
  and carrier time checks are compatibility behavior, not original-location proof.
- Old commodity projection retains a finite known subset. It preserves zero and
  authoritative empty lists, ignores absent/null list updates, and rejects missing/
  non-u64 stock. Arbitrary extensions/history/support may already be lost. JSONB
  values do not attest original numeric spellings. Do not fill gaps from differently
  stamped baseline fields or assert that a whole original raw snapshot survived.

## Accepted lead constraints and remaining gate

An independent atomic retained-field reader may preserve that exact value and its
own clock/hash/source in one snapshot. It does not by itself authorize market
normalization. A separately verified location capability must bind the exact market
field seal. Current position, labels, current uniqueness or shared batch hash alone
are insufficient. Unknown location remains deferred. Independently supported
position context may be preserved separately; newer incompatible position evidence
must continue hiding historical inventory rather than moving it to today's system.

Whole-record commerce deferral in the current non-commerce policy/P8 remains.
Separation into new details requires a NEW policy/binding and atomic registry for
EVERY recognized commerce leaf/reference (including auxiliaries/unknown wrapper
leaves). No payload or clock map may hide in details/extensions. A newer unresolved
zero/empty baseline list must not permit an older positive projection to become
current. Equal-clock uncertainty cannot be ranked using unrelated legacy versus
canonical digests. A reviewed resolution barrier is needed before any such promotion.

A chunk/ordinal alone is not durable rollback authority: compaction removes unused
chunks. Future separation needs an approved immutable authority or reviewed pinning.
No new market archive acquires an overall-only exception by being called rollback.
New reference/pin/barrier/index metadata charges the existing1GiB market pool;
original shared source/approved legacy rollback artifacts retain their documented
overall classification. Missing authority, allocation, bounds or pin capacity refuses
publication. Entity-only EDDN updates need delta revalidation independent of unchanged
baseline progress. No marker may falsely certify full commerce conversion.

## Required independent fixtures before the dependent gate

Divergent list/updateTime stamps; same-clock stitched leaves; market field time vs
batch evidence maximum; original batch hash unreconstructible; unrelated name/
position updates preserve the market seal; zero/empty/null; already-lost extensions/
history and invalid retained quantities; moved carriers/label collisions/separate
position stamps/repeated batch patches; newer unresolved zero/empty vs older stock;
compaction invalidating unpinned references; immutable rollback dereference after
recovery; entity-only changes despite stable baseline; details/reference/progress
atomic rollback. These remain future acceptance work, not passed tests.
