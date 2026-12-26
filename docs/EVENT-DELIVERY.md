# Event delivery to a chat

`eddington mcp` can push live journal events to a subscribed chat, next to its
normal tools. It implements [MCP Events](https://developers.openai.com/plugins/build/mcp-events)
with webhook delivery. The [Mac role's tunnel](NAMED-ROLES.md#mac-companion-with-a-private-tunnel)
turns it on. Other MCP clients on the same computer keep the normal tools and
can still use the bounded event wait.

## Ownership

Event delivery needs `--event-state-dir DIRECTORY` and the stdio transport. One
process owns the directory through `listener.lock`; a second one refuses to start
event delivery. The role uses `.eddington/cloud-events/`, or the same folder under
an existing `.edda/`. Subscriptions, pending deliveries, the objective and notes
are in `subscriptions.sqlite3` there, readable only by its owner.

Each process and its directory serve one commander. If the API has
[several](COMMANDERS.md), set `--commander` or `commander` under `[reader]`; each
event names the commander in `commander`. The tunnel's workspace association decides
who can reach it, so don't expose it through a public proxy.

## Subscribe

The event is `edda.journal_event`. For example:

```json
{"types":["Touchdown","Disembark","Docked"],"max_events":null}
```

- `types` takes 1–64 journal event names.
- `max_events` is 1–20 and defaults to 1. `null` continues until the subscription
  ends. A refresh keeps the count; unsubscribe and subscribe again to reset it.
- A subscription lasts at most one hour, and the client must refresh it. At most
  eight can be active.
- Subscribing needs a connected journal stream and a callback that echoes a
  signed challenge.

A delivery holds the event name, sequence, time, a one-line summary and the
companion context. It never holds the raw journal payload or chat text.

There is no replay. Events that arrive while the stream is disconnected are not
sent. Captured events survive a restart. Up to 64 wait per subscription; later
ones are dropped and counted as `backlog_dropped`.

## Callbacks

Callbacks must be public HTTPS on port 443. Every DNS answer is checked, and the
connection uses only the checked addresses. Redirects and proxies are not used.

Requests are signed with Standard Webhooks HMAC-SHA256. A failed delivery is
tried up to four times with growing delays and the same event ID and body. A 4xx
answer other than 408 or 429 is final, and 410 also removes the subscription. A
replaced secret stays valid for 60 seconds. An unclear network failure can cause
a duplicate, so receivers should compare event IDs.

## Companion context

- `get_companion_context` reads the objective, notes and observed location.
- `set_companion_objective` saves a goal the user asked for.
- `clear_companion_objective` drops an active goal. A completed one stays.
- `remember_companion_note` keeps the latest 16 notes the user asked for.
- `get_event_bridge_status` reports the stream, subscriptions and recent
  deliveries, without callback addresses or secrets.

To let a docking complete an objective, give both `target_system_address` and
`target_market_id` as decimal strings. The docking must have a later sequence
and a later time than the objective. A name-only target records an unconfirmed
match and stays active. An objective saved without a revision must be set again.

A delivery with an HTTP 2xx answer shows that the callback received it. It does
not show that the chat ran or that voice playback spoke.

## Checks

`cargo test -p edd-mcp-server --lib push` runs the contract and security tests
without a network. `scripts/check-tunnel-role.py` runs the role against a fake
tunnel client.
