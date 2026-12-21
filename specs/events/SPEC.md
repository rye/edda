# Private event hub and feature clients

Status: initial bounded server hub, authenticated live stream, event formatters and separate Mac client implemented. The user selected a separate client process so new consumers can subscribe and act without changing the Windows collector.

## Ownership and sequence

`edd-events` owns versioned stream envelopes and bounded fanout. The ingestion server owns journal durability, ordering, parsing and required private projections. `edd-event-narration` owns pure, bounded human summaries. `edd-events-client` owns subscriptions, console presentation and optional Mac speech.

```mermaid
flowchart LR
  C[Windows collector] --> A[Authenticated ingestion]
  A --> R[(Durable raw journal)]
  R --> P[Ordered private projections]
  P --> H[Event hub]
  H --> S[Private SSE stream]
  S --> N[Mac event client]
  N --> T[Terminal and optional speech]
  R -. historical replay .-> P
```

Raw persistence precedes live publication. Required state is reduced in stream order. Optional clients cannot delay/reject raw receipt; their feed is not the durable source of truth. Startup replay is not published, including pre-start records buffered behind a sequence gap. A published record is durably stored, but publication is not a promise that the collector has already received its acknowledgment.

## Wire contract

Authenticated `GET /v1/commander/events?types=Bounty,Touchdown,Docked` serves SSE frames named `eddington`, each containing one tagged `StreamMessage` JSON value:

- `ready`: schema version, live-only declaration and current sequence watermark.
- `event`: stable ID, sequence, kind, source/receipt times, optional system address, private parsed payload and replay flag.
- `snapshot`: topic, sequence, current system and authoritative derived-state payload.
- `lagged`: number of omitted updates.

The initial snapshot topic is `exploration`; it carries opportunities and truncation status. Journal events are ordered on their bounded queue; snapshots coalesce and may arrive ahead of queued events. They are latest-state updates for cancellation, not an additional chronological journal. Clients must not interpret sequence gaps as missing game data when filters omit other kinds.

The feed is live-only: reconnect starts at the current watermark, and Last-Event-ID replay requests are rejected. Durable historical reconstruction remains a server projection/replay operation. A future accounting consumer needing guaranteed processing requires a durable cursor and replay contract before relying on this feed.

## Bounds and privacy

The hub supports eight subscribers, default event capacity 16 (maximum 32), up to 64 bounded event-kind filters and a 1 MiB frame limit. Publication uses nonblocking queue offers. Queue overflow is explicit through lag notices. A separate coalescing snapshot channel prevents a full event queue from hiding departure/DSS cancellation. Oversized snapshots invalidate prior eligibility and report truncation rather than silently retaining stale suggestions.

The stream is private to the configured commander. Parsed journal payloads can contain private game fields; no raw feed is exposed through public catalog/MCP views. The default client subscribes to selected kinds, prints normalized summaries and never prints arbitrary raw payloads. Unknown explicitly selected kinds receive a kind-only confirmation. Credentials remain in a local token file/header.

## Actions and audio

Native speech belongs to the separate Mac client, not ingestion. The previous server speech flag now gives migration guidance. The client can print without speaking; `--speak` is explicit. One serial bounded audio queue handles ordinary confirmations and derived exploration suggestions. Attempts are deduplicated by stable event/evidence IDs, freshness checked against source time, and active/pending derived speech cancelled when eligibility changes. Owned audio processes have timeout/shutdown cleanup.

The initial confirmations cover bounty vouchers, crime penalties, landing, docking, jumps, scans and signal reports. Mining/geological scan confirmations do not require biology. Exploration DSS recommendations remain a separate, narrower rule. This distinction must stay visible in console status and documentation.

No action may treat arbitrary journal text as executable instructions or shell arguments. External messaging, public telemetry promotion and game automation are outside this boundary.

## Verification

Hub tests cover filters, bounded subscribers/queues, lag, replay rejection and snapshot invalidation. Server tests cover authenticated SSE, invalid filters, startup/gap suppression and publication ordering. Client tests use fragmented SSE and mocked audio, including source-age checks and cancellation. Real-binary integration exercises the collector, server and separate client with synthetic bounty/landing/mining events and live-only reconnect. Audible hardware playback is a user opt-in check.

See [client setup](../../docs/EVENT-CLIENT.md) and [exploration rules](../exploration/SPEC.md).
