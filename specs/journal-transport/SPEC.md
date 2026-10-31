# Journal transport contract

Status: prototype v1, implemented in `crates/edda-journal-protocol`. This transport-only crate is shared by collector and ingestion server. It has no game parser, database or dump dependencies.

## Envelope and raw records

`POST /v1/collector/events` accepts JSON containing `schema_version`, enrolled `collector_id`, stable `stream_id`, `batch_id`, and `records`. Each record contains `sequence` (starting at 1 across the stream), opaque `file_id`, original `byte_offset`, `raw_line`, and `event_id`.

`raw_line` is a JSON string containing the exact UTF-8 source line, including its terminating LF and any CR. No collector parsing/re-encoding of game JSON occurs. The event digest is SHA-256 over big-endian u64 file-ID byte length, file-ID bytes, big-endian u64 byte offset, and exact raw-line bytes. File identities remain opaque and stable over restarts; absolute paths are not transmitted. A transport sequence refers to one immutable record. Reuse with different content is a conflict.

The transport schema version is independent of game schema/parser versions. Future game events are transportable without changing the collector. Malformed complete lines are durably receivable and quarantined by the server. Partial lines remain local until completed. Unsupported inventory-affecting semantics cannot be claimed as exact inventory.

Limits: at most 256 records/batch, at most 1 MiB per raw line, and at most 4 MiB serialized request body. These are prototype defaults, not game-format guarantees. JSON escaping counts against serialized body bytes. Capture/spool capacity is separately bounded.

## Receipt and recovery

A receipt contains `schema_version`, `batch_id`, `accepted`, `duplicates`, `rejected` (event ID and reason), `received_through` and `processed_through`. Acceptance follows durable raw persistence. `received_through` is the contiguous durable sequence; `processed_through` is the contiguous sequence examined by the parser, not a claim that every event was understood. Private projection completeness/dispositions are separate.

The collector removes only records explicitly acknowledged as accepted/duplicate by the matching receipt. A missing/invalid receipt leaves the spool untouched. Retry preserves record identities and sequences. A server restart reconstructs receipt/dedup state from retained raw storage. Rebuilding a private projection does not require resetting collector checkpoints or resending journals.

The bounded rejection path now persists one report alongside retained pending
records, blocks restart from silently retrying and provides offline Rust status/
exact-report retry. Unknown reason text is withheld. Transient delivery uses
capped exponential jitter. See [recovery evidence](../../docs/COLLECTOR-RECOVERY.md);
Bounded actual-process proofs now cover full-spool backpressure, outage/kill/
restart, captured delivery with a missing source, restored-tail continuation
and durable count-only missing-checkpoint observations (including a retained
historical caveat after reappearance). A validated matching no-progress
receipt retries with bounded jitter in continuous mode and fails `--once` with
unchanged retained data. Zero pending records does not certify complete source
history. Windows power-loss, explicit loss reconciliation and multi-hour
outage acceptance remain separate.

## Enrollment and network

Initially configure one collector ID and bearer credential on both ends. The server binds loopback by default; an explicit LAN bind makes it reachable from the Windows PC. HTTPS is the normal transport. The local development prototype may use HTTP only through an explicit collector opt-in, on a trusted LAN; use TLS for confidentiality when required. LAN membership alone is not authorization.

The transport does not carry arbitrary tenant selection or grant public catalog mutation. Stable collector state is not interchangeable with a different server's retained store; loss of server storage requires explicit recovery/backfill rather than silently assuming local acknowledgments still exist.

## Integration milestone

Implement collector and server independently against this crate, then verify the real binaries together using synthetic journals. Prove unknown-field preservation, unsigned IDs, durable restart, no repeat upload on ordinary collector restart, partial-line handling, authoritative position versus jump target, inventory snapshot/delta and authentication rejection. Windows execution is a separate validation step when only a macOS development host is available.

The isolated SQL history suite now includes an actual thin-collector process
variant with a newly initialized stream bound before API startup. It verifies
opaque source fidelity, ordered parser parity and unchanged acknowledged state
through collector/API restart. Copied history requires an explicit source path;
the ordinary process lane remains synthetic. See [history acceptance](../../docs/JOURNAL-SQL-REPLAY.md).

Only after real commander position is received should the next slice select a 150 ly sample from a public dump. Do not acquire a full dump or settle geographic repacking as part of transport validation.
