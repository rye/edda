# Journal ingestion prototype

`eddington ingest-api` receives opaque journal lines from the separately deployed collector. It parses game events server-side and reconstructs private location and material inventory. It never reads public galaxy dumps or publishes journal data to a public catalog.

Create independent collector and private-reader token files, each containing a
24–4096-byte random visible-ASCII secret. The collector and server share only
the collector credential and configured collector ID. MCP/event/read clients use
the reader credential. Do not commit either file. Example laptop launch:

```sh
cargo run -- ingest-api \
  --bind 0.0.0.0:8733 \
  --data-dir .eddington/server \
  --token-file .eddington/collector.token \
  --reader-token-file .eddington/reader.token \
  --collector-id game-pc
```

Default binding is `127.0.0.1:8733`; select a LAN binding explicitly. The unchanged example is plaintext development. Optional `--tls-cert-file` and `--tls-key-file` enable [direct HTTPS](../docs/DIRECT-TLS.md) with bounded handshakes and Unix-first server key validation; a separately managed TLS proxy remains supported. The collector must explicitly opt into insecure HTTP if using plaintext development. Audience authentication remains enforced under either transport. Health endpoints reveal no private state.

| Endpoint | Authentication | Purpose |
|---|---|---|
| `POST /v1/collector/events` | Collector bearer token and enrolled ID | Durable raw journal ingestion |
| `GET /v1/commander/context` | Private-reader bearer | Confirmed position, source timestamp, receipt time, parser/gap diagnostics |
| `GET /v1/commander/inventory` | Private-reader bearer | Category counts/completeness and snapshot/delta timestamp |
| `GET /v1/commander/body-context` | Private-reader bearer | Current/historical private body evidence and explicit unknowns |
| `GET /v1/commander/opportunities` | Private-reader bearer | Current-system private exploration suggestions, evidence and footfall caveats |
| `GET /v1/commander/events?types=Bounty,CommitCrime,Docked` | Private-reader bearer | Bounded live-only private SSE events and coalesced exploration state |
| `GET /v1/commander/events/ws` | Private-reader bearer | WebSocket version of the commander event stream |
| `GET /v1/dashboard/events/ws` | Dashboard access and matching `Origin` | WebSocket version of the dashboard event stream |
| `GET /v1/dashboard/announcements` | Dashboard access | Live `announcement` SSE for browser voice |
| `GET /v1/dashboard/announcements/ws` | Dashboard access and matching `Origin` | WebSocket voice commands for trusted devices |
| `GET /v1/commander/events/recent` | Private-reader bearer | Bounded in-memory page of recent event frames |
| `GET /internal/v1/commander-interest` | Independent optional interest bearer | Minimum persisted-prefix location interest for cache |
| `GET /health/live` | None | Process liveness |
| `GET /health/ready` | None | Ready after raw archive recovery |

New startup requires `--reader-token-file` and rejects reused audience secrets
before opening the journal store. The collector cannot use private reads, the
reader cannot ingest, and neither can use interest. Hashes rather than raw secrets
remain in the running authorization state. Files are read only and secrets are
not logged. Explicit `--allow-shared-credentials-for-development` retains the old
collector/reader capability only for loopback fixtures; non-loopback startup with
that flag fails. Interest remains separate in compatibility mode. This option
does not activate or change any existing live service.

The shared `edd-journal-protocol` crate defines the wire payload and limits. Receipts distinguish durable contiguous arrival (`received_through`) from records examined by the current parser (`processed_through`). Examined records can be malformed or unsupported: consult warnings, transport gaps and inventory completeness. An unknown event can affect inventory, so unknown events conservatively invalidate inventory completeness until a later authoritative snapshot. They still remain in the private raw archive for future interpretation.

## Dashboard voice transports

Both announcement endpoints begin with the event stream's `ready` JSON
(`schema_version`, `live_only`, and `latest_sequence` watermark). The
WebSocket sends one JSON text message per frame and the SSE endpoint sends one
JSON payload per `announcement` event, including `ready`. Voice uses the shared
policy's default subscriptions, freshness window and construction fallback.
Each connection consumes one of the eight shared event subscriber slots.
Delivery is live-only and `Last-Event-ID` is refused.

Commands are `{"type":"speak","id":"…","text":"…","priority":0,"expires_at":123}`
and `{"type":"retract","id":"…"}`. Priority 0 is routine and 1 is an exploration
alert. Expiry is an inclusive Unix timestamp in seconds. Retraction removes or
cancels speech by ID. A lagged connection retracts eligible alerts and closes;
a new connection starts live at its own watermark.

