# Draft V1 executable contract

This crate is deliberately not wired into runtime ingestion, migrations or queries.
`VERSION` is a draft version. It is not a passed contract gate or permission to
start dependent workers. Existing domain values are reused rather than replaced.
The lead owns changes to this interface, fixtures, SQL identities and decisions.

## Rules already executable

`tests/fixtures/rules.json` contains independently enumerated expected outcomes
consumed by the reference-rule tests. The same fixture must be used by storage,
adapter and query implementations once the full contract passes review.

- System identity is `(world, address)` with canonical u64 decimal **string** on
  the wire; reuse `edda_domain::SystemAddress`. Database constraints must reject
  noncanonical strings (including leading zeros) and values above u64 max.
- Directory fields are identity, name and XYZ only. `DirectoryEntry` rejects
  additional fields during deserialization. Provenance/selection/membership and
  mutable star classification live in separate relations.
- Coordinate storage uses finite f64 XYZ in Ly within ±10,000,000 Ly; source
  decimal lexemes/precision must remain in source-namespaced provenance/extensions
  when f64 would lose semantic precision. Addressing alone uses 1/1024-Ly ticks,
  `floor(value * 1024)`; negative values use floor, not truncation.
- Roots are 1024-Ly cubes at fixed origin (0,0,0). Integer tick bounds are
  `[min,max)` per axis. Root selection uses Euclidean division. Child number is
  `(x_high as u8) | (y_high << 1) | (z_high << 2)`.
- Compact cell identity is 20 bytes: big-endian i32 roots X,Y,Z, then big-endian
  u64 sentinel-prefixed 3-bit path. Readable form is `v1/x/y/z/<octal children>`.
  Maximum depth is 20 (1 tick leaves). Bounds remain outside packed payloads.
- Split after 1024 systems or 4 MiB of encoded canonical details, including
  retained provenance/extensions, whichever is exceeded. Whole systems remain
  together. A single system may exceed split targets up to 64 MiB; at maximum
  depth, a cell may exceed targets without subdividing further. More than 64 MiB
  for one reconciled system is a deferred/error outcome, preserving old authority.
  Hard maximum encoded chunk size is 64 MiB, including the envelope/provenance.
  If a depth-limited multi-system cell or an exceptional system plus its envelope
  would exceed that cap, defer the incoming write atomically and report it;
  preserve previous authority. Never bypass the cap with a reservation.
- Addresses are independent of input order; **the resulting subdivision tree is
  allowed to depend on import/transition history**. V1 splits but never merges.
  Reconciliation results remain order-independent for the same observations.
- Region classification uses actual XYZ, ignores finite Y for region identity,
  and exactly freezes upstream Rust f64 arithmetic: subtract origin, multiply by
  83, divide by 4096, floor. Values outside the 2048-square map are unclassified.
  This is a pinned community approximation, not official exactness. The preserved
  boundary case deliberately differs from the historical research script.
- Initial import binding requires dump-wide index + region-18 details and binds
  artifact SHA-256, parser, classifier, transform, contract and world. Equality of
  every field is required to resume. Old checkpoints cannot resume this contract.
- Record categories satisfy scanned = selected + outside + invalid/unlocated.
  Duplicates are a secondary record metric. Unique-system counts are separate.
  Successful completion requires both EOFs, all required index/detail commits
  and zero invalid/unlocated or failed/deferred records. EOF with invalid records
  remains an explicitly partial outcome; it does not establish index completeness.
- Market allocation includes payload/provenance/current/index/ordering/coverage/
  access/LRU/latest-history/staging-replacement bytes. No approved default exists.
  Fixture budgets are synthetic test values and convey no operational approval.

## Transition and consistency contract to implement and prove

These obligations still need executable SQL fixtures and independent review.

Each chunk has externally queryable bounds and a packed/unpacked state row. There
is exactly one authoritative detail representation in committed logical state.
Packed payload is JSONB with column COMPRESSION lz4 and STORAGE EXTENDED. Migration
must verify PostgreSQL support and audit attcompression/attstorage. This configures
TOAST eligibility; it does not guarantee compression or out-of-line placement.
Unpacked state consists of complete system-detail/body/station and related rows,
including focused source-namespaced extensions and complete provenance. Directory
and membership remain in either state. No generic entity replacement is allowed.

Lock order: migration lock (only for schema work), spatial root advisory locks in
lexicographic `(world,root)` order, existing chunk rows in compact-ID order, then
system keys in `(world,address)` order. A split locks the root, so a membership
lookup used to plan a write must be repeated after obtaining that root lock.
Readers do not acquire chunk locks. V1 detail writers, splits and pack/unpack all
obey this order; the old EDDN overlay keeps its existing independent entity locks.
Never acquire old entity locks while holding new chunk locks. Readers reconcile
overlay winners; V1 does not rewrite old EDDN authority.

Replacement details are constructed and validated in the same transaction as
membership/state publication. Validate identities, completeness, FKs, semantic
digest and extension/provenance preservation before removing the previous
representation. Any failure/cancellation rolls back. Old MVCC tuples and local
replacement tuples may coexist and their peak bytes require reservation. Split
publication creates child payloads/rows, moves all memberships, and removes parent
authority in one commit. Bounds can persist for internal nodes without details.

