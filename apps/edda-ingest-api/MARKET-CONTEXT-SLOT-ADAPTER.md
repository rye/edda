# P11: checked-page slot-store adapter contract v1

Lead-owned compiled contract and bounded assignment. R43 passed the unused typed
mapped component only; ContextIndex still owns its original Vec. This contract
adds sealed append/storage and fixed page staging, with no production consumer,
physical-profile support, owner receipt or normalization authority. R45 passed the implementation gate. P11 is integrated as test-only code;
independent integrated-result review is pending.

## Compiled store and staging interfaces

The private storage_contract sibling under market_context_index.rs defines:

- SlotStore: initialized()->&[Slot], capacity()->usize,
  append(&[Slot])->Result<(),AppendFailure>, extent()->Extent.
- Only Vec<Slot> and reviewed MappedSlots implement its private sealed bound.
- Extent::HeapValues{bytes} means actual reported Vec capacity times Slot size,
  a LOGICAL value-storage quantity, excluding allocator metadata/retention.
- Extent::MappedSpan{bytes} means the FULL requested page-rounded mapping span,
  including unused capacity, not measured resident memory or a process quota.
- PreparedSlots: new(), push(Slot), as_slice(). One fixed array of 256
  MaybeUninit<Slot> values is typed-initialized before exposing its prefix.

Both stores check checked length addition and entire remaining capacity BEFORE
first mutation. Heap pushes then fit existing capacity and cannot grow; mapped
append reuses R43's typed whole-slice method. No source interpretation, await,
allocation or fallible admission occurs after the first accepted slot is written.
A failed append preserves the initialized prefix. Borrowed slices prohibit safe
mutation/destruction while live. There is no grow/reset/clear or receipt/refund API.
The heap remains a reference component, not physically covered by this contract.

PreparedSlots does not certify a raw page, fence, enrollment, cursor or market
context. Its stack allocation and parent index metadata are EXTERNAL to mapping C
and remain unaccounted physically. It never assumes zero bytes valid for bool or
Option and never serializes padding. Its lifetime borrows its single initialized
array. Slot is currently Copy and has no destructor/nested owner; any type change
needs this safety contract re-reviewed. Stage overflow preserves its prior values.

The exact pure controls compare both sealed stores at capacity/failure edges,
keep heap logical versus mapped-span units distinct, reject full staged pages
before either store mutates, and prove fitting stage publication. Existing
ContextIndex<'static> Send+Sync is a compile-time regression control. Three R43
mapping controls remain passing. No raw authority page is fabricated for these
component tests. The integrated P11 fixtures now exercise actual checked-page integration;
their SQL execution is worker evidence pending independent result review.

## Bounded worker ownership

Reuse the existing P checkout and preserve its P1–P10/P8 history and known pending
legacy_conversion_session test wiring. Verify the reviewed dispatch, original
1d813ca, canonical7a4c3c6, runtime92a0a78, R36/84a72ec, R38/ac295ac, R40/2236382
and R43/628115d ancestry. Verify the exact old P8 duplicate wiring is already in
dispatch before saving/removing ONLY that duplicate for merge. No reset/rebase,
new checkout, nested agents or unrelated merge resolution. Shared policy conflicts
return to lead; no source/report/private payload reads or operational CLI.

Worker owns market_context_index.rs and new market_context_index_storage_tests.rs.
The only pending test wiring is a child declaration in existing
market_context_index_tests.rs; leave it uncommitted and return exact bytes/hash:

```rust,ignore
#[path = "market_context_index_storage_tests.rs"]
mod store_modes;
```

As a descendant of the existing tests, reuse source/raw/append helpers and normal
commander bootstrap/profile/authority ports. No second raw reader or manufactured
ProcessedReadFence/Page. Bounded fixture setup orchestration may call existing
ports; do not duplicate a decoder, classifier, semantic proof or authority checks.
Existing test helper bodies/fixture bytes must remain unchanged.

Narrow test-only visibility adjustments are explicitly authorized if needed for
the adapter: Slot's TYPE visibility (all fields stay private); mapped_slots and
storage_contract module/type/method visibility up to pub(crate) WITHIN the existing
cfg(test) index tree. The exact affected items are MappedSlots/new/Failure,
SlotStore/AppendFailure/Extent and PreparedSlots/new/push/as_slice. No method body,
signature, unsafe block or production export change is authorized in those shared
component files. No new lint suppression. Escalate a need to change those contracts.

## Index integration and compatibility

Keep ContextIndex::new(scope,max_entries,logical_byte_limit) as the existing default
heap interface. Preserve its finite count/logical-byte limits and edge/error behavior.
Default heap mode MUST remain Send+Sync; do not infect it with a non-Send enum variant
or add unsafe Send/Sync. A private generic storage parameter with a heap default is
one suitable implementation, not a new public API requirement. Mapped mode remains
owner-thread-bound. No runtime selector, route/startup/collector/SQL-worker integration.

Add only an internal test constructor for mapped mode with explicit max_entries,
logical limit and full-mapping limit. Bounds are data, not accepted ReservedCharges.
It must refuse invalid/admission/OS failure without heap fallback. Max_entries is
semantic and must hold even if Vec reports more capacity. The heap logical diagnostic
uses actual reported capacity; mapped requested C remains separately labelled.
Index metadata and fixed staging must not silently become part of C. No total
physical support, operational R or physical refund is created.

