# Windows journal collector boundary

Status: initial prototype, with remaining gaps documented in the component README. Library: `edd-journal`; command: `eddington collector`.

## Ownership

Read Windows game journal files as opaque complete lines, maintain durable file checkpoints and an outbound spool, and deliver unchanged journal JSON through authenticated HTTPS batches. The collector owns transport capture only. The server owns game-format parsing, normalization, event interpretation and authoritative state reduction. This decision supersedes the earlier normalized-event collector contract.

The collector is a thin standalone client deployable on a separate game PC. No PostgreSQL, public dumps, spatial archives, source adapters, catalog repositories, game-event parsers or reducers belong in its dependency graph. Carry only line framing, integrity hashing, transport-envelope types, local durability, configuration/credentials and HTTPS. Do not depend on the broad domain crate if it pulls game semantics into this client; use a small transport-only module/package when needed.

On first connection backfill all available journal files, preserving file/session order. Durable checkpoints and server receipt identities survive routine restarts/testing so previously acknowledged content is not resent. Reconcile server receipts after recovery; only missing/new ranges require upload.

File watching is a latency optimization; periodic rescan ensures correctness. Capture only complete newline-terminated records from configured journal files. Handle rotation, truncation, sessions and concurrent writes without interpreting game event names. Status/NavRoute companion snapshots are deferred and require an explicit file-kind contract; never upload arbitrary files from the directory.

## Opaque journal transport contract

Transport envelope version 1 includes enrolled collector identity, stable stream/file identity, monotonically ordered transport sequence, batch ID and records containing byte offset, byte length, content digest and unchanged UTF-8 journal line encoded as a JSON string. Do not parse and reserialize the embedded game JSON: that could change unsigned numeric IDs or lose unknown fields. Local paths stay local. Stable file/offset/digest identity and sequence continuity survive restart.

Transport schema and game journal schema are independent. New game event types/fields pass through without collector changes; server parser/reducer versions evolve independently. Generic framing, authentication, OS integration and transport bugs can still require collector updates. Malformed complete lines are transportable raw input for server quarantine; partial lines wait locally. Enforce line, batch and spool byte caps without game-event-specific filtering. Oversized lines produce visible capture gaps/quarantine rather than silent truncation.

Full journal forwarding broadens the earlier event upload allowlist: raw lines may contain unrelated private fields. Raw payloads remain in the private ingestion/replay boundary, with no expiry initially, no public catalog promotion, no raw MCP/analytics views and no payload logging. Server-side allowlists control normalized projections, not what the collector forwards. Replay of unsupported events is possible only while raw data is retained.

## Durability and delivery

Persist raw journal record and transport identity in the local spool and advance read checkpoint atomically. Network acknowledgment is not permission to advance an unspooled file cursor. Retry stable batches/event IDs with backoff and jitter. Remove spool records only after durable server acknowledgment of accepted or duplicate events. Rejections enter a visible bounded dead-letter path; do not discard silently or retry forever.

A finite disk spool plus arbitrarily long offline time cannot guarantee unlimited capture. At high water stop capture/advance, preserve unacknowledged records, and report lag. Resume from journals after capacity returns; if source files disappeared, report a gap and require reconciliation. Do not promise lossless recovery after deleted source journals and exhausted disk.

Enrollment defines one active authoritative collector stream per commander initially. Reinstall/replacement requires explicit stream handover and server reconciliation against a new authoritative inventory snapshot; it must not reset sequences invisibly. Credential storage uses OS facilities; local pause stops upload and exposes pending data state.

The collector now supports a durable offline pause/resume under its state lock.
Paused startup exits before credential/source access or network use and retains
pending records, checkpoints and enrollment. Resume does not clear rejection
blocks or perform stream handover. See [collector recovery](../../docs/COLLECTOR-RECOVERY.md).

## Verification

Exercise preservation of unknown events, exact raw-line round trips including unsigned IDs, malformed complete lines, partial lines, missed watcher notifications, rotation/truncation, crash between spool/checkpoint/ack steps, duplicate delivery, multi-hour outage, full spool and credential rejection. Verify deployment on a machine with no database, dump files, archive indexes or server-side binaries. Check the collector dependency graph for importer/source/database dependencies. Measure collector CPU, memory and spool growth during active gameplay; the server’s 8–16 GB allowance is not a collector target. Measure connected delivery lag separately from source-event age. Server rejection reasons must be actionable without uploading private raw payloads to logs.
