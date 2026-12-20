# Eddington live event client

The Mac client subscribes to the private server event stream and prints bounded event confirmations. Add `--speak` to opt in to macOS speech; the server and Windows collector do not play audio. It handles direct journal confirmations and derived biological exploration suggestions as separate event types.

Run from the workspace on the laptop, with the same enrollment token used by the development server:

```sh
cargo run -p edd-events-client -- \
  --server http://127.0.0.1:8733 \
  --token-file .eddington/collector.token \
  --allow-insecure-http \
  --speak
```

Omit `--speak` for terminal output only. `--allow-insecure-http` is an explicit trusted-LAN development opt-in: HTTP does not encrypt the private journal data or bearer credential. Use HTTPS for an untrusted network. The server stream is `/v1/commander/events`; the collector continues to upload independently.

The dashboard can also speak the same live announcements through the browser.
Its **Enable voice** toggle starts off. Choose one speaker per game session:
use `--speak` with dashboard voice off, or enable dashboard voice and omit
`--speak`. Both use the same announcement policy and maintain separate ledgers.

With `--speak`, the first successful connection queues one confirmation: “Eddington event client connected. Speech enabled.” This checks the audio channel without waiting for a game event. It is generated locally, is not journal replay, and does not repeat on network reconnect within the same process. The console shows the current sequence, subscriptions, and a received-count/last-event status at most every 30 seconds, only when the count changes. Missing or old event timestamps produce an explicit audio-suppression reason while summaries remain visible.

Default journal subscriptions include `SAASignalsFound` alongside scan, travel, vehicle and other selected confirmations. Ring surface-scan reports announce recognized commodity hotspot names and counts. Ring scans omit landability commentary. Spoken system, body and station identifiers read digits individually (for example, HIP 76875 becomes “HIP seven six eight seven five”); terminal labels and spoken quantities retain their ordinary form. Override subscriptions with `--events Bounty,Touchdown,Docked` to reduce interruptions. `--no-exploration` disables derived biological suggestions without changing direct journal subscriptions. Generic scan confirmations do not require biological signals, while biological exploration suggestions do.

Construction depot reports and construction contributions are subscribed by default. Full depot reports announce remaining tonnes and full-capacity loads rounded up: `ceil(sum(max(RequiredAmount - ProvidedAmount, 0)) / capacity)`. For example, 2,500 tonnes remaining at 1,265 tonnes per load means 2 loads. This assumes mixed cargo and full capacity; commodity availability and occupied cargo space can require extra trips. Contributions announce a delivery and wait for the next full depot report rather than subtracting twice. Completion and failure are announced explicitly; malformed requirements do not produce a partial total.

The client automatically receives `Loadout` events for `CargoCapacity` even with custom announcement subscriptions. Capacity changes with each live loadout and is invalidated on ship swaps, refits, or reconnects. Until a live loadout arrives it uses `--construction-load-tonnes` (default 1265); set `construction_load_tonnes` in TOML to change that starting capacity. A reported zero capacity leaves the load count unavailable. The live-only stream cannot recover a loadout from before the connection.

The client formats selected events through `edd-event-narration` and never prints raw payloads. Unknown explicitly subscribed event kinds receive a kind-only confirmation. Earned bounty vouchers are distinct from penalties incurred; no confirmation claims a running credit balance or inventory total.

Default subscriptions include `CrimeBountyPayoff`. The client announces separate totals for fines and bounties paid across jurisdictions, includes the highest tier when reported, and identifies global payoffs. Missing or invalid amounts produce a payoff confirmation without totals.

Connections begin after the server's current sequence watermark. Reconnects are live-only and do not request historical replay. Source event times, meaningful-change sequences and independent landability/biology timestamps gate derived speech. Old or missing footfall evidence cannot add a no-footfall phrase. `--max-age-seconds` defaults to 120; historical or missing-time data stays silent. Event summaries can appear in the terminal even when age policy prevents audio.

One client state directory (`--state-dir`, default `.eddington/events-client`) holds an exclusive process lock and a bounded audio-attempt ledger. Preserve it between restarts to avoid repeated audio attempts for the same stable event IDs. Speech uses a serial queue capped at 64 and no artificial minimum spacing by default (`--min-speech-seconds 0`). Exploration alerts go ahead of pending routine observations, preserving alert order. Queue overflow drops routine observations first; this is best-effort feedback, not an audit log. Raw journals remain the durable history on the server.

Updated exploration snapshots retract pending or active derived speech on DSS completion, departure, or changed eligibility. Stream lag/disconnection clears derived eligibility. Audio children are owned by the client, limited to 30 seconds, and killed/reaped on cancellation or shutdown. Ctrl-C stops the client without stopping ingestion. Tests use fake audio jobs only.

Prototype limits: speech currently requires macOS; terminal summaries are portable. The stream has a 1 MiB frame cap, a bounded reconnect backoff and no historical delivery guarantee. Keep subscription lists narrow if scans produce too many confirmations; queue overflow favors exploration alerts and recent routine observations.

Scan summaries lead with the body and omit missing landability boilerplate: “Scanned Body A 1. High metal content. Landable.” Identical scan summaries are suppressed within a bounded per-system cache. System context from live location, jump, and scan events also shortens body-signal and exploration labels; reconnects and system changes clear that context. Exploration alerts lead with the body, alert, biological count, and DSS suggestion. They do not infer scan payouts.

Consecutive observations for the same body omit the repeated body label within 15 seconds of the previous announcement. For example, “Scanned Body A 5 a. Rocky. Landable.” can be followed by “Biological signals: 6.” Exploration follow-ups keep the “Alert” cue. Another announced subject, a system change, or a reconnect resets the continuation. Terminal and speech track context separately; speech uses actual playback order and only remembers completed speech, so skipped, dropped, or cancelled items cannot establish a body reference.

Exploration priorities come from the separate [edd-exploration-scoring crate](../edd-exploration-scoring/README.md). Cartography, biology, and materials each have a 0–100 investigation score, evidence reasons, unknowns, and a suggested next action. These are priorities, not credit forecasts. Only high actionable scores interrupt routine observations; alerts lead with the reason, are deduplicated, and are retracted when their action becomes obsolete. Local scored biology replaces the older generic snapshot suggestion when current local evidence is available. `--no-exploration` suppresses both kinds of alert. Add `--score-details` to inspect structured assessments in the terminal.

Planetary mining-location counts are omitted by default; reports containing only those counts are silent. Use `--material yttrium` (or `material = "yttrium"` in TOML) to focus on a particular material and restore mining-location reports. A material-focus alert requires that material actually appear in the body's scanned engineering-material percentages; a location count alone never establishes its presence or yield.

Speech defaults to 210 words per minute (`--speech-rate`, range 80–400). The serial queue still waits for each utterance to finish. Isolated letters in spoken identifiers are wrapped in double quotes (for example, `Body "A" three "a"`) as a pronunciation cue; display labels stay unchanged. Star scans say “Type L,” omitting the repeated word “Star.”
