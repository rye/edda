# Journal API HTTP and legacy read bounds

The journal API authenticates collector uploads before JSON/body buffering and
keeps a finite persistence budget across request cancellation. The legacy
filesystem Store's normalized reads run outside Tokio's async threads with a
separate finite budget. Existing audience separation, successful JSON fields,
live-only event watermark and journal acceptance semantics are preserved.
This change does not switch filesystem authority, configure SQL metadata,
enroll a login, deploy a listener, or add automatic speech.

| Boundary | Limit/behavior |
|---|---|
| Physical accepted connections / backlog | 32 / 16, including SSE and health |
| Headers | 3-second read, 32 KiB HTTP buffer, at most64 headers |
| Upload header check | At most16 KiB names/values; exactly one collector Authorization |
| Collector body | 4 MiB, 256 records, 5-second complete-upload deadline |
| Collector upload/persistence workers | 2 shared permits, try-acquire,429 when busy |
| Legacy Store reads / initial event subscription | 4 shared permits, try-acquire,503 when busy |
| Legacy read wait | 2 seconds, then503; worker retains its permit until it finishes |
| Event streams | Existing Hub maximum8 subscribers, default queue16; release initial-read permit before streaming |
| Network shutdown | Watch notification, graceful connection shutdown, up to5 seconds per active network connection |

Collector and reader/interest credentials remain independent. Invalid collector
authentication is rejected before waiting for an upload body; reader/interest
authorization is checked before admitting a normalized read worker. Overflow,
incomplete uploads and busy responses do not change durable receipt progress.
Duplicate Authorization values are refused for every audience. Uploads return
401 for invalid authentication, 413 for excess body bytes and 408 for incomplete
input; upload responses carry `Cache-Control: no-store`. Connection reuse is
disabled; live SSE keeps its supported stream lifetime within the connection cap.

An upload permit is held by both its async request and its blocking persistence
worker. Dropping the request does not cancel an already running filesystem
operation. The worker therefore keeps capacity until the operation ends, even
if the caller disconnects and will need to retry the exact batch. A retained
read permit follows the same rule after cancellation or a two-second timeout.
Neither path silently reopens capacity while detached work is still queued or
running. The limits bound this application's blocking work; they are not OS
quotas or aggregate RSS/CPU measurements.

Private context, inventory, body, opportunities and minimal-interest snapshots
still use the same Store mutex and applied prefix, inside a blocking worker.
Readiness returns503 on saturation/timeout/failure. `/health/live` does not take
the Store mutex and remains responsive while workers wait on slow persistence.
The event endpoint offloads only Hub subscription setup; it introduces no Store
lock and releases its read permit before returning the live SSE body. Existing
live-only cutoff/order, subscriber capacity and keepalive behavior remain.

Shutdown closes idle SSE streams and stops accepting connections. The five-second
grace is a network lifecycle bound, not a deadline on filesystem synchronization
or a promise that an uncancellable disk worker/process has exited. Graceful
shutdown does not discard potentially committed journal work or acknowledge
an uncertain operation as failed-and-uncommitted.

The default API remains a development HTTP service; use the existing explicit
TLS-proxy boundary for protected transport. These resource limits do not add TLS,
multi-tenant authorization or arbitrary remote-host trust.

## Verification

```sh
cargo test -p edda-ingest-api --bin edda-ingest-api
cargo test -p edda-ingest-api --test ingress --test credential_audiences
cargo test -p edda-ingest-api --test journal_process -- --ignored
cargo clippy -p edda-ingest-api --all-targets -- -D warnings
```

Tests use only generated private stores and owned loopback processes. The
independent upload proof aborts Router request futures while real persistence
workers wait on a controlled Store mutex. Weak references establish that only
each worker retains its permit; a third upload is rejected until those workers
finish, then a new batch succeeds. An unsafe test-only negative control omits
the worker's permit and demonstrates the capacity leak the proof must catch.

A single-thread Tokio test holds Store while four real normalized reads wait in
workers. Liveness and busy/audience responses still progress; aborted and timed-out
callers cannot free the blocked workers' slots. Once released, readiness and SSE
recover, and the stream retains no initial-read permit. Existing process tests
cover authenticate-before-body, slow header/upload expiry, credential scopes,
restart/replay and live subscriptions.
