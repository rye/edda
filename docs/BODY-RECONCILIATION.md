# Equivalent body observations across retained tiers

Migration 0025 introduces `whole-observation-v3`. It fixes a reproduced case
where two regional extracts of the same immutable provider snapshot and parser
contained identical body facts, but differed in their distance wrapper/output
hash. The deterministic artifact tie-break could select a BodyDetails-only
copy and hide composition retained by the equivalent BodyMaterials copy.
The failing proof retained one Polonium row while search returned no result and
the body read reported `unhydrated`.

## Exact, versioned equivalence

`whole-observation-v3` defines deterministic precedence for conflicting
observations of the same proven body identity. Selection first restricts
candidates to the body projection family and, where an active normalizer
revision is recorded for the provider, snapshot, and system, to that revision.
It selects the baseline by descending source observation time (nulls last),
then descending source snapshot key, then descending artifact key. A second
bounded correlated selection may prefer a retained-material **whole observation
row** only when all of the following agree with that baseline.

- provider, immutable source hash and paired snapshot key;
- normalizer revision, permanent body identity and source observation time;
- a nonnull, equal `normalized_body_sha256` proof;
- null-safe equal name, landability, arrival distance, temperature, parent chain,
  body type and subtype.

Equivalent candidates sort with retained materials first, then by descending
artifact key.
The baseline remains eligible. Composition always joins to the selected row's
artifact key. No field is coalesced from another observation, and retained
composition from an older parser or newer/different/conflicting source is not
allowed to override the baseline. Corrected unknown fields, and unknown or
evicted composition, stay unknown without cross-source fill. Per-field merging
is out of scope.

Selection preserves competing evidence subject to retention. `read_body`
exposes the selected observation's artifact key, provider, source SHA-256,
observation time, normalizer revision, and reconciliation version. Its conflict
summary counts retained observations and reports whether retained attributes
differ and whether retained percentages disagree for any material key.

The proof hashes the complete original prepared normalized body before tier
filtering removes composition. Both the Rust owner loader and closed restricted
SQL port use SHA-256 over UTF-8 `normalized-body-v1:` followed by the database's
canonical JSONB text for the existing whitelisted full body shape. The proof
includes material-map values, null versus supplied-empty composition, unknown
attributes, identity fields, parents and source time. It omits the geographic
distance wrapper and unrelated manifest metadata. It is computed from verified
original normalized input, never reconstructed from retained database columns.

Exact JSON numeric/time representations can conservatively produce different
hashes for semantically equivalent values. That disables this preference rather
than inventing equivalence. Unknown extra fields outside the normalized body
contract are not fingerprint evidence. The hash and policy versions must change
if that body-shape contract changes.

Existing rows receive a null proof. Migration does not guess their discarded
composition or backfill hashes from retained fields. They preserve the original
baseline selection until an explicit verified reimport, such as operator
`reconcile`, establishes the proof. An unchanged ordinary import is not forced
to reprocess historical coverage. Material eviction retains the proof but
removes composition and clears retained status; verified rehydration can then
restore that same source observation. Whole-detail deletion may remove the row
and its proof together.

## Migration, compatibility and permissions

On a nonempty body catalog, migration updates the read projection, increments
catalog generation and invalidates retention guards in one transaction. Old
page cursors and saved deletion plans are rejected. A fresh empty catalog stays
at generation zero. Checksum bookkeeping makes repeated migration a no-op.
Immutable facts, original artifact keys and source observations are preserved.

The latest-body view appends its actual reconciliation-policy marker. Body reads
access that marker through `to_jsonb` and fall back to `whole-observation-v2`
when reading an older view without the field. This permits reads of the older
schema shape without falsely labeling it v3. New import code requires migration
0025 before use; no live schema was changed by these tests.

The closed `apply_leased_record` port is replaced in migration 0025 while
preserving its function identity, definer settings and ACLs. It independently
derives the proof from authenticated prepared bytes before tier stripping.
Runtime callers receive no direct fingerprint mutation or private-read grant.
No new function or service capability is introduced. Production migration and
the existing managed-role audit remain explicit operator work.

## Evidence and cost

```sh
cargo test -p edda-catalog --test tier_projection --test tier_upgrade -- --ignored
cargo test -p edda-runtime --test tier_projection -- --ignored
cargo test -p edda-search --test spatial_plan -- --ignored --nocapture
```

The disposable proofs cover both import orders, differing composition and
attributes, absent versus empty maps, corrected-parser/newer-source unknowns,
retention eviction/rehydration, matching owner/restricted-SQL proofs, real reader
searches and direct-write denial. The legacy upgrade proof verifies the old-view
marker fallback, conservative null proofs, one-time generation/guard fencing,
stale cursor/plan rejection and explicit reimport.

The 50,008-position dense/sparse sample still uses the narrow spatial GiST
naturally and visits only nearby body observations. The view exposes its equal
baseline body key so body predicates push into baseline selection before the
correlated candidate `LIMIT`; exposing only the inner selected key caused a
reproduced statement-timeout regression. The accepted sample performs two local
body-observation lookups per selected body rather than one. Latest full-query
medians were 9.21–16.49 ms, with no temporary blocks in the measured material
plans. Results are warm synthetic samples, not a galaxy-scale claim. Larger
per-body observation histories and full workload costs still need measurement.
