# Edda live event client

The Mac client subscribes to the private server event stream and prints bounded event confirmations. Add `--speak` to opt in to macOS speech; the server and Windows collector do not play audio. It handles direct journal confirmations and derived biological exploration suggestions as separate event types.

Run from the workspace on the laptop, with the same enrollment token used by the development server:

```sh
cargo run -p edda-events-client -- \
  --server http://127.0.0.1:8733 \
  --token-file .edda/collector.token \
  --allow-insecure-http \
  --speak
```

Omit `--speak` for terminal output only. `--allow-insecure-http` is an explicit trusted-LAN development opt-in: HTTP does not encrypt the private journal data or bearer credential. Use HTTPS for an untrusted network. The server stream is `/v1/commander/events`; the collector continues to upload independently.

With `--speak`, the first successful connection queues one confirmation: “Edda event client connected. Speech enabled.” This checks the audio channel without waiting for a game event. It is generated locally, is not journal replay, and does not repeat on network reconnect within the same process. The console shows the current sequence, subscriptions, and a roughly 30-second received-count/last-event status. Missing or old event timestamps produce an explicit audio-suppression reason while summaries remain visible.

Default journal subscriptions include `SAASignalsFound` alongside scan, travel, vehicle and other selected confirmations. Ring surface-scan reports announce recognized commodity hotspot names and counts. Ring scans omit landability commentary. Spoken system, body and station identifiers read digits individually (for example, HIP 76875 becomes “HIP seven six eight seven five”); terminal labels and spoken quantities retain their ordinary form. Override subscriptions with `--events Bounty,Touchdown,Docked` to reduce interruptions. `--no-exploration` disables derived biological suggestions without changing direct journal subscriptions. Generic scan confirmations do not require biological signals, while biological exploration suggestions do.

The client formats selected events through `edda-event-narration` and never prints raw payloads. Unknown explicitly subscribed event kinds receive a kind-only confirmation. Earned bounty vouchers are distinct from penalties incurred; no confirmation claims a running credit balance or inventory total.

Connections begin after the server's current sequence watermark. Reconnects are live-only and do not request historical replay. Source event times, meaningful-change sequences and independent landability/biology timestamps gate derived speech. Old or missing footfall evidence cannot add a no-footfall phrase. `--max-age-seconds` defaults to 120; historical or missing-time data stays silent. Event summaries can appear in the terminal even when age policy prevents audio.

One client state directory (`--state-dir`, default `.edda/events-client`) holds an exclusive process lock and a bounded audio-attempt ledger. Preserve it between restarts to avoid repeated audio attempts for the same stable event IDs. Speech uses a serial queue capped at 64 and a two-second minimum spacing (`--min-speech-seconds`). Excess pending items are dropped oldest-first; this is best-effort feedback, not an audit log. Raw journals remain the durable history on the server.

Updated exploration snapshots retract pending or active derived speech on DSS completion, departure, or changed eligibility. Stream lag/disconnection clears derived eligibility. Audio children are owned by the client, limited to 30 seconds, and killed/reaped on cancellation or shutdown. Ctrl-C stops the client without stopping ingestion. Tests use fake audio jobs only.

Prototype limits: speech currently requires macOS; terminal summaries are portable. The stream has a 1 MiB frame cap, a bounded reconnect backoff and no historical delivery guarantee. Keep subscription lists narrow if scans produce too many confirmations; queue overflow intentionally favors recent events.
