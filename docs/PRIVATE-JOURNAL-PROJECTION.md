# Private journal archive to PostgreSQL

`edd-journal-projector` optionally mirrors the durable private journal archive into PostgreSQL. It reads committed archive files directly, so it can backfill and resume independently of the live event stream. It does not use SSE as a replay log, publish journal scans to the public catalog, send notifications, or require a collector update.

The filesystem archive remains the replay authority. The first SQL projection stores raw transport facts, parsed event JSON and a contiguous checkpoint. It does **not** replace the current server-side commander reducer: current position, inventory and exploration opportunities are still reconstructed by the journal server. Do not interpret mirrored inventory deltas as an independently authoritative SQL inventory total.

## Explicit setup and commands

Use a dedicated Eddington database, with the existing local connection/credential configuration. The private migration is separate from public catalog migrations. These commands are opt-in and do not run when starting the collector or event client:

```sh
cargo build -p edd-journal-projector
cargo run -p edd-journal-projector -- --database edda-dev migrate
cargo run -p edd-journal-projector -- --database edda-dev project \
  --archive-dir .eddington/server --batch-size 256
```

Follow newly committed archive files without coupling journal acknowledgments to PostgreSQL availability:

```sh
cargo run -p edd-journal-projector -- --database edda-dev project \
  --archive-dir .eddington/server --follow --poll-seconds 5
```

The enrollment file contains the archive's opaque collector/stream IDs. Pass those IDs to inspect a mirrored stream:

```sh
cargo run -p edd-journal-projector -- --database edda-dev status \
  --collector-id COLLECTOR-ID --stream-id STREAM-ID
```

No secrets belong in command arguments or chat. The projector uses the same libpq-style local PostgreSQL settings as the sample catalog CLI. A separate restricted service role is a later deployment step; the initial local developer commands require access to their owned schemas.

## Storage and recovery boundary

`edda_private.journal_stream` keys a checkpoint by `(collector_id, stream_id)`. `edda_private.journal_event` stores one fact by that identity plus `source_sequence`; event-ID uniqueness is scoped to the same collector/stream. SQL facts and checkpoint advance in one bounded transaction. A missing sequence blocks later facts rather than being silently skipped. Re-running after restart verifies the existing prefix and does not reapply it as new data.

The source reader accepts both legacy `records/<sequence>.json` and immutable `batches/<commit-id>.json` archive layouts. Temporary files are ignored. Record digests, file/sequence metadata, enrollment identity and configured size/index bounds are validated. A source rewrite below the checkpoint, a changed receipt record, or a contradictory SQL row fails rather than overwriting the history. The projector never deletes or rewrites the source archive.

`raw_bytes` preserves exact UTF-8 source bytes, including line endings and malformed JSON. `raw_line` is a convenience text copy and is null for literal NUL bytes that PostgreSQL TEXT cannot represent. `payload` uses PostgreSQL JSON, preserving unknown valid JSON without JSONB's numeric/escape restrictions. Malformed source JSON remains stored with a parse status and null payload; it is not a transport gap. Convenience event-kind/timestamp hints are secondary to raw input and cannot invent missing values.

The private schema has no PUBLIC grants. Its data is separate from `edda_catalog` and is not added to public query views. Raw private data has no automatic expiry in this prototype. Mirroring temporarily retains both filesystem and SQL representations; source cleanup or archival compaction is a separate future policy, not a side effect of projection.

## Boundedness and current limits

Each SQL write transaction is capped by record count and raw bytes. Archive scanning retains bounded metadata plus at most one decoded source batch; it does not deserialize all raw history into a single vector. The initial follow loop rescans the archive and verifies the stored prefix, so its cost grows with retained history. Measure this before large-history throughput claims. `--max-index-records` bounds metadata growth; reaching a cap stops explicitly.

No automatic SQL commander-state projection, tenant-login system, eviction policy, full galaxy loading or source hydration is included. The mirror is useful for inspecting private history and establishing durable SQL ownership while avoiding a second divergent game-state reducer.

## Isolated integration proof

After building the relevant binaries, run:

```sh
cargo build -p edd-ingest-api -p edd-journal-projector -p edd-catalog-cli
cargo test -p edd-private-journal --test projection -- --ignored
cargo test -p edd-mcp-server --test commander_catalog -- --ignored
```

The Rust tests create uniquely generated disposable databases and synthetic
temporary archives, then stop only owned child processes and drop only the
databases/roles they created. They never accept `edda-dev` as a target, read live
journals, restart the user's server, run speech or contact upstream providers.
The test role needs permission to create/drop those disposable databases. The
private SQL proof preserves optional database retention through
`EDDINGTON_KEEP_PRIVATE_TEST_DATABASE=1`; details and the retired Python assertion
mapping are in [RUST-VERIFICATION.md](RUST-VERIFICATION.md).

Coverage includes gap/retry/restart/follow behavior, source-rewrite rejection,
malformed/NUL/huge-number retention, per-stream identity and injected SQL-batch
failure with an unchanged checkpoint. The companion proof exercises public sample
queries through both actual MCP and catalog CLI binaries against a real temporary
authenticated API, with separate collector/reader credentials, movement, source
versus receipt ages, missing/explicit centers and unavailable catalog/API paths.
This is sample integration, not a full-history throughput benchmark.
