# Companion work ownership v1

Contract ID: `edda-companion-context-work-v1`. Test-only queue/owner composition;
no production route, SQL worker, collector or server is activated. This bounds
outstanding jobs and cancellation ownership. It is **not physical memory admission**,
a new market allocation, a durable receipt or a complete production scheduler.

## Admission and one owner

`channel<T>(capacity)` returns clonable Client handles and one non-clonable Owner.
Capacity is explicit1..64 and covers queued jobs, running jobs and completed replies
awaiting consumption/discard. No operational capacity is selected here. A request
contains a fixed32-byte key, monotonic deadline, cancellation metadata and reply
port. Raw snapshots, journal segments and executable closures are not enqueued.
The key is a private lookup hint, not authentication, enrollment or durable attempt
authority. This component neither deduplicates keys nor changes their meanings.

`submit(key,timeout)` admits a positive timeout<=60 seconds and acquires an owned
permit without waiting. Busy/closed/invalid admission returns a static failure.
The owner must resolve a key against the future authenticated durable-attempt
store, perform physical admission and load original inputs **inside** the admitted
work. Queue admission itself does none of those steps. The existing archive owner
and owning Ingest connection remain the authority; no mirror or extra archive
open is introduced.

Each `try_turn`/`recv_turn` handles exactly one queued item, including a cancelled
or expired one. It does not silently drain a whole queue or scan history. The
future production actor must interleave ingestion/maintenance and bounded context
work at these turn boundaries. Context index rebuild must use R36's single bounded
page per background turn; this primitive does not implement that background loop.
It does not change the existing construction reducer/startup loops.

## Capacity lifetime and cancellation

The permit moves with the request, then its active work, then any buffered reply.
While admission remains usable, it is released only after actual work has ended
and the reply is consumed/discarded. Active-owner abandonment instead permanently
closes the gate; returned permit counts then provide no usable admission capacity.
Dropping a queued caller marks cancellation but does not release the owner's
capacity before it handles or discards that item. An unconsumed completed reply
also cannot accumulate outside the outstanding-job bound.

Ticket::wait uses its own deadline and rechecks control before returning a result,
including when reply and timer become ready together. Dropping/aborting the
waiting task marks cancellation. It never aborts the owner future, closes the
owner's SQL connection, releases the owner's permit or unlocks another actor.
Control can be cloned to check cancellation; no clone carries a permit.

`Job::run` executes a closure supplied **by the trusted owner**, not by the queued
request. It checks control before starting and after actual work finishes. Late
results are discarded; closed admission, elapsed deadline and cancellation take
precedence over publishing a result. Source errors can be mapped to static failure
codes rather than exposing private raw/SQL details to the caller. This read-proof
primitive is not a cancellation protocol for durable writes or normalization.

An active future abandoned by its owner closes the whole gate before releasing
its permit. Already queued items and future admission fail Closed; returned
permits cannot reopen that gate. Owner drop also closes admission and its receiver.
This prevents new context work overtaking an abandoned SQL operation. It does not
claim the server-side statement immediately ended, recover the connection or
manage other processes. A replacement owner requires separately established old
worker termination, authority, reservation and rebuild conditions; constructing a
new queue is not proof those conditions hold.

## Agreement checkpoints and blocking operations

`resolve_controlled` shares R39's resolver body and checks owner control before
selection, after successful selection, between candidates, before/after each
successful checked raw page, before/after successful semantic evaluation and
around successful final fresh authority capture. Errors already refuse agreement;
the enclosing Job also rechecks control before publishing any outcome.
Existing resolve supplies a no-op checkpoint, preserving the original bounded
test-only behavior. The agreement fingerprint includes this work policy source.
R23/R30/R33/R36/R38 helpers remain unchanged.

Checks are **cooperative boundaries**, not hard preemption. An in-progress SQL
read is allowed to finish on the existing owner connection; it is not abandoned
because its caller stopped waiting. A synchronous filesystem call cannot be
preempted here. R38 still bounds the underlying page's aggregate encoded work;
there is no new per-artifact cancellation hook. Only after the current operation
returns can a checkpoint stop further pages or evaluation. The owner keeps its
slot throughout. Request deadlines bound caller waiting, not server cleanup time.

The existing SQL backend runs its owner on a blocking worker using the runtime
handle. Future integration must retain that separation so synchronous archive
work cannot block the HTTP Tokio scheduler. Pure tests exercise that actual
spawn_blocking/block_on ownership pattern. No production worker is spawned by
this component; `Job::run` itself spawns nothing and provides no abort handle.

## Accounting and unreleased production boundary

Count limits are not allocator quotas. Channel blocks, semaphores, control/reply
Arcs, fences, allocator overhead, original managed snapshots, generic output T,
source decoder/page overlap, proof segments, retained indexes and replacements
must be charged separately. A consumed output may still be retained by its caller;
its memory/serialization/send buffers need lifetime accounting after this work
permit is released. This prototype tests bounded scalar/Decision outputs only.

All market-specific costs remain in the **same1GiB pool** alongside market tables,
files, staging and backups; shared original raw authority remains under the fixed
236990713146-byte overall ceiling. The existing backend64MiB in-flight reserve is
not reused as an uncharged context allowance. Fresh physical reservation/admission
is still OPEN and blocks production use. Dropping a work object proves neither
allocator nor filesystem reclamation.

Durable authenticated original attempts, fair production actor integration,
physical reservations/freshness, legacy Store adapter, receipt/file/transport and
coherent backup lifecycle remain required. No VerifiedMarketContext, normalization
write, source retirement, layout adoption, live load or activation is released.

## Focused acceptance

- Queue test: finite limits, total capacity, one-item skip, cancelled/expired
  queued work, completed-reply ownership, owner closure and static errors.
- Single-thread Tokio/blocking-owner test: heartbeat progresses during blocked
  synchronous work; request timeout and actual waiting-task abort return without
  releasing capacity; owner completion discards late values and permits exact
  retry. Retaining Control never retains/duplicates a permit.
- Active-owner abandonment test: abort after work starts permanently closes gate;
  queued/future jobs refuse even when permits return.
- Existing26-record owned SQL proof: hold raw_index with a separate fixture-owned
  transaction; observe the actual owner's SQL wait, then timeout/abort its caller.
  While the table remains locked, capacity stays Busy. Release only that blocker;
  the resolver observes cancellation after the read, discards output, and reuses
  the same owning READ ONLY connection for exact agreeing retry. The fixture alone
  disables its short lock_timeout to avoid mistaking a SQL timeout for cancellation.

The three pure async tests use bounded timers/channels and no database or server.
The SQL fixture retains26 generated records,<=64/2MiB authority/artifact bounds,
one owned cluster,120 seconds and256MiB logical/allocated20ms sampling. No source,
retained report or actual private payload is opened. Sampling is not an absolute
peak/quota and startup is not continuously sampled. Independent review is due.
