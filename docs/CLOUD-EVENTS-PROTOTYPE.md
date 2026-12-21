# Work Cloud event prototype

For an opt-in foreground stack, see the [Mac role](NAMED-ROLES.md#mac-companion-with-private-event-delivery).
The standalone bridge uses the private `reader.token` under the selected state
directory. Pass `--token-file PATH` and `--server http://127.0.0.1:PORT` to
override its defaults. The tunnel runtime key is a separate credential.

## Current mode: ongoing companion

The one-event proof has been extended to an ongoing companion in the same Work
chat. `max_events: null` removes the lifetime event-count cutoff; explicit limits
1–20 still support bounded tests. Subscription leases remain at most one hour,
with normal ChatGPT refresh expected before expiry. Monitoring still depends on
the connected runtime, credential validity, renewal and transport availability.
No historical replay or spontaneous speech guarantee has been added.

The live `Eddington ongoing companion` task has one verified subscription with
`max_events: null`, watching travel, docking, vehicle and damage journal types.
It replaces the exhausted one-event monitor. It reacts in the same conversation,
uses recent user prompts as context, and publishes useful updates against the
current intent rather than a fixed spoken confirmation for every event kind.

The bridge persists a separate companion context in its private SQLite state:

- `get_companion_context` reads the current objective, requested notes and observed location.
- `set_companion_objective` changes the goal only when requested by the user.
- `clear_companion_objective` takes no arguments and stops tracking the active
  goal only when explicitly requested. It persists across restart; repeating
  it with no active goal is a no-op. It leaves completed objectives, notes,
  location, subscriptions and journal history unchanged.
- `remember_companion_note` retains up to 16 relevant notes the user asks to remember.
- Every captured event includes a context snapshot, so independent event runs
  receive the stored goal instead of depending solely on model conversation history.

The user's current objective was `Return to Polygondwana Land in HIP 76875`.
The recent docking journal verified the exact name. A real `Docked` event,
sequence 33280 at 2026-10-25T07:08:01Z, matched both station and system and marked
the objective completed. A jump or docking at a different station/system does
not satisfy it. The monitor remains ongoing after completion, ready for a new
user prompt or objective.

For a current return objective, supply both `target_system_address` and
`target_market_id` as unsigned decimal strings (CLI:
`--target-system-address` and `--target-market-id`). Names remain display
labels. A name-only target can record an unconfirmed match but cannot complete;
re-arm explicitly with confirmed IDs. An older active objective without a
revision also needs re-arming. Historical completed objectives remain readable.

Each arm creates a new revision and captures the known stream sequence when
available. Completion requires a matching live docking strictly newer than
both that sequence and the activation timestamp. A same-second observation
without finer precision is not proof of freshness. This assumes the game and
bridge clocks agree and the journal sequence stays on its existing authority.
Replaying or receiving a second docking does not replace completion evidence.
These rules apply to the bridge state, not delivery or speech guarantees.

`types` accepts 1–64 names. Delivery queues are capped at 64 pending events per
subscription; overload is visible as `backlog_dropped`. Slow callback network I/O
does not block journal ingestion or status reads. Stop/refresh operations
serialize with in-flight delivery, and context survives process restarts.
Twenty isolated tests cover these behaviors, including delivery beyond the old
20-event limit, renewal, queue bounds, concurrent ingestion and objective evidence.

The sections below preserve the original one-event proof and its setup history.

This prototype tests whether a live game event can arrive in a Work Cloud chat
without another user prompt. A second, separate observation tests whether an
active voice conversation speaks about that event. Webhook acceptance alone
does not establish chat execution or audio playback.

It runs separately from the Windows collector, ingestion server, existing stdio
MCP server and spoken-confirmation client. None of those need a restart.

## Implementation

Session evidence: the private plugin has been installed, its event appears in
the UI, and a Work Cloud chat successfully called the bridge's live status
tool. That chat initially overlooked the event-triggered task interface.
An explicit capability check subsequently used `automations.list_event_sources`
and `automations.discover_webhook_schema` to discover Eddington's custom event.
`automations.create` then successfully registered a real subscription. Callback
verification succeeded; `Touchdown` sequence 33182, observed at
2026-10-25T06:38:36Z, was delivered with HTTP 200 on the first attempt. The actual
automation run started at 06:38:42.947Z and completed at 06:38:54.147Z with an
event report and no recorded failure. Automatic task execution is verified;
unprompted speech is not. Voice subsequently described the event when asked,
which by itself does not prove a spontaneous spoken reaction.

The old exhausted one-event subscription was then disabled/re-enabled through
the Work task interface. A single fresh subscription with zero captured and
delivered events was independently verified for a voice-active test. It captured
`Disembark` 33186, observed at 2026-10-25T06:44:48Z, and delivered it with HTTP 200
on its first attempt. The user reported no spontaneous speech. The second task
run's publish/execution record has not been independently verified. The current
one-event budget is consumed; further matching events are deliberately excluded
until an actual unsubscribe/re-subscribe re-arms it. A voice statement claiming
reset is insufficient without verifying the persisted subscription counters.

A further user-requested voice-active retry captured `Touchdown` 33209 at
2026-10-25T06:52:07Z and returned HTTP 200 on its first delivery attempt. The
user explicitly reported that voice stayed silent before any prompt. This trial
therefore did not demonstrate proactive speech either.

For future trials, `recent_deliveries` in status preserves the exact compact
captured event, capture and attempt timestamps, HTTP status, attempts and state.
Evidence survives unsubscribe/re-arm and process restart. Up to 100 completed
entries are retained, alongside pending evidence; callback credentials and raw
journal payloads are excluded. The feature starts on activation and does not
backfill previous trial results. The 16 isolated checks include that boundary
and retention when cancelled entries are cleaned up without further delivery.

The tunnel is running with a replacement credential; the original credential was revoked
after a browser clipboard-paste incident. Startup is guarded against reuse of
that revoked key. Browser navigation now uses direct field assignment and
verification, without clipboard paste. The credential helper was tested with
synthetic input for private saving, rejected reuse and successful rotation.

`scripts/edd-cloud-events.py` is a Python standard-library stdio server intended
only for a private, workspace-associated Secure MCP Tunnel. The tunnel provides
the connection's authorization boundary. One process represents one commander;
it is not an anonymous public server or a multi-user OAuth implementation.
Run only one bridge against a given state directory.

The bridge exposes MCP 2.0 `server/discover` (version `2026-07-28`),
`events/list`, `events/subscribe`, `events/unsubscribe`, and one read-only
`get_event_bridge_status` tool. Legacy `initialize` is supported for tunnel
stdio startup, but event capability is advertised only with the modern version.
It does not proxy the existing commander's other MCP tools.

The event is `edda.journal_event`. Arguments are:

```json
{"types":["Touchdown","Disembark","Embark","LaunchSRV","DockSRV"],"max_events":1}
```

Choose 1–16 literal journal kinds. `max_events` defaults to one and is capped at
20. This is a deliberate subscription filter, independent of the ingestion
stream: the bridge subscribes to all new event types upstream. Each notification
contains the journal kind, source sequence, occurrence timestamp and a kind-only
summary. Arbitrary journal payloads, chat text, tokens and callback credentials
are not forwarded or logged. Exploration snapshots are not journal events and
are ignored by this prototype.

Subscriptions and pending webhook deliveries are persisted in a private SQLite
database under `.eddington/cloud-events/`. Subscription identity includes the one
configured principal, callback URL, event name and canonical arguments.
Refresh retains the captured-event budget; to run another one-event test,
unsubscribe and subscribe again. Expiration is at most one hour, honoring shorter
requested lifetimes. There are at most eight active subscriptions.

Callbacks require public HTTPS on port 443. DNS answers are validated on every
connection, and the connection uses those exact addresses with the original
hostname for TLS verification and Host. Redirects are never followed. Signed
challenge verification must succeed before activation. Delivery uses Standard
Webhooks HMAC-SHA256 signatures, up to four attempts with exponential backoff,
stable event IDs and exact persisted body bytes; signing timestamps are fresh
on each attempt. HTTP 410 and 413 are not retried. Secret replacement retains
both signatures for a 60-second rotation window.

There is no historical replay. Reconnection resumes after the current stream
watermark; disconnections and explicit lag counts remain visible in status.
Captured, pending notifications survive a process restart, but events arriving
while the stream is disconnected cannot be recovered through this bridge.
Delivery can be duplicated after an ambiguous network failure or a crash after
remote receipt; the stable event ID supports receiver deduplication.

## Local checks

```sh
python3 scripts/check-cloud-events.py
python3 scripts/check-cloud-events.py --live
```

The default tests use isolated temporary storage and synthetic callback
responses, including challenge failures, filters, duplicate suppression, signed
requests, secret rotation, expiry, restart persistence, retries, unsubscribe and
unsafe callback destinations. They do not contact ChatGPT or the live server.

`--live` starts the real stdio bridge, checks discovery and its status tool, and
verifies connection to the existing Eddington feed. It creates no subscriptions and
sends no webhooks. This check has passed against the running ingestion server.

## Private tunnel setup

Follow the current [Secure MCP Tunnel guide](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels).
The session has installed OpenAI's official `tunnel-client` v0.0.18 macOS arm64
binary under ignored `.eddington/bin/`, verified against its published SHA-256:
`ba7a0994f7dd15bc8708aa1602ecf54371a492319a641ab9c33dc00f1fd56bfe`.
The official `help quickstart` was checked before configuring the profile.

A private tunnel was created with the user's approval and associated with the
Personal Organization and the available ChatGPT workspace. Its actual identifier
and non-secret profile are stored under ignored `.eddington/cloud-tunnel/profiles/`.
No runtime credential has been acquired by the bridge automatically.

1. In [Platform API keys](https://platform.openai.com/settings/organization/api-keys),
   create a dedicated runtime key with Tunnels Read + Use access to that tunnel.
   Do not use an admin key for the running client.
2. From the Eddington repository, enter it locally at a hidden prompt:

   ```sh
   python3 scripts/configure-cloud-tunnel.py
   ```

   The helper writes `.eddington/cloud-tunnel/runtime.key` with mode 0600. The
   tunnel profile contains a file reference, never the literal key. Do not paste
   the key into chat, command arguments or screenshots.
3. Validate and run the profile:

   ```sh
   .eddington/bin/tunnel-client doctor --profile edd-events --profile-dir .eddington/cloud-tunnel/profiles --explain
   sh scripts/start-cloud-tunnel.sh
   ```

   This is an intentionally foreground prototype run. Keep it alive for
   discovery, subscriptions and callbacks. The resolved loopback health URL
   is written to `.eddington/cloud-tunnel/health.url`; check `/readyz` and `/health/mcp`
   there. A ready tunnel is separate from successful discovery of its child.
   For later managed supervision, use the official `runtimes connect` and
   `runtimes status` commands, not `nohup` or `disown`.
4. In [ChatGPT Plugins](https://chatgpt.com/plugins), add a custom MCP server,
   select Connection: Tunnel and choose the created Eddington tunnel. This prototype
   relies on the tunnel's workspace authorization and does not add OAuth.
5. Confirm the plugin lists `get_event_bridge_status` and
   `edda.journal_event`. Refresh/rescan after changes. Make a status tool call.

## One-event chat and voice test

Use the [official MCP Events lifecycle](https://developers.openai.com/plugins/build/mcp-events).
In a Work Cloud chat with the private plugin selected, say:

> Subscribe to Eddington's edda.journal_event for types Touchdown, Disembark, Embark,
> LaunchSRV and DockSRV, with max_events 1. When it arrives, tell me its kind,
> occurrence time and sequence. This is a delivery test.

Then verify these checkpoints independently:

1. ChatGPT discovers the event and sends `events/subscribe`.
2. Callback challenge verification succeeds and the subscription persists.
3. Generate one matching real game event.
4. `get_event_bridge_status` reports one captured and one delivered event with
   no drops. A delivery log saying `accepted` only establishes HTTP 2xx receipt.
5. The Work chat receives the correct source event without a follow-up prompt.
6. With voice active, observe whether it speaks automatically, whether it waits
   until the user finishes speaking, and whether ordinary conversation retains
   the event context. Record the actual behavior; the docs do not guarantee it.
7. Stop monitoring and confirm `events/unsubscribe` removes the subscription.

If event discovery or voice response is unavailable, retain the exact product
error and checkpoint. Do not label the full test successful based on synthetic
tests, local streaming, tunnel readiness or webhook acceptance alone.
