# Bounded HTTP serving ownership

`edda-http` owns the TCP listener and HTTP/1 connection lifecycle. Applications
provide an Axum router, explicit connection bounds, a caller-owned shutdown watch
and optional local TLS configuration. It has no domain, SQL, bearer credential, signal or
durable storage dependency. Unix listener reuse is explicit; other platforms
retain their existing socket defaults.

The applications retain authentication, origin/host validation, request and
response body limits, readiness, routes, SSE/MCP semantics and worker ownership.
In particular, dropping a connection does not release the ingest API's upload
permit while its durable receipt worker still owns that permit.

| Serving bound | Journal API | MCP HTTP backend |
| --- | --- | --- |
| Physical connections, including partial headers and streaming responses | 32 | 8 |
| Listen backlog | 16 | 16 |
| Header deadline | 3 seconds | 3 seconds |
| Header buffer | 32,768 bytes | 32,768 bytes |
| Hyper header count | Explicit 64 | Default 100 in pinned Hyper 1.12.0 |
| HTTP keep-alive | Disabled | Disabled |
| Whole connection lifetime | Until disconnect/shutdown | 30 seconds |
| Saturation | Close new socket; 25 ms backoff | Close new socket; 25 ms backoff |
| Shutdown | Graceful, at most 5 seconds per connection | Abort connections |

These values preserve the two applications' prior behavior. Setting an explicit
MCP header count would change Hyper's default parser allocation, so the shared
configuration preserves `None` for that application. Long-lived journal SSE
responses have no new lifetime cutoff. The shared crate neither sends events nor
starts subscriptions.

`cargo test -p edda-http` uses owned loopback sockets to cover occupied physical
slots, overload recovery, incomplete-header expiry, explicit/default header
counts, finite versus unbounded response lifetime, graceful drain and cutoff,
abort, configuration bounds and Unix address reuse. Application acceptance stays
in the existing ingest `ingress`, `credential_audiences`, `sql_process` and MCP
`http_transport` targets. Their opt-in SQL cases use disposable PostgreSQL;
these tests do not activate a live listener or mutate an existing deployment.

Optional [direct TLS](DIRECT-TLS.md) uses the same physical slots and explicit
bounds, including incomplete handshakes. Serving remains HTTP/1 with cooperative
Tokio shutdown; HTTP/2, Windows server key-ACL acceptance and operating-system
quotas are separate.