Use the same slot/Segment/key helpers and authority gates. Validate one WHOLE checked
page into PreparedSlots plus proposed through/segment BEFORE touching store or index
state. Preserve 256-record/4MiB raw-page checks, unsigned consecutive sequences,
source offsets/generations and unknown-event/matching-uncertainty behavior. Admit
max_entries before one store append. Publish proposed cursor and segment only AFTER
successful whole append, with no await/fallible source conversion in between.

Preserve exact error policies: AuthorityChanged/MalformedPage/Capacity poison
completeness as before, leaving prior storage/cursor/segment unadvanced; PageOrder
remains non-poisoning refusal. Already invalid indexes do not repair themselves.
Unknown/malformed semantic source events remain uncertainty entries when the
existing classifier says so, not silent omission or a new whole-page policy.
Empty checked pages and pages without retained slots advance only their existing
valid cursor/segment semantics. Failed preparation cannot publish a prefix.

Enumeration borrows the initialized slice with unchanged historical clipping,
max_examined/max_matches, matching uncertainty, full segment references, original
key meaning (no world/system filter) and fresh live authority gate. No storage handle
can outlive its owner; no serialization/rebind of old fences or cache bypass.
R38 raw readers, R39 agreement and R40 work ownership/production actor files remain
byte-identical. Default existing callers keep their signatures and behavior.

Deliberately extend the PRIVATE index policy fingerprint to include mapped/store
component source when the adapter consumes them. Configuration/extent labels must
distinguish storage modes without claiming allocator support. This private policy
change is expected. Preserve all 20 dump SourceFP, 12 retained, 8 raw reader and
6 historical migration inputs; no SourceRun rebind or new grants/schema is permitted.
No existing authority permission or shared capacity pool is widened.

## Exact owned acceptance

Use real checked pages from one existing OnlineArchive/owning Ingest connection.
Generate at most 64 records and <=2MiB per raw/encoded artifact, reusing the existing
14-record context fixture where possible. Every mapping per proof <=1MiB, at most
two mapped stores live. No real report/source/private history/live DB access.

Prove heap/mapped equality at prefixes0/5/10/14 or equivalent fixture boundaries:
complete candidate references and matching-uncertainty outcomes, old-fence results
after later competing world/system evidence, empty pages, raw page replay/order
refusal and live-authority/open-incarnation rejection. Preserve all existing heap
fixtures; do not derive authority from matching raw strings alone.

Exercise a page whose earlier records would fit but total stored slots exceed
max_entries: both modes retain old initialized prefix/through/segment and invalidate
completeness consistently. Prove invalid logical/mapping limits before publication,
full mapping span held when used length is zero/partial/full, and no fallback.
Do not weaken uncertainty/ordinal checks to make fixture input pass.

Run two exact ignored fixture selections separately: a new mapped-store composition
and the existing heap checked_pages_enumerate_all_candidates_and_uncertainty_atomically.
One owned PG cluster at once, <=256MiB logical/allocated20ms monitoring, <=120seconds
per named proof. Acquire the shared fixture slot from lead before PG work; pure
implementation/compilation may proceed while another worker owns it. Cleanup only
owned resources and signal release. No other process management or server actions.
Run six exact component tests (three common storage/staging controls and three
Unix mapping controls) and focused prior pure compatibility controls; no
blanket test invocation. API Clippy may use ONLY its prior collapsible_if/drain_collect
exceptions. Run cargo fmt --all and diff checks. Both isolated Cargo output dirs.

Bound the NEW gate+worker evidence <=64KiB (gate<=24KiB, worker<=40KiB), separately
from S11's already bounded measurement packet. Capture exact commands/exits,
source/test/visibility/wiring hashes, complete raw logs and frozen binary identity;
retain failures truthfully. Samples prove neither quota nor absolute peaks or
compiler-to-SHA attestation. Return focused commits; lead owns final integration
and independent result review. No production mapped-index adoption follows.

Whole profile stays Unsupported while ANY decoder/SQLx/page/classification/fence/
queue/reply/output/allocator/kernel/retired/original component lacks accepted bounds
and ownership. The fixed one 1 GiB market pool and overall 236990713146 ceiling remain.
Physical owner/audit/publication, durable attempts/legacy authority/commerce,
receipt/file/transport/backup lifecycle, capacity/cutover/live load/activation and
source retirement remain OPEN.

## Portable common boundary correction

R45 passed the bounded adapter gate. The heap default must remain available
without the Unix mapped module. The common sealed contract and PreparedSlots are
therefore siblings of mapped_slots, with no reference to that Unix module. The
MappedSlots trait implementations live in the existing cfg(unix) mapped module.
Import Extent/PreparedSlots/SlotStore from storage_contract; gate mapped constructor
and type paths with cfg(unix). Sealed module visibility may be raised to pub(crate)
inside this test-only tree where required; implementations remain restricted to
the reviewed heap and mapped stores. No shared method or unsafe body changes.

The moved mapped append trait signature uses std::result::Result explicitly,
because the mapped module has its own Result<T> alias for mapping failures.
The host source-import harness compiles the actual common file with no mapped
module or libc dependency, using a dummy fixed Slot. It proves that import
boundary only, not non-Unix cross-compilation, real Slot layout or authority.
Unix-dependent component controls are cfg(unix); the added heap/staging control
runs without that dependency. The private index fingerprint must consume both
common and mapped sources after integration.

P11 must preserve its owned dirty implementation while consuming this correction,
retain its allowed visibility tokens, and resolve only module/import placement and
those visibility conflicts. Preliminary proof logs predate this correction. Two
final exact owned SQL selections may be rerun under the original bounds to bind
the final source; no broader test selection or new operational work is authorized.