WebSockets require exactly one `Origin` matching `Host`. Browser voice uses
WebSocket in trusted-device mode and bearer-authenticated SSE otherwise. The
WebSocket sends Ping every 15 seconds and accepts Close, Ping and Pong. Close
codes are 1008 for data messages, oversized messages or credential expiry,
1001 for server shutdown, and 1011 for a failed or lagged event feed. SSE uses
15-second keepalive comments. Speech acknowledgment over the control channel is
future work.

## Persistence and replay

This first vertical slice uses an explicitly temporary filesystem-backed private journal store rather than PostgreSQL. It holds one enrolled collector/stream, immutable raw records, durable event identity and parser dispositions. File contents are flushed and atomically renamed before acknowledgment. A process lock prevents concurrent writers to one data directory. Confirmed identities/sequence-content mismatches fail instead of overwriting stored input.

Raw records have no expiry. On restart the server reconstructs derived state and `processing.jsonl` from the retained contiguous raw prefix, so parser changes can reinterpret journal data without collector re-upload. Never delete the server archive or collector checkpoint directory to test ordinary restarts. A new collector stream requires deliberate enrollment handover; automatic stream replacement is intentionally unsupported.

New arrivals are committed as immutable `batches/<commit-uuid>.json` files with `{archive_version:1, records:[{record, received_at_unix}]}`. Each accepted transport batch needs one raw-file flush/rename/directory sync, rather than one per record. Only accepted new records are stored; duplicate/conflicting records do not overwrite archives. Sequence/dedup indexes remain in memory, and a single bounded batch cache supplies raw records during replay. It is intended for sample-first integration, not a full-history scaling claim. Startup replay cost grows with retained history. Existing `records/<sequence>.json` archives are loaded alongside new batches without migration, deletion or rewriting; keep the entire data directory when upgrading. Upgrade requires restarting the server with the new executable, not resetting its archive. An old executable cannot read new batch archives, so do not downgrade after new-format data is accepted. A persistence failure, including an uncertain post-rename sync, stops further writes/private reads and makes readiness fail until restart rebuilds durable indexes. It has no PostgreSQL migrations, tenant isolation, public catalog, disk admission policy, persistent incremental projection checkpoint, or certificate management yet. Unsupported inventory-changing events are surfaced rather than guessed; inventory reconstruction is deliberately incomplete until their semantics are implemented.

On Unix the data directory and raw-record files have private permissions. Set equivalent access controls on other platforms and retain backups before destructive experiments. State endpoints do not expose raw journals. The authenticated private event feed intentionally includes valid journal event payloads and unknown fields, so it must receive the same privacy protection as imported journals. Logs do not include payloads or tokens.

Run component tests with `cargo test -p edd-ingest-api`.

## Private exploration and separate event clients

The server joins `Scan`, `FSSBodySignals`/`SAASignalsFound` and private DSS completion events by system address/body ID. The collector still transports unchanged journal lines. The opportunities endpoint returns journal-based suggestions only for the most recent confirmed system; it does not mutate the public galaxy catalog. Returned reasons, timestamps, sequence provenance and footfall status distinguish an observation from a species, payout or first-footfall guarantee. No suggestion is expected when a system only reports geological or mining signals and no qualifying biological evidence.

The ingestion server performs **no audio or action delivery**. Use the separate `eddington events` client to choose event subscriptions and actions. The legacy server flag `--speak-exploration` is recognized only to return an explicit migration error pointing to `eddington events --help`. The opportunities response reports `speech_enabled:false` and `speech_delivery:"external_client"`. Old server speech-ledger files remain untouched.

`GET /v1/commander/events` uses SSE with event name `eddington`; every data frame is the tagged JSON `edd_events::StreamMessage`. The initial `ready` frame explicitly says `live_only:true` and supplies a sequence watermark. `snapshot` frames hydrate current exploration state without replaying old actions. `event` frames carry stable source IDs/sequences, timestamps, system context, and the complete valid event JSON. Malformed JSON remains archived but is not published. Unknown valid event types/fields pass through without collector changes.

Filters are comma-separated literal ASCII alphanumeric/underscore names, at most 64 names of 64 characters each. Omit `types` for all private events. There are at most eight subscribers, each with a 16-event queue and approximately 1 MiB frame limit. Slow readers receive `lagged` notices; the server never waits for subscriber processing. State uses a separate latest-value channel so event queue pressure or filters cannot hide a departure or DSS invalidation. Large snapshots are replaced with an explicit empty/truncated state. Fifteen-second SSE comments keep idle connections alive. Ctrl-C closes active SSE streams through a shutdown signal so graceful server shutdown does not wait forever for subscribers.

