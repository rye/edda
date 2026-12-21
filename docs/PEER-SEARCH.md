# Peer searches

`eddington peer` asks one other Eddington instance to run a read-only catalog
search and prints its answer. The caller needs no catalog, database login or
running service of its own.

It sends the existing typed body search to the peer's authenticated
`POST /v1/galaxy/search/bodies` route. It cannot send SQL, and the peer applies
the same reader credential, request limits and deadline as for any API reader.
See [galaxy searches](GALAXY-SEARCH.md) for the search itself.

## Configure a peer

Add a table per peer to the shared `eddington.toml`. Names have 1 to 64 letters,
digits, hyphens or underscores. A peer is an endpoint, not a service role, and
no role reads these tables.

```toml
[peers.catalog-host]
endpoint = "https://catalog.example.test"
token_file = "path/to/catalog-host-reader.token"
# timeout_seconds = 8
# allow_insecure_http = false
```

- `endpoint` has no path, credentials, query or fragment. HTTPS is required
  unless `allow_insecure_http` is true, which sends the token unencrypted.
- `token_file` is relative to the configuration file. It holds the **peer's**
  reader token. That token also permits the peer's private reads, so give it only
  to a caller that may have those.
- `timeout_seconds` is 1 to 30.

The command uses `--config`, then `EDDINGTON_CONFIG`, `EDD_CONFIG` or the
deprecated `EDDA_CONFIG`, then searches upward for `eddington.toml` or the
legacy `edda.toml`. It connects directly and ignores proxy environment variables.

## Search

```sh
eddington peer bodies catalog-host --near-system Sol --radius-ly 50 --limit 10 \
  --filter '{"landable": true, "signals": [{"name": "biological"}]}'
eddington peer bodies catalog-host --center -10.5 0 22
```

The peer name and a start are required. Without a start the API would use the
last location of the peer's commander, which a caller could mistake for its own.
`--timeout-seconds` overrides the configured deadline.

Standard output has one JSON document:

```json
{
  "peer": "catalog-host",
  "search": "bodies",
  "result": {
    "rows": [],
    "search_complete": true,
    "searched_radius_ly": 50.0,
    "center_ly": [0.0, 0.0, 0.0],
    "center_context": {"kind": "system", "address": "10477373803", "system": "Sol"}
  }
}
```

`peer` is the configured name whose endpoint answered. The API does not assert an
identity of its own. With HTTPS, the certificate authenticates the endpoint.
Empty `rows` mean that this peer found nothing within `searched_radius_ly`. If
`search_complete` is false, the search stopped early.

## Failures

A failure exits with a nonzero status, writes nothing to standard output and
names the peer and one of these on standard error:

| Failure | Meaning |
| --- | --- |
| `unreachable` | No connection, including name resolution and TLS failures |
| `timeout` | No complete answer before the deadline |
| `unauthorized` | The peer rejected the credential |
| `refused` | The peer explains what is wrong with the search |
| `unavailable` | The peer is busy, has no typed catalog or reached its own query deadline |
| `unsupported` | The endpoint does not have this search |
| `interrupted` | The connection failed after it was made |
| `invalid_request` | The request is over 4096 bytes or cannot be built |
| `invalid_response` | The answer is over 1 MiB, has the wrong form or has too many rows |
| `http_NNN` | Any other status; the body is withheld |

The command never retries or falls back to another peer or a local catalog. Errors contain neither the token nor the endpoint. The deadline covers the
whole exchange. Stopping the command closes the connection. Work already running
on the peer remains subject to its own database deadlines.

## Why request and response is enough

One request with one bounded response covers this first workflow. The caller
starts it, it only reads, and it ends with a result or a failure. The existing
HTTP route already provides authentication, limits and deadlines, so a second
protocol would add connection state without adding a capability.

A persistent bidirectional channel is deferred until there is a concrete
operation that a peer has to initiate. Discovery, fan-out, merged results and
automatic routing are also out of scope. The typed request and result are
separate from the HTTP exchange in `eddington/src/peer.rs`, so a later
transport need not change them.

## Verification

```sh
cargo test -p eddington --features services peer
cargo test -p eddington --features services --test peer -- --ignored
```

The first command opens no sockets. The second starts an isolated PostgreSQL
server and two loopback `eddington ingest-api` instances with different synthetic
catalogs, then runs `eddington peer` against them. It also checks the failures
with loopback listeners.
