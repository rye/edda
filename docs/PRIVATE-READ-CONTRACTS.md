# Context and body read schema 2

The actual API regression accepted a synthetic Location, Scan and ApproachBody
whose `timestamp` was `invalid-source-time`, then exposed that string through
`observed_at` as though it were an observation timestamp. The additive read
projection corrects that without modifying raw bytes or saved checkpoints.

Context and body responses now report `schema_version: 2`. Existing location,
body, scan, signal and transport fields remain available. Valid RFC 3339 source
times of at most 128 bytes retain their exact reported string; missing or invalid
times become null. `source_time_status` distinguishes `reported`, `unknown` and
`invalid`. A future source time remains reported but its age is unknown with
`future_timestamp`; it is not clamped to zero.

Location `observation` version **1** carries exact decimal-string sequence,
source time/age and original receipt time/age separately. The location structure
does not retain the original movement event kind, so that field stays null.
Location confidence describes the last confirmed observation and transport
prefix, not freshness or a selected destination. No stale policy is configured:
`stale` and `freshness_policy` remain null.

Body evidence also has an `observation` version **1**. Its per-event receipt time
is not retained in the current body checkpoint, so receipt and receipt age stay
explicitly unknown. Reads neither scan raw files nor substitute a location
receipt, request time or source timestamp. Per-body receipt persistence remains
a separate versioned implementation requirement.

Body references and their dossiers add precision-safe, scoped identities:

```json
{"identity":{"version":1,"system_address":"18446744073709551615","body_id":"9007199254740993"}}
```

The old numeric `body_id` remains for compatibility only. Consumers should use
the canonical `identity` pair: game body IDs are scoped to the containing private
system, and values above 2^53 cannot be represented exactly by common JSON number
consumers. Missing scope yields a null identity. No public system/body UUID is
guessed. MCP derives this pair from the containing system and lossless body ID,
and does not trust an inconsistent supplied identity. It preserves false scan
flags versus unknown/null properties and filters unrelated nested fields.

The MCP adapter also validates source-time syntax when reading an older API. It
does not let a malformed source string retain an asserted known source age, and
keeps valid legacy source strings unchanged. Canonical identity and safe time
fields are additive; caller-initiated event/SSE transport stays unchanged.

There is an existing parser limitation: the body reducer's generic text sanitizer
can strip control characters or truncate a timestamp before this read layer sees
it. For example, a raw valid timestamp followed by a NUL can already look valid
in a historical body checkpoint. Read-time validation cannot recover that lost
information. Correcting that requires a separately versioned body-evidence
parser/replay change; this read-only slice does not claim to solve it. The current
corrected-parser work for malformed material categories is separate.

Focused synthetic acceptance covers the actual filesystem API and MCP subprocess,
invalid/missing/overlong/control-bearing/future source times, separate location
receipt age, negative galactic coordinates, scoped IDs beyond 2^53, unknown body
receipt, false versus unknown scan flags and an isolated SQL checkpoint/restart
that leaves the source checkpoint hash unchanged. No new SQL grants, reducer
version, database migration, replay, public catalog write or service activation
is part of this change.