Only newly processed records beyond the highest durable server-startup sequence become live events. Startup archive replay, previously buffered gap records, and duplicate uploads do not publish history. Requests carrying `Last-Event-ID` are rejected with HTTP 400 `replay_not_supported`. Events are published after raw commit and ordered reduction; a feed delivery is not a promise that the collector's HTTP acknowledgment completed. Reconnect using current state and client-side freshness/deduplication policies; this feed is best-effort delivery, not a replacement for the raw archive.

The WebSocket endpoints send one JSON text message per SSE data payload, starting
with a `ready` watermark. They share the same live-only delivery, snapshots, lag
notices, initial `types` filter, subscriber cap, and replay rejection. The
commander endpoint requires the bearer on upgrade. The dashboard endpoint uses
trusted-device access when enabled and the private-reader bearer otherwise. It
requires an HTTP or HTTPS `Origin` matching `Host` and returns HTTP 403
`dashboard_origin_refused` for a missing or mismatched origin. The embedded
dashboard continues to use SSE.

To replace the filter, send
`{"v":1,"type":"subscribe","types":["FSDJump","Location"]}` as text. An empty
`types` array selects all types. The change uses the same subscriber slot and
starts with a new `ready` watermark. Queued events and pending lag for the old
filter are discarded. The server sends a Ping every 15 seconds. Each client
message and frame is limited to 4,096 bytes. Invalid or oversized client
messages and expired reader credentials close with code 1008. Server shutdown
closes with 1001, and an unavailable hub during filter replacement closes with
1011. See the [dashboard event documentation](../docs/EVENT-DASHBOARD.md#websocket-event-clients).

Derived `ExplorationOpportunity` events carry an `Opportunity` directly in their payload and use the opportunity ID/evidence fingerprint as a stable event identity. They publish only on meaningful evidence changes. The separate unfiltered `exploration` snapshot contains `{opportunities:[...],truncated:bool}` for the current confirmed system, capped at 128 suggestions. DSS completion/departure suppress eligibility through that snapshot even when the client's raw type filters omit those game events. Formatting, cooldown, freshness decisions and Mac speech are client responsibilities.

### Recent commander events

`GET /v1/commander/events/recent` returns JSON with `Cache-Control: no-store`.
The in-memory window retains up to 256 published event frames and 1 MiB of
their serialized JSON. The window is lost on API restart and is
neither a complete history nor an archive replay. SSE remains live-only and
still refuses `Last-Event-ID`. Recent reads use zero live subscriber slots.
Each frame has the same JSON shape and private payload as a live SSE event.
Ready and lag notices are subscriber-specific. Snapshots carry a current-state
watermark that can repeat, so use the commander state endpoints for those views.

- `limit` accepts 1–100 and defaults to 50. A page stays within that limit
  unless its first matching sequence group alone exceeds it. A source event and
  its derived frames can share a sequence and are returned together when retained.
- `types` uses the same filter as SSE. Omit `after` for the newest matching
  frames in oldest-first order. That initial page has `has_more: false` because
  subsequent calls page forward.
- Supply `after` as a decimal unsigned 64-bit sequence to return matching
  frames strictly after it, oldest first. Continue with `next_after` and keep
  the same filter. `has_more` means more matching retained frames follow. An
  exhausted page advances `next_after` to the startup watermark or the latest
  attempted event publication, including filtered or dropped frames. Sequences
  are JSON integers, as in SSE.
- `ring` reports the frame and byte capacities, retained count, and oldest
  and latest retained sequences. Both endpoints of an empty window are null.
  `gap` reports the requested cursor and oldest retained sequence when
  `after` precedes the startup watermark or a frame lost to eviction or size
  limits. Missing journal numbers alone do not indicate loss. A cursor beyond
  this process's event watermark returns an empty page with
  `gap.cursor_ahead: true` and the current watermark as `next_after`. Before
  the first event publish, the current watermark is the startup watermark.
  The cursor has no process identifier.

## Ingestion timing

Each HTTP batch logs counts plus `validate_ms`, `commit_ms`, `process_ms`, and total duration; a request summary adds queue-wait duration. No raw lines, system names, tokens or private coordinates are logged. Durability is still completed before successful receipt.

The isolated synthetic test `cargo test -p edd-ingest-api synthetic_ingest_timing -- --ignored --nocapture` creates temporary data, sends 2,048 small Location records in eight 256-record batches, and recovers the store. On the development laptop with the same debug-profile fixture, per-record storage took **33,842 ms ingestion / 1,023 ms replay**; batched storage took **361 ms ingestion / 106 ms replay** (about 94x faster ingestion for this sample). These are local storage-path measurements, not LAN throughput or production guarantees. No live journal store was used.
