# Context and body read schema 2

Context and body responses report `schema_version: 2`. Existing location,
body, scan, signal and transport fields remain available. Valid RFC 3339 source
times of at most 128 bytes retain their reported string; missing or invalid
times become null. `source_time_status` distinguishes `reported`, `unknown` and
`invalid`. Future source time remains reported but its age is unknown with
`future_timestamp`; it is not clamped to zero. Parser2/3 also validate the
original source clock before body display-text sanitization, so malformed raw
clocks cannot become valid by truncation/control stripping during replay.
Historical parser1 checkpoints cannot recover already discarded source text.

Location `observation` version **1** carries exact decimal-string sequence,
source time/age and original receipt time/age separately. The location structure
does not retain the original movement event kind, so that field stays null.
Location confidence describes the last confirmed observation and transport
prefix, not freshness or a selected destination. Staleness is unknown by default.
An explicit
[source-age policy](PRIVATE-FRESHNESS.md) can set per-observation flags without
using receipt age; missing policy or source time remains null.

## Original per-event body receipts

Body evidence uses `observation` version **1** as well. New reduction retains the
original durable `StoredRecord.received_at_unix` independently for system context,
current/last-scanned references, body names, scans and each signal report.
A later approach, name update, signal or movement cannot refresh an older scan's
receipt. Receipt time establishes when the server received that event, not when
the source observation happened. Invalid or missing source time remains unknown
even when its receipt is known. Future receipt time has unknown age with
`future_timestamp`; no future clock is clamped to a fresh age.

Checkpoints add an optional evidence `receipt` object:

```json
{"receipt":{"version":1,"received_at_unix":1793476800}}
```

Version1 requires a positive u64 receipt time. Zero/no supplied receipt remains
unknown. Unknown versions or malformed receipt objects refuse checkpoint
validation; existing body/cardinality and 1 MiB checkpoint bounds remain intact.
Old evidence omits the field and retains its exact encoding/checksum on a
read/decode/encode round trip. Direct pure-body callers without receipt metadata
continue producing that legacy encoding. New populated fields require the
current codec; an older binary that discards unknown fields is not a preserving
downgrade for this metadata.

The API exposes receipt data through the existing typed `observation`, omitting
the storage wrapper. MCP's explicit observation allowlist preserves known
receipt/age fields while rejecting unrelated nested fields. Neither read path
mutates checkpoints, scans raw files, or borrows a location receipt, request time
or source timestamp. Old SQL checkpoints remain unknown until an event updates
that evidence or an explicit retained-raw rebuild reconstructs it. Filesystem
startup replay uses original archived receipt clocks, never restart time.

This is a versioned optional metadata extension, without a new event-parser
version, SQL migration or change to source parsing, counts or public facts. No
live service or existing SQL generation is automatically rebuilt or activated.

## Scoped identities and unknowns

Body references and their dossiers add precision-safe, scoped identities:

```json
{"identity":{"version":1,"system_address":"18446744073709551615","body_id":"9007199254740993"}}
```

The old numeric `body_id` remains for compatibility only. Consumers should use
the canonical pair: game body IDs are scoped to the containing private system,
and values above 2^53 cannot be represented exactly by common JSON number
consumers. Missing scope yields a null identity. No public system/body UUID is
guessed. MCP derives this pair from the containing system and lossless body ID,
and does not trust an inconsistent supplied identity. It preserves false scan
flags versus unknown/null properties and filters unrelated nested fields.

The MCP adapter also validates source-time syntax when reading an older API. It
does not let malformed source text retain an asserted known source age, and
keeps valid legacy source strings unchanged. Event/SSE transport is unchanged.

## Verification

Focused tests cover independent system/name/scan/signal/reference receipt clocks,
unknown legacy and zero receipts, exact legacy encoding and new round trips,
unsupported versions at every retained evidence position, unchanged reads,
future clocks and no invented freshness. Actual filesystem and SQL API restart
proofs retain original per-event receipts and source sequence; SQL read/restart
keeps the durable checkpoint hash unchanged. The actual MCP subprocess retains
receipt evidence while invalid source freshness remains unknown and private
fixture fields are filtered. Optional source-age thresholds are now available through the explicit
[private read freshness policy](PRIVATE-FRESHNESS.md).

Integrated verification passed architecture checks, strict workspace Clippy and
247 ordinary tests (202 explicit acceptance cases remain ignored). All eight
owned SQL API process cases and the bounded parser-history backup/restore/rebind
regression passed. The copied-history SQL harness also passed all 33,369 records,
exact raw identities and full checkpoint parity through crash/restart. Its actual
durable checkpoint is 709,620 bytes under the existing 1 MiB cap; report schema2
separates that from the 709,368-byte receipt-free baseline. Private evidence:
`.eddington/results/body-receipt-fast-2026-10-31.log`,
`body-receipt-sql-process-2026-10-31.log`, `body-receipt-backup-2026-10-31.log`
and `journal-sql-body-receipts-v2-2026-10-31.json` in the same directory.
