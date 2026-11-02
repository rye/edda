# Ephemeral companion candidate agreement v1

Lead-owned composition, wired **only under cfg(test)**. Builds on R23 wire,
R30 candidate semantics, R33 keys, R35 raw authority lifetime, R36 complete
enumeration and R38 aggregate raw-read work. It introduces no route, collector,
receipt, file lifecycle, SQL object, grant, migration or normalized market write.
Its private Agreement is not a VerifiedMarketContext or ingestion capability.

## Original input and authority boundary

`Attempt::bind(snapshot,attachment,fence)` borrows immutable original values for
one invocation. Cheap collector/stream comparisons against the server-derived
fence's CommanderProfile and exact captured_through equality precede bounded
wire/raw identity parsing. The opaque fence must already be supplied by server
authority; the constructor does **not** choose, narrow or manufacture it from a
collector's number, current location or today's receipt time. A fresh processed
cursor cannot silently replace an earlier captured fence.

This is enrollment **consistency with an existing private authority**, not HTTP
authentication or proof of durable first-attempt capture. Rust borrows prevent
mutation while the function runs; they do not persist the original attempt across
restart, restore or retry. Durable authenticated attempt publication, fence binding
and recovery remain OPEN and must precede production use. No caller can deserialize
Attempt, Agreement or Decision. No normalized/public output includes journal,
commander, stream, collector or raw authority references.

## Complete selection, full proofs and unanimity

`resolve(archive,db,index,attempt,limits,work)` runs on the existing archive's
owning dedicated Ingest connection. It never opens another mirror or borrows a
Reader/Interest/market-query connection. Unsupported mapping or unknown original
instant defers. It selects from ContextIndex using MarketID plus the losslessly
normalized original instant, without world/system filtering. Selection captures
fresh live authority, verifies covered original extent and admits every matching
positive **and matching uncertainty** through that fence. Incomplete coverage,
uncertainty, missing bounded segment hints or selection limits defer.

An empty selection defers; it is never an empty inventory. A nonempty selection
must contain the original attachment's exact Market sequence/event ID. The hint
does not select away any other candidate. For every selected candidate:

1. Read its complete header-to-Market segment from fresh checked pages. One shared
   ProcessedReadBudget covers every candidate, page and reread; it is never reset
   after proving a favorable candidate. Underlying later/clipped artifacts remain
   charged by the R38 reader.
2. Admit record/line bytes before accumulating each record, enforce exact sequence,
   and compare the final raw event ID with the indexed ID. For the attachment's
   candidate, its original header reference must also match the actual first row.
3. Derive temporary private candidate references from that actual segment. Only
   header/Market references vary; the original snapshot, SHA, exact timestamp
   spelling, capture clock, mapping revision, stream and fence stay unchanged.
   This derived attachment is internal evidence, never a replacement proof attempt
   or rewritten collector upload.
4. Apply the unchanged R30 kernel. Full byte/file/clock continuity, supported
   header/LoadGame world, historical station anchor, identity and optional address
   agreement remain mandatory. Any deferred candidate defers the entire result;
   integrity/reference errors propagate, with no older/favorable fallback.
5. Require the same original snapshot digest and identical World/SystemAddress
   from every proved candidate. No timestamp/hash/source tie-break selects one
   world or system. Disagreement permanently poisons the local consensus.

Before producing Agreement, recapture live authority and require the same scope
and availability of the original prefix. A later processed cursor may coexist with
the older immutable fence; later travel, matches or uncertainty cannot rewrite
that original extent. Changed generation, archive incarnation, physical binding,
profile/enrollment or owning backend prevents agreement. The existing cooperative
archive-immutability assumption remains: selected positive rereads cannot detect
arbitrary out-of-band mutation of unrelated historical bytes after index creation.

The output contains only SystemKey, original snapshot SHA and matching count. It
preserves the snapshot's bytes and capture clock and performs no market/source
progress, receipt, raw journal or commander writes. It supplies no freshness or
inventory-admission verdict. Even unanimous evidence cannot bypass the shared
market store's age, future-time, eviction/no-resurrection and capacity rules.

## Limits and error behavior

Explicit Limits admit1..16384 examined metadata slots,1..64 matches,1..16384
records per segment and1..16MiB raw line bytes per segment. Smaller admitted values
support exact bound proofs. Each read retains the R38 work caps (up to64 page
attempts,256 artifact attempts,64MiB encoded+sentinel charges); actual caller
allowances may be smaller. Exhaustion defers the whole proof and retains consumed
counters. No partial Agreement, successful subset or truncation is returned.

Only one segment and a bounded checked page are retained at once. Record cloning,
String/Vec headers/capacities, lookup/consensus temporaries and decoder/page overlap
are additional allocations. These logical/work limits are **not physical admission
or an allocator quota**. All added market-specific retained/transient buffers need
an independently established reservation within the existing single1GiB pool;
shared original authority stays under236990713146 bytes. No new allowance follows.

The function spawns no task. The additive test-only
[work owner](MARKET-CONTEXT-WORK.md) supplies a cooperative checkpoint variant and
retains capacity until actual work ends, including after caller timeout/abort.
Existing resolve uses a no-op checkpoint. Physical reservation, production actor
integration and legacy Store equivalence remain OPEN; these prototype slot checks
are not a memory allowance or hard filesystem/SQL cancellation guarantee.
There is no retry that automatically recaptures/rebinds a failed original attempt.

## Bounded acceptance

Two pure tests cover permanent consensus poisoning by world/system/digest conflicts
in both orders, zero-candidate refusal, duplicate agreeing witnesses and all finite
limit edges. The exact ignored SQL fixture uses26 generated records/5-record
segments in one disposable PostgreSQL cluster. It proves:

- One and two agreeing observations, equivalent timestamp spelling, either
  favorable hint, and complete original snapshot/capture-clock preservation.
- Competing Live/Legacy/system observations, matching malformed-clock uncertainty,
  unsupported version/mapping and missing station anchor all prevent agreement.
- Empty lookup, invalid original instant, enrollment/fence/reference mismatch,
  metadata/match/segment/raw-work limits and changed raw bytes fail closed.
- One shared budget exhausts after a favorable segment, producing no partial
  Agreement; earlier immutable fences remain valid after later conflicts.
- READ ONLY composition, unchanged receipt status/no market schema, and same-SQL-
  session close/reopen invalidation. No normalization route is invoked.

The fixture admits at most64 records/2MiB total encoded authority and2MiB per
artifact,120 seconds and256MiB whole-cluster logical/allocated20ms sampling. It
cleans only owned resources. Sampling omits startup and can miss transients; it
is not an absolute peak/quota or capacity forecast. Synthetic fixtures do not
establish live source shapes, durable attempts, authentication, transport/file/
backup lifecycle or operational acceptance. Independent exact-SHA review is due.
