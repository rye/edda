# Optional direct TLS transport

`edd-http` can terminate TLS for the journal API and the explicit MCP direct-TLS
mode. This is an opt-in implementation, not an active deployment. It does not
enroll certificates, install trust, open a firewall, create accounts, rotate
credentials, register a connector or start an existing service.

The production path uses already cached Rustls 0.23.46 and Tokio-Rustls 0.26.6,
with the ring provider, safe default TLS 1.2/1.3 versions and HTTP/1.1 ALPN. It
does not use OpenSSL at runtime. Application bearer authentication, MCP exact
Host/Origin validation, body limits, scoped SQL clients and durable upload permit
ownership stay in the applications. TLS supplies transport protection, not a new
commander/principal capability or client-certificate authentication.

## Local files and connection bounds

Server certificate and key are an explicit PEM file pair. The certificate file
is at most 256 KiB and contains at most eight certificates, each at most 64 KiB.
The unencrypted key file is at most 64 KiB and must contain exactly one supported
PKCS#1, PKCS#8 or SEC1 private key matching the leaf certificate. Malformed,
encrypted, empty or mismatched keys are refused before a listener starts.

On Unix, both files must be owned regular files with one link, no leaf symlink,
and stable metadata across a no-follow, nonblocking open and bounded read. The
key must have no group/other permissions; the certificate must not be writable
by group/other. Errors do not print PEM data. Server key ACL validation on other
platforms fails closed pending a native acceptance proof. This does not prevent
the separate Windows collector from using HTTPS.

Accepted TCP sockets acquire a physical connection slot **before** spawning a
TLS handshake. Handshakes have a three-second application deadline and stop on
shutdown. A stalled handshake therefore consumes one of the existing finite
slots, rather than creating an unbounded queue or task population. MCP's
30-second connection lifetime includes its handshake. Header deadlines begin
after TLS and retain their existing three-second bound. The journal API keeps
its long-lived SSE behavior and five-second graceful drain. No TLS connection
can release an upload permit still owned by a durable receipt worker.

## Journal API and collector

After separately obtaining and placing a certificate/key suitable for the LAN
hostname or address, an operator may configure:

```sh
eddington ingest-api --bind 0.0.0.0:8733 \
  --data-dir /private/eddington/journal --collector-id configured-collector \
  --token-file /private/eddington/collector.token \
  --reader-token-file /private/eddington/reader.token \
  --tls-cert-file /private/eddington/server-chain.pem \
  --tls-key-file /private/eddington/server-key.pem
```

Without the new pair, existing server behavior is unchanged. Existing collector,
reader and optional interest credentials remain separate. Shared-audience
development mode retains its loopback restriction even when TLS is configured.

The collector requires HTTPS by default. Its new optional `--ca-file` adds at
most eight certificates from one nonempty regular PEM bundle of at most 256 KiB
to that client's existing default root store. It neither replaces default roots
nor changes OS trust. Certificate-chain and hostname verification remain active;
there is no insecure-verifier option. `--ca-file` requires an HTTPS server URL.
The public CA bundle read is cross-platform; on Unix it also uses no-follow,
nonblocking open and verifies the opened file identity. An independently trusted
private CA may be passed explicitly when public/default trust is unsuitable.

## MCP contract extension

Stdio remains the default. Existing trusted-proxy and isolated loopback HTTP
modes retain their behavior. A third explicit mode, `--direct-tls`, is mutually
exclusive with both and requires `--http-tls-cert-file` and
`--http-tls-key-file`. A non-loopback bind is accepted only in this direct mode.
The public URL must still be an exact HTTPS `/mcp` endpoint, and the inbound
bearer remains independent of the upstream reader and demand credentials.

```sh
eddington mcp --server https://private-api.example.invalid \
  --token-file /private/eddington/reader.token \
  --http-bind 0.0.0.0:8740 \
  --http-public-url https://eddington.example.invalid:8740/mcp \
  --http-token-file /private/eddington/mcp.token \
  --http-principal-id configured-client --direct-tls \
  --http-tls-cert-file /private/eddington/server-chain.pem \
  --http-tls-key-file /private/eddington/server-key.pem
```

The certificate must be trusted by the actual client and valid for the URL's
hostname/address. Establishing that trust and external client interoperability
is an operator integration step. This implementation adds no OAuth/discovery,
session scope selector, arbitrary forwarded authority, HTTP/2 or automatic
certificate reload/renewal. Production certificate lifecycle and target-platform
acceptance remain separate from the synthetic proof.

## Synthetic acceptance

Owned loopback tests use short-lived test-only certificates generated by the
already installed OpenSSL binary. They do not install or persist a real CA.
Tests prove trusted success, default-root and wrong-name refusal, counted stalled
handshake timeout/recovery, cleartext refusal, file bounds/permissions/link/key
matching, real API audience and idempotent receipt behavior, actual collector
raw-wire fidelity with explicit CA trust, and MCP bearer/Host/Origin/upstream
scope under direct HTTPS. Existing plain-HTTP tests cover preserved behavior.

```sh
cargo test --offline -p edd-http
cargo test --offline -p edd-ingest-api --test tls_transport
cargo test --offline -p edd-collector --test tls_transport
cargo test --offline -p edd-mcp-server --test http_transport
```
