# Private exploration suggestions

The server reconstructs private per-body exploration facts from the raw journals the Windows collector already forwards. Its first rule produces DSS suggestions. The collector, shared wire format and public PostgreSQL sample do not change.

## First rule

A body qualifies when a Scan explicitly reports it landable, FSSBodySignals or SAASignalsFound explicitly reports biological signals, and this commander has no recorded SAAScanComplete for it. Events can arrive in either order. Mapping completion suppresses the suggestion.

Suggestions carry evidence, observation times, stable system/body identity, rule version, explanation and reason codes. Repeated identical scans do not become new evidence. This rule can suggest biology investigation when footfall is unknown or previously claimed; it does not guarantee species, bonuses or payout.

WasFootfalled=false supports a reported-absent classification only with explicitly known zero population. Populated-system reports and unknown population stay qualified/uncertain. Missing flags stay unknown. Footfall, mapping and species discovery are different facts. Private scans never become public catalog observations automatically.

## First-footfall voice alerts

With voice enabled, a live jump into a confirmed zero-population system can
announce a count from recent public reports when galaxy search is available.
A fresh local Scan with Landable true and WasFootfalled false can independently
identify a body. This works during FSS without biology or a detailed surface
scan. Missing flags never establish eligibility. Known walks, organic sampling
and positive footfall reports rule out a body.

The voice feed groups new names during FSS and releases them about one second
after Status.json leaves GuiFocus 9. If focus is unavailable it waits for
FSSAllBodiesFound or 12 seconds without another Scan. A held batch is released after ten minutes without scans if focus stops updating. The summary names up to
six bodies and counts the rest. Mapping and player touchdown can add a short
reminder for the same visit. Leaving the system clears pending speech. An
initial snapshot can restore reminder context without reading an old list.