The application façade owns a read-only REPEATABLE READ transaction covering
directory, membership, details and overlay reconciliation through response
construction. It must not silently inherit READ COMMITTED from an arbitrary caller
transaction. A caller-owned transaction must prove equivalent isolation before
any lookup or be rejected; a nested savepoint cannot upgrade its snapshot.
Serialization failures retry the whole request within the existing route deadline.
Tests must suspend execution between membership lookup and detail retrieval while
another connection commits pack/unpack/split, and prove one consistent answer.

## Still required before the contract gate can pass

Draft domain aggregate types and source mappings now exist in `canonical.rs` and
`SOURCE-MAPPINGS.md`; final SQL identities and physical envelopes are not complete.
Preserve original source/schema/transform identity, relationships,
observation times (unknown stays unknown), units and supporting provenance. A
field winner is ranked by known observation instant then canonical semantic hash;
unknown time is older than known. Receipt/import time never establishes freshness.
Equivalent observations retain supporting provenance under bounded storage;
the exact provenance representation and limits remain to be frozen.

Missing/null observations preserve existing values. Bodies/stations are partial
member observations; omitted members and empty member lists do not delete known
entities. Explicit market empty snapshots differ: they supersede older stock as a
whole fact. Unsupported scientific units remain source-namespaced, not converted
by guesswork. Extensions can be promoted only forward, with time/provenance
preserved and explicit conflicts tested. A dangling source parent reference stays
an unresolved relationship; do not invent an internal FK target.

Markets must never be present in chunks or extensions. Extract recognized nested
market snapshots into the separate lifecycle with stable world/market identity,
original location/time and provenance. Unknown market-like content must be held
outside chunks in a budgeted, access-scoped quarantine or defer the system
atomically; never silently discard it or preserve it inside an unknown extension.
The detector, quarantine bounds and exhaustive field mapping still need contracts.

The budget proposal must measure every market structure listed above, plus charge
WAL, migration/replacement overlap and operational margin to the overall ceiling.
No production market schema/load/eviction starts before the user approves a number.
Public resolution may use only public evidence. An independently authorized
commander resolver may combine that caller's private evidence without copying its
payload, provenance, existence, access or ordering markers to public relations.
Resolve winners before stock filtering/limiting in both spatial and sparse query
strategies, including newer zero/empty snapshots, delayed replay, expiry and gaps.
Retention-marker aging/size bounds must prevent resurrection while respecting the
hard 30-day observation-age limit and privacy. These remain unresolved contracts.

Migration registration, data conversion, application activation and source
retirement are distinct. The lead must freeze additive schema/audit registration,
retained baseline conversion with timestamp/hash winners, concurrent old-writer
catch-up/barrier rules, grants, API/MCP compatibility and backup/restore fixtures.
If existing baseline writers need operator quiescence, provide exact stop/replay/
restart steps; never pause them from implementation tools. EDDN capture/writers
remain active with their current scope. Rollback before activation leaves old
authority untouched; rollback after new V1 writes needs a proven reverse path or
an explicit write-loss limitation. No after-write rollback promise exists yet.

The first proof remains adapter → permanent directory → packed details → unpacked
domain rows → an existing query entry point, with shared semantic/concurrency
fixtures. No dependent implementation worker may start from this draft commit.

## Prototype physical evidence

The explicitly ignored `candidate_contract_storage` test uses only an owned
PostgreSQL fixture, capped at 256 MiB by the existing fixture checks and 120 seconds
by the test timeout. Checks are periodic and cannot guarantee zero in-flight
overshoot; this is a tiny synthetic prototype, not an absolute filesystem quota.
`tests/contracts/measurement.sql` is a measurement schema only. It is not a
registered migration, accepted final layout, RLS/authorization implementation or
application API. No application code consumes it.

At 1,000 synthetic 366-commodity snapshots, the measured market relations used
15,024,128 allocated bytes including heap/TOAST/indexes, current/ordering state,
source support, access/LRU and ten staged replacements. Original synthetic JSON
was 27,377,755 bytes. Generated WAL was 37,926,376 bytes for the whole measured
directory/market workload, not market-only WAL or retained WAL allocation.
The fixture verified LZ4/EXTENDED catalog settings and SQL unsigned-ID rejection.
No compression/out-of-line guarantee is inferred from settings alone.

The directory's 3-D GiST alone grew to 18,440,192 bytes for this collinear,
incrementally inserted sample. A fixture-only rebuild grew it to 20,774,912 bytes.
This is an unresolved adverse-distribution result; rebuilding is not a proven
remedy. Do not forecast dump-wide overhead from it or claim this index is ready
for the full load. A representative/adversarial storage investigation remains a
capacity blocker. The reported cluster allocation after rebuilding was 101,619,125
bytes; the timed test passed in 7.59 seconds including setup/cleanup.

These figures exclude existing private latest/history files, full canonical detail
relations, real source distributions, production WAL retention, authorization and
retention machinery, backup overlap and additional migration/replacement peaks.
The existing 17 private history files were separately measured at 2,383,872
allocated bytes. No market budget number has been adopted or proposed as fitting
the full regional workload. The physical schema and missing structures must be
settled before the user receives a defensible budget proposal.
