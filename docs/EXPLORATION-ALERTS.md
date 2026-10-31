# Private exploration suggestions

The server reconstructs private per-body exploration facts from the raw journals the Windows collector already forwards. Its first rule produces DSS suggestions. The collector, shared wire format and public PostgreSQL sample do not change.

## First rule

A body qualifies when a Scan explicitly reports it landable, FSSBodySignals or SAASignalsFound explicitly reports biological signals, and this commander has no recorded SAAScanComplete for it. Events can arrive in either order. Mapping completion suppresses the suggestion.

Suggestions carry evidence, observation times, stable system/body identity, rule version, explanation and reason codes. Repeated identical scans do not become new evidence. This rule can suggest biology investigation when footfall is unknown or previously claimed; it does not guarantee species, bonuses or payout.

WasFootfalled=false supports a reported-absent classification only with explicitly known zero population. Populated-system reports and unknown population stay qualified/uncertain. Missing flags stay unknown. Footfall, mapping and species discovery are different facts. Private scans never become public catalog observations automatically.

## Inspect suggestions

```sh
cargo run --quiet -p edda-ingest-api --bin edda-admin -- read-commander \
  --server http://127.0.0.1:8733 --token-file .edda/reader.token \
  --allow-insecure-http --opportunities
```

The authenticated `/v1/commander/opportunities` endpoint returns current confirmed system, suggestions, processing/gap status and rule version. Speech delivery now belongs to the separate event client. Older known facts can appear here without being eligible for speech.

## Enable speech

Native speech has moved from ingestion to the [separate Mac event client](EVENT-CLIENT.md). Start the server without the old `--speak-exploration` flag, then run in another Mac terminal:

```sh
cargo run -p edda-events-client -- \
  --server http://127.0.0.1:8733 \
  --token-file .edda/reader.token \
  --allow-insecure-http --speak
```

Leave the Windows collector running. No reset or re-upload is needed. Speech is off unless the client `--speak` flag is supplied, and is supported only on macOS using `/usr/bin/say`.

Client defaults are `--min-speech-seconds 2` and `--max-age-seconds 120`. Old backfill/startup records are not announced. Derived suggestions require fresh, meaningfully changed evidence for the current system and independently fresh landability/biology observations. Hub state snapshots coalesce and cancel superseded derived speech.

Audio and its small hashed attempt ledger run outside ingestion, so speech failure cannot revoke a durable journal acknowledgment. Attempts are recorded before audio, favoring omission over repeated speech after a crash. Delivery is best effort. Pending suggestions invalidated by departure or DSS completion are discarded; speech already heard cannot be retracted.

The client confirms its initial connection when speech is enabled. An empty suggestion list is normal while traveling or without biology. Generic scan/landing/bounty confirmations do not require a qualifying recommendation. Check client connection status and endpoint evidence timestamps; Mac volume/output-device selection remain device checks.

## Validation and limits

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test -p edda-ingest-api --test journal_process -- --ignored
```

Tests use synthetic journals and mocked audio; they do not play speech or alter
the live archive. The ignored Rust process test uses the three binaries built
above, covers the private endpoint, repeated facts, restart replay and DSS
suppression with speech disabled, and replaces the former Python integration
harness. Its process-signal checks run on Unix. Audible delivery requires a live
opt-in run.

The prototype does not infer species, estimate earnings, plan routes, search every surrounding body on arrival, guarantee first bonuses, or rank valuable terraformable worlds. It uses observations already in the commander's journals. Broader rules and catalog enrichment remain separate work.

## User-directed next design

The desired direction is activity-aware assessment: use an explicitly saved private goal to explain which reported body/POI observations may be worth investigating. A mining goal and a smuggling goal need different evidence and should not receive the same generic classification advice. This remains a [design refinement](ACTIVITY-AWARE-POIS.md), not an implemented intent engine or narration-default change.

Current SAA type/count summaries do not enumerate named POIs or their contents/coordinates. A planetary-mining count cannot establish loot or legal state, and a Human count cannot identify an impact site. Named system signals, observed surface places and user-reported UI entries require separate provenance and body-association rules. Unknown journal coverage must remain visible rather than being replaced with invented targets.

See the [component spec](../specs/exploration/SPEC.md) and [journal LAN guide](JOURNAL-PROTOTYPE.md).
