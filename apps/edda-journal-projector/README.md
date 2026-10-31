# Optional private journal projector

This separate worker mirrors the existing ingestion server's retained filesystem journal archive into PostgreSQL. It consumes immutable committed archive files, not the best-effort live SSE feed, so it can catch up after offline time and reconstruct the same facts after restart. It does not contact the collector, change the ingestion service, play audio, delete raw files, or write any public catalog relation.

This increment is a **raw-fact mirror with a transactional contiguous cursor**. It does not implement a second commander/location/inventory reducer, integrate private facts into catalog search, or make PostgreSQL the journal authority. The retained filesystem archive remains the authority; SQL rows are a verifiable secondary projection.

## Explicit commands

Use a dedicated database. The proposed deployment destination is `edda-dev`; migrations and projection are opt-in separate commands, never implicit effects of running the ingestion server. Connection settings use the same `PGHOST`, `PGPORT`, `PGUSER`, and `PGPASSFILE` handling as the catalog CLI. No password or database URL needs to appear in command arguments.

```sh
cargo run -p edda-journal-projector -- --database YOUR_DATABASE migrate
cargo run -p edda-journal-projector -- --database YOUR_DATABASE project \
  --archive-dir PATH_TO_EXISTING_SERVER_ARCHIVE --batch-size 256
cargo run -p edda-journal-projector -- --database YOUR_DATABASE status \
  --collector-id YOUR_COLLECTOR --stream-id YOUR_STREAM
```

`project` defaults to a single pass. Add `--follow --poll-seconds 5` to rescan for committed files repeatedly. The worker never acquires the ingestion writer's exclusive archive lock and never opens archive files for writing. It reads `enrollment.json`, legacy `records/<20-digit-sequence>.json`, and version-1 `batches/<commit-id>.json`; unfinished `.tmp` files are ignored. New files arriving during a frozen scan are handled on the next pass. A malformed/corrupt final archive file fails the pass rather than being silently skipped.

The default metadata index cap is 1,000,000 records; `--max-index-records` is explicit and capped at 5,000,000. The index holds identities/hashes/locators, not all raw payloads. One decoded artifact cache is limited to 8 MiB input; SQL insertion batches contain at most 256 records and 4 MiB of raw lines. Prefix verification reads at most 16 records per query, bounding raw verification data to 16 MiB. Metadata overhead, SQL decoding and convenience payload copies add memory beyond source-byte limits. Reaching any bound stops/reports rather than drops facts.

## Schema and fidelity

The new migration `0002_private_journal.sql` owns only `edda_private`; it neither depends on nor alters the public catalog migration. The private migration ledger verifies its source checksum before reuse. Public schema/table access is revoked; production requires a dedicated private projection DB role before exposing this database to other principals.

- `journal_stream`: primary key `(collector_id, stream_id)`; `projected_through` is a contiguous unsigned-64-bit numeric sequence.
- `journal_event`: primary key `(collector_id, stream_id, source_sequence)` and unique event identity within that stream. It stores transport file identity/offset, receipt time, canonical record digest, exact `raw_bytes`, optional `raw_line`, convenience `payload`, parser status and bounded event-kind/timestamp hints.

`raw_bytes BYTEA` is always exact, including newline and rare literal NUL bytes. `raw_line TEXT` is NULL only when PostgreSQL TEXT cannot represent the source line. Convenience payload uses PostgreSQL `JSON`, deliberately not `JSONB`: valid unknown escaped-NUL strings and very large numeric literals must not be lost to JSONB conversion limits. Missing, NUL-containing or oversized indexed metadata hints remain NULL while the original JSON/raw bytes remain available. Malformed or unsupported JSON is retained with `parse_status='malformed_json'` and NULL payload; this is not a rejected transport record or a skipped sequence. Valid JSON has `parse_status='json'`.

Unsigned sequence/address numbers are never converted through floating point. Cursor/offset/receipt numeric columns cover the complete unsigned 64-bit range. JSON reports serialize sequence watermarks as decimal strings.

## Replay, gaps and failure behavior

Every run validates archive framing, record bounds, original event hashes and conflicting source identities before SQL projection. It verifies the already-projected SQL prefix against the current archive, including exact raw facts and convenience fields. A changed or missing historical source record, conflicting SQL row, or invalid migration checksum fails closed; no existing fact is overwritten to hide it. Restore/reconcile the authoritative archive deliberately rather than deleting the cursor.

Each bounded transaction obtains a stream-specific advisory lock, verifies the current cursor, inserts only the next contiguous records, and advances the cursor in the same commit. A source gap stops at the last contiguous fact and reports `waiting_for_sequence`; later records remain available for a future pass. A failed insert or commit cannot advance an independently saved cursor. Retrying after uncertain connection failure reads committed SQL state and verifies it before proceeding. Previous successfully committed batches remain committed if a later batch fails.

Reports include `inserted`, `duplicates` (exact matching insert conflicts), `verified_existing`, `projected_through`, `source_records`, and any missing next sequence. Normal repeat runs insert zero new rows and verify existing ones. Status explicitly labels `raw_authority:filesystem_archive` and `projection:raw_facts_only`.

The sample-first follow implementation intentionally re-audits source metadata and SQL prefix on each pass. It trades throughput for conflict detection and does not claim full-history scale; benchmark before selecting a shorter polling interval or designing an incremental immutable-artifact manifest. No raw retention/expiry policy is introduced.

## Validation

Unit tests use isolated synthetic temporary archives and no database: mixed legacy/batch ordering, gaps/reopen, exact duplication, source conflicts/corruption, bounded input, source rewrite detection, unknown JSON and NUL fidelity.

The Rust SQL/CLI/follow integration proof creates its own disposable database:

```sh
cargo build -p edda-journal-projector
cargo test -p edda-private-journal --test projection -- --ignored
```

It verifies raw fidelity, idempotent replay, actual follow/status commands,
below-cursor rewrite rejection and atomic fact/checkpoint rollback. The companion
API/MCP proof and test-only database-retention option are documented in
[Rust verification](../../docs/RUST-VERIFICATION.md). No live archive is needed.
