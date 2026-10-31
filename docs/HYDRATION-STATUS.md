# Authenticated hydration receipt status

`get_cache_coverage` still reads retained public source/tier coverage for one
explicit system. An optional `demand_id` from a search receipt additionally reads
that authenticated principal's demand progress through the independently
configured controller credential:

```json
{
  "system_address": "1419260217731",
  "demand_id": "THE-UUID-RETURNED-IN-YOUR-SEARCH-RECEIPT"
}
```

Replace the placeholder with the actual 36-character receipt UUID. Omitting it
performs only the existing public lookup. Supplying it never submits, renews,
reprioritizes or adopts work. The optional `demand_status` describes the entire
receipt, which can span several systems; it cannot upgrade the requested
system's retained coverage. `processed` work is not proof of current retained
detail, source freshness or geographic completeness.

## Scope and response

The controller provides `GET /internal/v1/hydration-demands/{demand_id}` with the
same independent demand bearer. Server configuration maps that credential to
principal and configured commander; neither is a caller argument. Unknown query
fields are refused. Another principal's UUID and a missing UUID return the same
`not_found` payload, without receipt-specific existence metadata.
Missing/wrong authentication returns 401.
Malformed UUID input returns 400; the MCP tool rejects it before lookup.

An `available` response contains the receipt UUID, effective `active`/`expired`
state, last controller-computed phase and its `checked_at`, canonical UTC
`expires_at`/`snapshot_at`, admitted-system count and aggregate counts of distinct
linked jobs. Job states are queued, waiting for source, leased, retry wait,
complete or failed. At most 64 jobs/systems and six count keys are accepted.
It omits centers, principal/commander names, requests/fingerprints, policy blobs,
job/source identifiers, paths and raw data. The bounded SQL read uses one
repeatable-read, read-only snapshot and the ingestion owner's narrow work-state
port. The last persisted phase and current job counts are deliberately separate.

Status does not expire persisted demand rows, consume/refill rate budget,
refresh interest/protection, measure resources or repair state. Effective expiry
is reported from the clock without a write. It remains readable while physical
resource admission is stale/degraded. Database loss, pool pressure, invalid
response/schema, auth failure and controller outage yield `unavailable`.

The SQL-free Rust client rejects unknown fields, invalid states/counts/times,
metadata attached to absent receipts and a returned UUID that differs from the
requested receipt. Responses are capped at 16 KiB and requests have no retries
or redirects. Protected transport policy is the same as demand submission.

## Deadline and acceptance

MCP keeps the existing nine-second coverage sub-budget and adds at most one
second for status, inside a ten-second ordinary deadline. Its semaphore covers
the full operation; cancellation drops the outstanding read. A status failure
preserves the already obtained public coverage. SQL permissions are unchanged:
MCP remains a public SELECT-only reader and never reads private cache tables.
The controller uses its existing private service capability. No live endpoint,
credential, grant or process was changed for this increment.

```sh
cargo test -p edda-cache --test demand_status -- --include-ignored
cargo test -p edda-mcp-server --test hydration -- --include-ignored
```

Disposable SQL/HTTP tests verify scope isolation, unknown/malformed IDs, query
injection refusal, unavailable auth, source-waiting aggregate jobs and logical
expiry without mutation during resource degradation. Actual MCP tests use a
restricted controller/reader and verify status, wrong credentials, outage and
a held HTTP response preserving coverage without retry or new intent.
