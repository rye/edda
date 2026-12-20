# Legacy canonical mapping contract v1 — bounded non-commerce slice

Owner: lead integrator. Read/field bridge gate: R27 scoped PASS at
`f0d2c581870dfc6e237a77cf0213880b6e2860bf`. This package adds a compiled
source-specific mapper and a guarded retained-island storage proof. The mapper
and retained admission API remain test-only. There is no operational converter,
operational progress/resume implementation or server activation here. The later
compiled binding and additive0041 contract is in LEGACY-PROGRESS.md.

## Immutable result and evidence

`legacy_adapter::adapt(&Retained)` returns `Ready(Box<Ready>)` or
`DeferredCommerce(Reference)`, or refuses unsupported evidence. Ready's private
fields couple the canonical input with the exact old reference used to build it;
crate consumers get immutable accessors. It is not deserializable from a request.
The guarded retained writer consumes that packet, not separately supplied input
and reference. It checks Live identity, current old reference, repeatable snapshot,
old/MARKET exclusions and a fresh directory/root context before replacing details.

The mapper uses the reviewed per-field bridge, not fresh Spansh clock selection
or old overlay presentation. Field supports use transformation
`edd-legacy-canonical-v1/field-v1`; their LegacyObservation witnesses remain the
bridge's stable original-value/stamp tuples. Original source labels and winning
legacy clocks survive. No label is promoted to a verified artifact SHA. Original
raw dump evidence already absent from the old store is not fabricated.

Legacy IDs must be unsigned JSON integers, matching the actual old `id()` parser.
The old domain string parser is a different interface; it does not authorize
string IDs in these retained records. u64::MAX stays lossless through canonical
text keys. The old store's explicit Live namespace is preserved.

## Fixed field mappings

| Retained source | Canonical destination | Evidence/semantics |
| --- | --- | --- |
| `id64`, `name`, `coords` | directory key/name/XYZ | Independent name and coordinate stamps; exact source coordinate evidence when f64 representation differs. No region selection during retained conversion. |
| `population`, `allegiance`, `government` | external system metadata | Their own field stamps, including observed zero. Missing/null does not erase an existing winner. |
| Body `bodyId`, `id64` | preferred identity/address/explicit alias | Numeric IDs only. Reuse bijective alias reducer; never match by name. Retain original identity field facts in focused source extensions too. |
| Body `name`, `type`, `subType`, `mainStar`, `spectralClass`, `isLandable` | typed body fields | Separate retained clocks; false differs from unknown. Recompute external primary classification after all alias/field merges. |
| Body `surfaceTemperature` | Kelvin | Existing bounded temperature type and source unit mapping. No inference from another quantity. |
| Body `materials` | atomic percentage composition | MaterialKey normalization; collisions refuse. Original names in `eddington.legacy-v1/materialSourceNames`, separate from identically named raw source fields. |
| Body `parents` | source-kind/game-ID chain | One retained field; unresolved ancestors stay source references, not invented relationships/FKs. |
| Station `id`, `name`, `type`, `carrierDockingAccess`, `services` | stable market identity and station details | Independent stamps; supplied empty services remains observed empty. No inventory snapshot is created from station metadata. |
| Non-consumed identity/time/unknown fields | `legacy-baseline` extensions | Keep their own stamps and exact raw values, including date/updateTime and misleading timestamps maps. Unsupported units stay source-specific. |
| Recognized `signals` object | stamped partial extension observations | Each historical wrapper leaf has its own clock/support. Preserve the leaves; never manufacture a whole-wrapper stamp. Empty retained object gets explicit untimed structural evidence. |

The same proven body/station alias reducer merges retained members. Input arrays
can differ from canonical ordering; support paths still identify the original
expanded stamp map. Raw field names cannot overwrite generated material evidence
because those namespaces differ. Unknown market-like or encoded content still
passes fail-closed inspection; it is never smuggled into detail extensions.
Canonical input and detail logical byte caps remain64MiB.

## Untimed relationships

The old writer did not stamp member containers. A nested station's body association
is therefore retained structural evidence, not a game observation with a borrowed
body/station updateTime. Its fact time and original_timestamp are unknown. Source
schema is `edd-legacy-retained-structure-v36`, source
`legacy-baseline-retention`, transformation
`edd-legacy-canonical-v1/structure-v1`, digest scope LegacyObservation.

