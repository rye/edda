# Retained atomic market field bridge v1

Lead-owned compiled read contract, test-only until independently reviewed. This
bridge does not normalize, resolve historical location, create a market head,
separate baseline wrappers or mark conversion progress. Whole-record commerce
deferral remains unchanged in the existing mapper/P8 lifecycle.

## Retained source and immutable output

Read exactly the world/kind=station/decimal-market-ID row in edda_galaxy.entity.
A repeatable-read/serializable caller snapshot is mandatory. World is explicit;
Live/Legacy/Unknown never merge. No current position/name join or lookup is used.
Output is privately constructed AtomicMarket with immutable key/value/stamp/time/
seal accessors and no request deserializer or public serializer.

Reuse expand_provenance and compact_provenance from the actual old writer.
Round-trip equality refuses unsupported, unused or malformed dictionary content
instead of silently dropping it. The market field's expanded stamp is
`[canonical UTC winning clock, original whole-batch observation hash, source]`.
A provenance exception must select its actual field revision; v[0] is not always
that revision. Neither evidence.observed_at (a batch maximum) nor station/root
update times substitute for the field clock. Year-1 sentinel remains unknown while
its original legacy clock survives. Unsupported/noncanonical clocks, malformed
witnesses or excessive source labels refuse, preserving old authority.

Keep the existing lowercase64-hex batch hash as a LegacyObservation witness only.
The retained market generally cannot reconstruct that original patch batch or raw
input. No evidence row or field rehash makes it a verified original source digest.
Old JSONB may already have changed numeric spellings; this bridge preserves the
retained logical values without claiming original numeric tokens or lost extensions.
Unknown retained values remain exact here; a later converter must independently
validate canonical quantities/semantics and preserve surviving unsupported fields.

The separately computed field seal is canonical-JSON SHA-256 of:

```text
["edda-legacy-entity-market-field-v1", MarketKey, retained_market_value, expanded_market_stamp]
```

It seals retained field state, not an original observation. Unrelated name/position
changes leave this seal unchanged; market value/stamp/world changes do not. The
independent shared fixture records its Python-computed expected seal. A future
location capability must bind this exact key/seal and prove observation-time system
identity separately. Matching labels/current address/shared batch hash alone cannot
construct that capability. Reader output is never a Ready normalization packet.

Missing/null market is unknown/absent, not authoritative empty. A retained
`commodities:{}` is an explicitly retained empty atomic inventory. Zero survives.
No current/older market is manufactured or selected by reading another field.
The old projection has already discarded some history, equivalent support and
extensions; this bridge neither repairs those from stitched baseline leaves nor
claims migration completeness. Full converter acceptance must report such gaps.

## Read bounds and consistency

Before client transfer/decode, SQL CASE admission checks UTF-8 text sizes:
full retained entity<=4MiB, provenance<=64KiB. Individual returned market encoding
must also fit the existing2MiB snapshot bound. Smaller private test budgets verify
exact edges without giant synthetic data; normal entry uses fixed maxima. Oversized
or malformed input refuses without writes. Full entity keys are needed to verify
lossless provenance dictionary expansion; only the market field becomes output.
SQL size probes can still de-TOAST/materialize source values on the database server;
these are client-transfer bounds, not a server-memory quota. Caller operational
query/deadline/admission controls and exceptional-record reporting remain required.

One indexed PK read in the request snapshot obtains both data and provenance.
No writer lock, GUC, timestamp or schema is changed. The caller owns its transaction.
A failed read leaves its caller responsible for transaction cleanup. READ COMMITTED
is refused even for an absent row. A later publisher must revalidate/lock its exact
field seal: EDDN can change the atomic projection without changing the old baseline
reference or taking the old-baseline exclusion. No current-position inference or
arbitrary legacy-vs-canonical digest rank can resolve competing retained evidence.

## Requirement-to-test gate

| ID | Expected result | Demonstration |
| --- | --- | --- |
| AM-FIELD | Exception revision/own clock/hash/source, independent seal, world scope, zero, unknown clock | Shared fixture and pure tests |
| AM-LOSSLESS | Empty differs from null; malformed/unused provenance/witness refuses | Pure mutations |
| AM-SNAPSHOT | Actual old writer field clock differs from batch evidence maximum; unrelated update keeps seal; new atomic empty has new seal; old reader keeps old seal; null update preserves empty; worlds remain separate | Owned SQL proof |
| AM-BOUNDS | Exact UTF-8 row/provenance limits accepted, one-byte less refused; READ COMMITTED/corrupt provenance refused; no market promotion | Owned SQL proof |
| AM-PROMOTE | Verified original-location capability, newer unresolved zero/empty barrier, original-value fidelity and source reconciliation | OPEN; no normalization released |
| AM-SEPARATE | Every baseline commerce leaf has durable verified authority/pin, no chunk leakage, atomic reference/progress publication, entity-only delta catch-up | OPEN; old whole-record deferral remains |

M5 read-only evidence and proposals are retained under
`docs/evidence/galaxy-tiered-v1/legacy-commerce-m5.md`. New reference/pin/barrier/index
metadata must fit the existing1GiB pool. New payload archives do not acquire an
overall-only rollback exception by name. No source/legacy authority is deleted or
retired by this read bridge, and no role/grant or existing EDDN/query behavior changes.
