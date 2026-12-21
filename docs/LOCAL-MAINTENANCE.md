# Local Rust maintenance

`edd-admin` in the ingestion API package replaces `create-dev-token.py` and
`read-commander.py`. It opens no database, starts no service and changes no host
configuration. Existing server invocations still select `edd-ingest-api` by
default when the package has multiple binaries.

Create independent local credential files explicitly:

```sh
cargo run --quiet -p edd-ingest-api --bin edd-admin -- create-token .eddington/collector.token
cargo run --quiet -p edd-ingest-api --bin edd-admin -- create-token .eddington/reader.token
```

The command uses 32 OS-random bytes, encoded as 64 hexadecimal characters. It
creates new parent directories privately on Unix, opens the file exclusively
with mode `0600`, syncs it and the containing directory, and reports success without
printing the secret. Existing files are never replaced. Existing parent
permissions are not changed. Windows ACL and power-loss acceptance remain
separate platform work. These commands do not copy tokens or enroll a service;
only the collector credential belongs on the game PC.

Read a selected private projection using the separate reader credential:

```sh
cargo run --quiet -p edd-ingest-api --bin edd-admin -- read-commander \
  --server http://127.0.0.1:8733 --token-file .eddington/reader.token --allow-insecure-http
```

The default is commander context; choose `--inventory` or `--opportunities` for
the other fixed read endpoints. Both cannot be selected together. HTTPS is the
default requirement; the example explicitly opts into development HTTP.
URLs cannot contain credentials, query strings or fragments, and redirects are
refused. The token is read from a bounded local file rather than an argument;
Unix private-reader files accessible by group/other users are rejected.

Successful output is the requested private JSON, bounded to 1 MiB and a ten-second
request deadline. Error response bodies and secret values are withheld. This is
an explicit local private read, not a public export or logging interface. It
never submits hydration, writes commander state or contacts a source provider.

```sh
cargo test -p edd-ingest-api --test maintenance
```

Tests use generated temporary files and synthetic local HTTP responses. They
verify independent secrets, Unix permissions, exclusive creation, no secret
printing/replacement, authenticated reads, HTTP opt-in, failed-auth body
redaction, redirect refusal and response bounds. No live token was generated or
changed during implementation.