The stable structural witness hashes system key, identity-keyed logical relationship,
its reported value, and the structure schema label. Chunk/ordinal/receipt time and
array position do not enter that witness. The support path records the actual
retained structure location. Existing `eddington.v1/parentBodyEvidence` lineage retains
original association observations when a later explicit alias changes the canonical
parent identity. A structural relationship is not made fresher by another field.

## Commerce boundary — not a V1 exclusion

This first mapper slice defers the entire record when any non-null recognized
market/shipyard/outfitting wrapper is present, including an empty inventory. It
returns the old reference, leaves authority untouched and does not mark conversion
progress. It creates no snapshot or new detail tree for that record. Unsupported
market-like extensions likewise refuse atomically.

This is an explicit temporary implementation boundary, not permission to omit
commercial records from final conversion or to treat an empty snapshot as unknown.
Old queries/writers remain active. The separate commerce stream must preserve
atomic commodity-list stamps, independently winning wrapper metadata, original
available evidence and true zero/empty semantics without claiming that a stitched
legacy object was an original whole snapshot. These deferrals block final retained
conversion/cutover acceptance until handled or retained under an explicitly audited
compatibility path. No extra byte allowance or visibility split is introduced.

## Admission and publication

Existing source/index/detail writers retain their region18 admission for new trees.
The new private test-only retained admission requires an actual old reference and
explicit old exclusion. It admits retained islands without changing source import
selection, EDDN scope/name resolution or existing public APIs. New details still use
normal directory reconciliation, sorted roots/chunks, transactions, FKs, semantic
validation and pack/unpack. A newer V1 fact is not overwritten by an older copy.

The dedicated converter must acquire old session exclusion3671360037 while idle,
BEFORE BEGIN and the fresh RR snapshot. A lock SELECT inside an existing RR
transaction can wait while retaining an older snapshot. Then read/validate reference,
prepare MARKET, take directory/sorted roots/chunks, reconcile, recheck reference and
publish bound progress in the same transaction. Release only the owned session-lock
acquisition; discard the dedicated socket if cleanup cannot be established. The
prototype fixture follows this order. A pg_locks ownership check alone cannot
prove the lock predates the snapshot; the operational wrapper must own that lifecycle.

## Durable conversion binding — subsequent compiled contract

S7's read-only audit found that the existing four-column conversion_progress row
cannot distinguish adapter policies. Lead accepts a new nullable32-byte
`conversion_binding` digest via additive0041. The compiled descriptor and pure skip decision, sequential
registration and exact schema-delta audit are specified in LEGACY-PROGRESS.md.
Migrations 0036–0040 are immutable. The base source import revision identifiers
are independent of conversion. NULL/older bindings remain
historical evidence and cannot skip work. Revalidation must preserve newer V1 facts.

A current digest must bind versioned conversion policy (initially non-commerce),
full mapper/read/field bridge, legacy codec, canonical/reconciliation/physical codec
rules and the conversion contract. Skipping additionally requires the same current
old reference under exclusion/fresh snapshot and retained target membership. Missing
old references never delete new facts or history. Deferred/failed conversions do not
advance or relabel progress. This is per-row binding, not global generations.

Dependent progress/CLI implementation requires review of that exact compiled
contract and its focused proofs. Registration applies39→40→41 sequentially,
validates precisely the41 delta against saved40 shape and preserves old rows.
Coverage must explicitly accept audited40/41 while keeping the legacy-presence flag
independent of skip eligibility. Source-import credentials remain unable to mutate
conversion progress or read raw baseline data; do not widen that role. New-column
denials, NULL/current/stale binding, changed reference/missing membership, snapshot-
before-wait, rollback/cancellation and backup preservation all need focused tests.
The current proof intentionally writes no conversion_progress row.

## Shared fixtures and demonstrated slice

`tests/fixtures/legacy-canonical.json` specifies independent field stamps/outcomes:
unsigned maximum, fallback/game aliases, conflicting names, per-leaf signals,
unknown-time relationship, material spelling/collision, scientific numeric token,
empty services and a misleading clock override. Pure tests preserve input authority
and reject unknown/malformed evidence and recognized commerce without partial output.

The owned SQL proof seeds two actual old baseline observations plus an EDDN overlay,
reads through the verified bridge under old exclusion, maps/stages one whole system,
and proves rollback, exact first read, pack→unpack equivalence and preservation of
newer overlay/canonical facts. It separately proves ordinary source admission stays
regional and retained admission refuses missing old/MARKET locks, prior directory
locks and stale reference. Old source reference remains unchanged; no progress or
coverage completion is invented. Synthetic records and periodic allocation bounds
provide no capacity forecast or live conversion acceptance.