Use **First-footfall alerts** in dashboard voice controls or pass `--no-footfall`
to the Mac client to mute this category. `--no-exploration` also mutes it.
The [system search](GALAXY-SEARCH.md#exploration-pockets-and-potential-colonies)
can find public leads before a trip. Public reports may be incomplete or stale.

## Inspect suggestions

```sh
cargo run --quiet -p edd-ingest-api --bin edd-admin -- read-commander \
  --server http://127.0.0.1:8733 --token-file .eddington/reader.token \
  --allow-insecure-http --opportunities
```

The authenticated `/v1/commander/opportunities` endpoint returns current confirmed system, suggestions, processing/gap status and rule version. The Mac event client and dashboard deliver voice alerts. Older known facts can appear here without being eligible for speech.

## Enable speech

Native speech has moved from ingestion to the [separate Mac event client](EVENT-CLIENT.md). Start the server without the old `--speak-exploration` flag, then run in another Mac terminal:

```sh
cargo run -p edd-events-client -- \
  --server http://127.0.0.1:8733 \
  --token-file .eddington/reader.token \
  --allow-insecure-http --speak
```

Leave the Windows collector running. No reset or re-upload is needed. Speech is off unless the client `--speak` flag is supplied, and is supported only on macOS using `/usr/bin/say`.

Client defaults are `--min-speech-seconds 0` and `--max-age-seconds 120`. Old backfill/startup records are not announced. Derived suggestions require fresh, meaningfully changed evidence for the current system and independently fresh landability/biology observations. Hub state snapshots coalesce and cancel superseded derived speech.

Audio and its small hashed attempt ledger run outside ingestion, so speech failure cannot revoke a durable journal acknowledgment. Attempts are recorded before audio, favoring omission over repeated speech after a crash. Delivery is best effort. Pending suggestions invalidated by departure or DSS completion are discarded; speech already heard cannot be retracted.

The client confirms its initial connection when speech is enabled. An empty suggestion list is normal while traveling or without biology. Generic scan/landing/bounty confirmations do not require a qualifying recommendation. Check client connection status and endpoint evidence timestamps; Mac volume/output-device selection remain device checks.

## Validation and limits

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test -p edd-ingest-api --test journal_process -- --ignored
```

Tests use synthetic journals and mocked audio; they do not play speech or alter
the live archive. The ignored Rust process test uses the three binaries built
above, covers the private endpoint, repeated facts, restart replay and DSS
suppression with speech disabled, and replaces the former Python integration
harness. Its process-signal checks run on Unix. Audible delivery requires a live
opt-in run.

The arrival lookup reads up to 512 public body reports for the current system. If public data is offline or the lookup times out, voice can still use private scans. Neither source establishes a species discovery, a first-footfall award or a payout.

## Cartography value estimates

The [body value module](../edd-exploration-scoring/src/body_value.rs) provides
community-formula credit estimates for a body scan, a mapped planet, and an
efficiently mapped planet. These estimates are planning figures rather than
guaranteed payouts. The module accepts Spansh body fields or journal Scan
fields. The alert rule above still uses the commander's journal observations.

Eddington independently implements the formula from
[MattG's exploration value research](https://forums.frontier.co.uk/threads/exploration-value-formulae.232000/).
[EDDI's Body.cs](https://github.com/EDCD/EDDI/blob/develop/DataDefinitions/Body.cs)
is the reference for the calculation, and
[EDMC-Pioneer](https://github.com/Silarn/EDMC-Pioneer/blob/main/src/pioneer/body_calc.py)
is the reference for the planet coefficients.

- Stars use `k + mass × k / 66.25` in solar masses. The baseline is 1,200,
  white dwarfs use 14,057, and neutron stars and black holes use 22,628.
  The supermassive black hole coefficient of 33.5678 is an unconfirmed EDDI
  extrapolation. Stars have a scan estimate only, and, as in EDDI, it omits
  the first-discovery multiplier, so an undiscovered star is underestimated.
- Planets use `k + k × 0.56591828 × mass^0.2` in Earth masses. The base
  coefficient is 300 by default, 96,932 for ammonia, 64,831 for Earth-like
  and water, 21,790 for metal-rich, 9,654 for high metal content and class
  II gas giants, and 1,656 for class I gas giants. Earth-like worlds always
  add 116,295. For terraformable or terraformed planets, water worlds add
  116,295, high metal content and class II gas giants add 100,677, and
  classes with the default base add 93,328.
- The mapping multiplier is 3.3333333333 for a previously mapped planet,
  8.0956 for first mapping alone, and 3.699622554 for first discovery and
  first mapping together. The 500-credit floor applies after this multiplier.
  Mapping then adds the greater of 30% or 555 credits, with an additional
  ×1.25 for efficiency and ×2.6 for first discovery where applicable.
- Unknown discovery and mapping flags are treated as already claimed. The
  EDDI pre-Odyssey Bubble heuristic also suppresses the Odyssey mapping and
  first-discovery bonuses when the body is reported undiscovered but the
  estimate does not qualify for first mapping. The estimate reports which
  assumptions were applied. Missing class or mass yields an unknown estimate.
- Full-system FSS and mapping bonuses are excluded. Scan estimates are checked
  against [published EDSM examples](https://www.edsm.net/en/system/bodies/id/206334/name/HIP%2B111442).

## User-directed next design

The desired direction is activity-aware assessment: use an explicitly saved private goal to explain which reported body/POI observations may be worth investigating. A mining goal and a smuggling goal need different evidence and should not receive the same generic classification advice. This remains a [design refinement](ACTIVITY-AWARE-POIS.md), not an implemented intent engine or narration-default change.

Current SAA type/count summaries do not enumerate named POIs or their contents/coordinates. A planetary-mining count cannot establish loot or legal state, and a Human count cannot identify an impact site. Named system signals, observed surface places and user-reported UI entries require separate provenance and body-association rules. Unknown journal coverage must remain visible rather than being replaced with invented targets.

See the [component spec](../specs/exploration/SPEC.md) and [journal LAN guide](JOURNAL-PROTOTYPE.md).
