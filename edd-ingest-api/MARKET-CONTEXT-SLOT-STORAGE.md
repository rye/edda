# Fixed mapped slot-storage component v1

Lead-owned test-only prototype following R42 and the read-only P10 component map.
The existing ContextIndex constructor, Vec backing store, two-pass page reducer,
selection, raw authority and agreement behavior are unchanged. A private Unix child
module compiles a candidate MappedSlots store only for exact component tests.
No production consumer, arena/allocator API, supported context profile, prepaid
owner, ReservedCharges or normalization capability is introduced.

## One useful component

R36 Slot/Pattern/Clock contain fixed-size values without nested heap ownership.
This is the smallest plausible storage seam: a fixed region can retain those
values without a second serialization codec. Copying R38's already allocated
Vec/StoredRecord page into a general byte arena would instead add overlap; it
would not replace the current reader/decoder allocations.

MappedSlots accepts ONLY the existing private Slot type. It requests one private,
anonymous, read/write mapping at a system-selected address, no file or executable
mapping. Capacity must be positive and <=16,384 slots. Payload multiplication,
page rounding and isize limits are checked, and the full rounded length must fit
the explicit caller-supplied component limit BEFORE mmap. Page size is queried
and must be positive, power-of-two and compatible with Slot alignment. MAP_FAILED,
null or misaligned results refuse without allocator fallback. OS mapping failure
is checked in source; tests do not force an actual native mapping failure.

The owner has fixed-size metadata, no Clone/serialization/raw-pointer/exported
handle/grow/reset method, and a zero-allocation PhantomData<Rc<()>> marker keeping
it on its owning thread. Fields are private. All mutation needs &mut self; exposed
slices borrow &self, so ordinary safe callers cannot append, unmap or destroy the
mapping while a returned slice remains live.

## Initialization and publication safety

A successful mapping is NOT treated as an initialized array of Slot. In particular,
Rust bool/Option validity and padding are not inferred from anonymous zero bytes.
Append first admits the whole incoming slice against remaining slot capacity.
Typed ptr::write initializes each destination from a valid Copy Slot; then, with no
await, allocation or fallible operation in that interval, it publishes the new
initialized count. Failed admission preserves count and all existing values.
Only that initialized prefix is exposed as a slice; unused slots/padding are never
read as values or raw serialized bytes. An empty prefix still has a checked
nonnull/aligned pointer within its retained mapping. Slot currently owns no
heap/destructor. A future type change needs this safety/coverage review again.

Every slice lies within ONE mapping and is at most isize::MAX bytes; its lifetime
is tied to the owner borrow. Drop uses only its original mapping address/length
for munmap and performs no ledger/receipt mutation or refund, even if unmap fails.
Separate old/replacement stores each retain their FULL mapping cost. Returning a
permit, dropping a handle or a successful unmap is no whole-profile refund proof.

These assumptions follow Apple's [mmap manual](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/mmap.2.html)
for the tested macOS host, and Rust's [initialization rules](https://doc.rust-lang.org/std/mem/union.MaybeUninit.html)
and [single-allocation slice safety contract](https://doc.rust-lang.org/std/slice/fn.from_raw_parts.html).
Other Unix targets are not independently certified by these tests. Runtime checks
bound geometry, but this does not prove successful later page faults or residency.
No source text from these documents is vendored.

## Charge boundary and mandatory unknowns

The truthful storage component statement is: one owner requested and retains a
successful mapping with page-rounded capacity C, accesses only admitted initialized
slots, and reports ALL of C independent of current used length. C is requested
mapped span, not measured RSS, physical resident pages, a kernel-overhead bound or
a hard process quota. Logical size_of metadata is not additive physical accounting.
The full C would have to be prepaid before operational construction; this prototype
has no connection to that future capability and cannot perform that admission.

The following remain explicitly uncovered by this component:

| Component | Existing allocation/lifetime outside the mapping |
| --- | --- |
| Fence/authority | Profile/backend strings, cloned fences and per-open Arc |
| Classification | Scalar and normalized-time Strings, parser/error scratch |
| Artifact input/cache | Vec bytes, decode records, old/replacement cache overlap |
| SQL/page | Locator JSON, SQLx buffers, cloned StoredRecord/fence/page vectors |
| Proof segment | Cloned JournalRecord vector/strings and semantic parser scratch |
| Original attempt | Snapshot, private attachment, immutable durable evidence |
| Work/control | Tokio channel/semaphore/oneshot/Arcs, clients/control clones |
| Reply/output | Generic T and caller-held/serialized/send buffers after permits |
| Runtime/OS | Allocator-retained memory, thread stacks, mapping/kernel overhead |
| Replacement | Old mappings, workers, snapshots and failed cleanup overlap |

Whole-profile support requires accepted conservative bounds and enforced ownership
for EVERY retained/transient/external/output/retired component, including replacement
and runtime/OS overhead, plus aggregate fresh admission and actual epoch exclusion.
ANY unknown keeps that profile Unsupported. Declaring a hash-shaped allocator
fingerprint in R41's wire cannot manufacture these proofs. This component is not
registered as a supported allocator profile and vends no whole-profile capability.
All costs remain inside the existing single 1 GiB market pool and fixed
236,990,713,146-byte overall ceiling. No operational numeric R is selected.

## Exact acceptance and next gate

Three individually exact component tests cover checked rounding/overflow/invalid
limits, actual small mapping and initialized-prefix appends, full-capacity/no-growth/
no-partial-write behavior, distinct replacement mapping coexistence, and the SAME
key/uncertainty matrix using R33/R36's existing slot classifier and native borrowed
slice clipping. Values are compared by fields, never uninitialized padding bytes.
Every actual component mapping has a 1 MiB maximum; at most two coexist in a test.
These are synthetic component limits, not approved allocations or memory samples.
No PG, source/report/private payload, file mirror or server is used by these tests.

The 17 prior individually exact candidate/key/index/agreement/work tests are
compatibility controls. Existing index runtime source reconstructs byte-for-byte
by removing only the trailing mapped_slots module declaration. R38 raw readers,
R39/R40 resolver/queue bodies, source fingerprints and migrations remain unchanged.
Adding that test declaration changes the private index/agreement policy fingerprint;
this unused prototype has no registered operational allocator fingerprint.

Before replacing ContextIndex.slots, freeze/review the typed storage adapter and
publication/capacity contract, then prove the actual checked-page application and
historical-fence enumeration through both stores, including failure atomicity.
Do not manufacture a ProcessedReadPage from component test data. The component
tests create no prefix/authority certification. Full physical coverage, owner/
publication/fresh audit, production scheduling, durable attempts/legacy authority,
receipts/files/transport/backups, capacity and cutover remain open.
