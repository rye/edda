# Optional authenticated MCP HTTP backend

`edd-mcp-server` still uses stdio by default. Optional HTTP offers an explicit
[direct TLS mode](DIRECT-TLS.md) or the unchanged loopback backend for a
separately managed, trusted local TLS proxy. It uses the
official [`rmcp` 3.7.0 Streamable HTTP transport](https://docs.rs/rmcp/3.7.0/rmcp/transport/streamable_http_server/index.html).
This change does not configure a proxy, open LAN/firewall ingress, alter a
ChatGPT connection, create a tunnel, or establish automatic voice delivery.

## Explicit scope and credentials

One process has one fixed configured principal, one upstream private-reader
credential, and optionally one independent demand credential. Every authenticated
caller shares that fixed scope. `--http-principal-id` records a bounded configured
identity; downstream credentials enforce the authorized commander/principal.
Deploy separate processes with separate credentials when scopes differ. HTTP
headers, query parameters and tool arguments cannot select a commander, namespace
or another credential. Existing public SQL reads remain restricted and search
retains its optional bounded background-demand behavior.

`--http-token-file` contains a distinct inbound bearer, at least 24 visible ASCII
bytes and at most 4096. Inbound, reader and optional demand credential files must
be private regular files with no symlink or hardlink on Unix. The inbound bearer
must differ from both upstream bearers. Secrets are never accepted inline or
forwarded as downstream authentication. Native Windows ACL verification for this
optional transport remains unsupported; stdio keeps its existing behavior.

This is static bearer authentication for an explicitly configured client. It
does not implement OAuth, dynamic client registration, authorization discovery,
browser CORS, or an interoperable ChatGPT connector setup. Do not treat a digest
comparison or a principal label as additional upstream authorization.

## Operator configuration boundary

The cleartext backend refuses non-loopback bind addresses. Existing proxy operation requires
`--tls-terminated-at-trusted-local-proxy` and an HTTPS `--http-public-url` whose
path is exactly `/mcp`. For example, an operator can prepare the following launch
after configuring the proxy and private files separately:

```sh
cargo run --quiet -p edd-mcp-server -- \
  --server https://private-eddington.example.invalid \
  --token-file /absolute/private/reader.token \
  --http-bind 127.0.0.1:8740 \
  --http-public-url https://eddington.example.invalid/mcp \
  --http-token-file /absolute/private/mcp-client.token \
  --http-principal-id configured-client \
  --tls-terminated-at-trusted-local-proxy
```

The trusted proxy must terminate TLS, restrict its public access, preserve the
configured public `Host` and the single `Authorization` value, and forward only
the intended `/mcp` endpoint to loopback. The backend validates the exact public
host and port; `X-Forwarded-*` routing hints never override them or authorize a
caller. It rejects forwarded user/authorization selectors. Loopback is a trusted
local boundary, not protection from malicious software already running as the
same local user. No proxy or certificate was deployed by the implementation.

Absent `Origin` is accepted for native clients. Present origins are denied unless
explicitly listed with repeated `--http-allowed-origin https://client.example.invalid`.
Each allowed origin has an exact scheme, host and port; wildcard and `null` are
refused. Duplicate Authorization, Host, Origin and MCP headers are rejected.
Every query string and caller scope/auth selector is rejected. `/mcp` accepts
POST only; session/replay headers are refused and it does not provide a
persistent GET event stream. The local
`/health/live` and `/health/ready` endpoints expose empty status responses without
authentication. Liveness checks the backend process. Readiness has one separate
probe slot and a one-second deadline: with a configured catalog, it requires a
restricted SQL connection and valid catalog generation; otherwise it requires
the private API's readiness endpoint. It never reads commander content or sends
a reader bearer. Optional demand admission does not affect query readiness.
Public queries can remain ready while the private API is unavailable; that
status does not claim private tools are available. A busy or failed probe returns
503 without diagnostic payload, and later probes can recover.

`--allow-loopback-http-for-development` is a separate explicit alternative for
owned local tests: both public URL and listener must be loopback HTTP. It cannot
be combined with the proxy flag. In HTTP mode, an upstream plaintext API is also
restricted to loopback; the stdio development setting does not widen that rule.
Both API and optional demand clients use explicit direct connections in HTTP
mode, so ambient proxy environment variables cannot reroute either bearer.
The existing stdio constructors retain their previous proxy behavior. Neither
HTTP mode is enabled by the existing launcher defaults.

## Bounded lifecycle

The SDK is configured for stateless requests, JSON responses where possible,
no SSE keepalive and no persistent protocol session registry. An SDK-generated
per-request response stream is still subject to the same deadline and byte cap.
This is caller-initiated request/response transport, not autonomous event push.

| Boundary | Limit |
|---|---|
| Accepted backend connections / listen backlog | 8 / 16 |
| TLS handshake when direct mode is selected | 3 seconds, counted within connection slots |
| Request header read / total connection lifetime | 3 seconds / 30 seconds |
| HTTP headers | At most 64, at most 16 KiB total names and values |
| Request body / complete upload | 16 KiB / 3 seconds |
| HTTP requests including response body lifetime | 4 simultaneous |
| Existing upstream Bridge operations | 2 simultaneous |
| Ordinary tools | Existing 10-second budget, 11-second transport guard |
| `wait_for_events` | Existing 20-second wait, 25-second transport guard |
| Serialized response | 1 MiB maximum |

Connection reuse is disabled. Response permits remain held until EOF, error,
deadline or client drop; the cap also applies when the SDK omits a size hint.
Requests exceeding capacity receive a bounded rejection rather than entering an
unbounded queue. Authentication errors contain no source payload or credential.
MCP responses carry `Cache-Control: no-store`; there is no access log containing
headers or request bodies. HTTP mode emits only a listening diagnostic
to stderr and keeps stdout empty; direct TLS has a separate HTTPS diagnostic.

## Verification and limits

```sh
cargo test -p edd-mcp-server --bin edd-mcp-server --test http_transport
cargo test -p edd-mcp-server --test http_transport public_query_readiness -- --ignored
cargo test -p edd-mcp-server --test bridge_protocol
cargo clippy -p edd-mcp-server --all-targets -- -D warnings
```

Tests start only owned ephemeral loopback listeners and an owned executable.
They exercise the real official SDK with legacy protocol `2025-03-26`, modern
`2026-07-28` per-request tool discovery, and fixed-reader forwarding; missing/wrong/duplicate credentials,
Host/Origin/scope rejection; output privacy; partial-header and upload timeouts; response
byte/deadline/drop bounds; effective hostile proxy environments receiving no
bearer from either direct client; and disconnected network calls releasing both Bridge
and HTTP capacity before a replacement call succeeds. Readiness tests cover
dependency loss/recovery, timeout/capacity release, and default-port HTTPS origin
matching through the official SDK. Existing stdio protocol
tests remain the default-transport regression. The SDK handles supported version
negotiation; broader client/proxy interoperability needs its own acceptance proof
before a deployment claim.

The [MCP transport specification](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/basic/transports/streamable-http.mdx)
and the [pinned SDK implementation](https://github.com/modelcontextprotocol/rust-sdk/tree/5d6a11f2ae022f513aec0f6e0f10f89a57891a7f/crates/rmcp/src/transport/streamable_http_server)
inform the stateless Host/Origin boundary. No live MCP registration, upstream
credential, SQL role, service or account configuration was changed by these tests.
