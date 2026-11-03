# Fenced raw-read work allowance v1

Contract ID: `edda-commander-read-work-v1`. This additive boundary bounds encoded
artifact work for a single caller operation. It changes no SQL port, grant,
authority, fence lifetime, source-import fingerprint or existing reader behavior.
It supplies no memory/storage reservation, market allowance, scheduler, deadline,
verified observation context or normalization permission.

## Why a logical page bound is insufficient

The existing replay page returns at most256 records/4MiB logical raw lines. Each
locator can refer to a different artifact, each admitting up to8MiB encoded bytes.
Even a one-record selected result verifies the underlying bounded page, including
later records clipped from the returned result. The result size therefore does
not bound the encoded artifact bytes examined. A request must admit actual cache
misses before opening those artifacts, not infer work from its output count.

## Interfaces and charges

`ProcessedReadBudget::new(pages,artifacts,encoded_bytes)` accepts finite positive
limits: at most64 page attempts,256 artifact attempts and64MiB charged encoded
bytes. These are maximum work limits, not a claim that an operational companion
request can afford those limits. The type is neither Clone nor Copy. Construct
one per declared operation and pass the same mutable value through every page,
selected record, segment, candidate and retry in that operation. Do not reset it
after a partial or failed proof. A separately admitted background turn may have
its own budget, but cannot relabel an incomplete page as indexed or complete.

The new `read_fenced_processed_page_with_budget` and
`read_fenced_processed_record_with_budget` reuse the existing fenced checker and
return the same opaque ProcessedReadPage. Each attempted public call charges one
page before scope/sequence checks or SQL. Even empty-prefix reads and invalid
selection attempts consume that page. Page refusal happens before further work.

Every artifact cache miss in the underlying replay page:

1. Requires the SQL locator's expected encoded length to be1..8MiB.
2. Admits and charges one artifact and `expected_length + 1` encoded bytes.
3. Opens/reads through the existing private, no-follow, single-link artifact
   reader with **expected length**, rather than8MiB, as its read bound.
4. Performs the original strict decode, artifact SHA/length/count, slot,
   event/metadata/sequence and authority/watermark checks.

The extra byte reserves the bounded decoder's possible overflow sentinel. A
file already larger than its expected length fails metadata admission before
content decoding; growth during a read is still limited to expected length plus
the sentinel. Shorter, changed, replaced or invalid artifacts never produce a
successful page. A cache hit inside the same page incurs no extra artifact
charge. A later page or selected read re-verifies the artifact and charges again;
there is no caller cache that bypasses integrity checks. Later records verified
but clipped by an older fence still consume their actual artifact charges.

Admitted work remains charged when opening, decoding, integrity, final authority
checking or cancellation fails. A denied artifact admission increments neither
artifact nor byte count; its public page attempt remains charged. The budget
only moves forward. `usage()` returns counters, never raw locators or content.
`ProcessedReadLimit::{Pages,Artifacts,EncodedBytes}` provides a downcastable,
sanitized limit error. Invalid locator lengths and integrity failures remain
errors, not empty results or permission to select another favorable candidate.

The byte counter is a conservative bound on admitted encoded content reads,
including sentinels, **not measured filesystem I/O**. Metadata queries, directory
lookups, cache effects, readahead, allocation/decoder expansion and transient
copies are not represented as physical I/O or allocated memory. Page count also
bounds repeated fixed metadata/SQL calls; it is not a SQL execution time limit.

## Preserved compatibility and remaining gates

Existing `read_processed_records`, unbudgeted fenced reads and construction
callers preserve their prior behavior. The old implementation body is shared
with an optional budget; the old path supplies None and keeps its original8MiB
artifact cap. No default server route begins using the new path. The test-only
context-index fingerprint includes the new reader work source, invalidating an
ephemeral cache when this implementation changes. The twenty source-import
fingerprint inputs and migrations remain unchanged.

Production companion integration must use an explicitly admitted budget for
every raw proof operation. It still requires physical reservation/accounting of
all market-specific state and transient buffers within the single1GiB pool,
bounded owner scheduling/read slots/deadlines, the reviewed authority epoch and
immutable original attempt, complete matching candidates **and uncertainty**,
full segment verification and unanimous snapshot binding. The original journal
authority remains charged to the overall236990713146-byte ceiling. Work counters
grant no additional allocation, retention or backup allowance.

Filesystem calls remain synchronous and nonpreemptible. A timeout/cancellation
must retain the owning worker/read slot until blocking work ends. This library
does not create background work or close someone else's connection. The existing
cooperative-owner integrity assumption remains: selected reads cannot detect
arbitrary mutation of unrelated historical files after complete index creation.

## Focused proofs

- Pure budget proof: invalid envelopes, independent exact limits, monotonic
  charges, no reset after refusal and sentinel accounting.
- Owned filesystem proof: exact generated artifact equals the old reader;
  undersized admission and grown file fail before decode; charged failed attempts
  stay charged; exact restoration succeeds. One generated record<2KiB; no PG.
- Existing exact owned raw-reader fixture: two records share one artifact,
  repeated selected reads charge again, empty pages consume only a page, byte/
  artifact/page refusal preserves counters, later clipped artifacts are charged,
  grown artifact refuses at length admission and a restricted READ ONLY session
  gets exact bytes using only the existing ports. Prior integrity/snapshot/scope/
  same-connection-reopen proofs remain in that same three-record fixture.

The SQL fixture retains its120-second deadline and256MiB20ms cooperative
logical/allocated sampling. No actual private journal, source/report, live server
or operational normalization is exercised. Sampling is not a quota or absolute
transient peak; independent review and recorded command provenance remain required.
