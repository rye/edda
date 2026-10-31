# Construction-depot status queries

`ColonisationConstructionDepot` is a full requirements observation keyed by
`MarketID`. Each resource reports `RequiredAmount`, `ProvidedAmount`, and optional
`Payment`. Edda computes remaining units as `max(required - provided, 0)` and
retains the original required/provided values. The progress fraction and
completion/failure flags come from the report; absent fields stay unknown.
`ColonisationContribution` is separate evidence that a delivery occurred. It
does not subtract inventory from a full report a second time. If it follows the
latest report, `awaiting_report_after_contribution` remains true until another
full requirements report arrives.

The immutable journal archive already preserves these events. The query API now
uses a **derived in-memory materialized view**, rebuilt once during startup and
updated from the verified contiguous processed prefix. Queries perform no raw
file scan. This avoids additional database migrations, durable-cache recovery
or changes to commander checkpoint encoding/parser activation.

Latest lookup uses a market-ID index. History uses sequence-ordered indexes;
as-of source-time lookup uses a separate ordered timestamp/sequence index, so
source timestamps need not increase with transport sequence. Repeated unchanged
reports share one requirement-state allocation while retaining their individual
source timestamp, receipt time, sequence and event digest. `status_changes`
counts the initial state and changes to the full interpreted report, including
progress, flags, payment and resources. `changes_only` history omits repeated
unchanged reports.

The view is bounded to 128 sites, 16,384 historical observations and a conservative
32 MiB accounting budget, with at most 128 resources per report. Old history can
leave the cache; latest status is preserved separately for each retained site.
Oldest sites can leave at the site limit. `history_truncated`, earliest retained
sequence and observation counters expose these limits. Full raw history remains
in the archive and is not deleted. These bounds are cache coverage, not a claim
that every past observation is queryable indefinitely. Malformed full reports
increment `invalid_reports`; a retained site's `newer_invalid_report` identifies
an invalid report newer than its last valid state. Invalid/missing clocks are
unknown and cannot satisfy source-time lookups.

Both filesystem and SQL authorities support the view. Filesystem mode builds it
in the existing ordered replay pass over both legacy records and retained batches.
SQL mode reads bounded pages through `OnlineArchive::read_processed_records`,
checking active authority/profile/generation, the processed fence, immutable
artifact checksums and individual record metadata. Cache reconciliation also
repairs a range committed before a prior tick returned an error. Pending receipts
and records behind a sequence gap do not become current requirements. During
cache lag/unavailability, reads return 503 instead of presenting an older cache
as current. A scope change or backward processed fence requires restart/rebuild.

The cache has no disk namespace and is not part of a backup payload. Restore,
rebind and API restart rebuild it from the restored canonical processed history.
No public construction-site catalog or shared market promotion is performed.

## HTTP queries

The existing private reader credential authorizes:

```text
GET /v1/commander/construction?market_id=123456
GET /v1/commander/construction?market_id=123456&commodity=structuralregulators
GET /v1/commander/construction?market_id=123456&remaining_only=true
GET /v1/commander/construction?market_id=123456&view=history&changes_only=true
GET /v1/commander/construction?market_id=123456&at_time=2026-10-31T22%3A46%3A30Z
GET /v1/commander/construction?view=sites
```

Collector/interest credentials cannot read these views. Select one explicit
decimal-string `market_id` or exact station label `station_name`. Ambiguous names
return alternatives. With neither selector, only a depot matching the explicitly
docked market is eligible; the API never guesses the most recently scanned site
or the current UI destination. Site labels come from matching-market docking
evidence, with their own source observation. A depot report alone supplies no
station/system label.

`view=latest` returns all bounded requirements, optionally filtered by canonical
commodity name/display name or positive remaining amounts. `view=history` returns
newest sequences first, defaults to 25 reports and accepts `limit` 1–100. A
`next_before_sequence` cursor pages older observations without shifting when new
reports arrive. History includes requirement rows only when a commodity filter
is specified, keeping broad history pages small. `view=sites` lists all retained
sites (at most 128).

`at_sequence` selects the last retained report at or before that transport
sequence; `at_time` selects the last retained report at or before that RFC3339
source time. They are mutually exclusive and apply to latest view. Evidence
distinguishes the selected historical report from the site's latest observation.
No result at a boundary is explicitly reported; it does not prove absence from
uncached raw history. Transport IDs/sequences are decimal strings.

## Rust CLI and MCP

From the repository root, using the local development API:

```sh
cargo run -p edda-ingest-api --bin edda-admin -- read-construction \
  --market-id 123456 --commodity structuralregulators --allow-insecure-http

cargo run -p edda-ingest-api --bin edda-admin -- read-construction \
  --market-id 123456 --view history --changes-only --allow-insecure-http
```

The CLI defaults to `http://127.0.0.1:8733` and `.edda/reader.token`; `--server`
and `--token-file` override these paths. Explicit HTTP opt-in is required. Its
other query flags mirror the API (`--at-time`, `--at-sequence`, `--before-sequence`,
`--station-name`, `--remaining-only`, `--limit`).

The read-only MCP tool `get_construction_depot` exposes the same fields:

```json
{"market_id":"123456","commodity":"structuralregulators","at_time":"2026-10-31T22:46:30Z"}
```

## Verification

```sh
cargo test -p edda-ingest-api --lib construction
cargo test -p edda-ingest-api --test sql_process construction_cache -- --ignored --test-threads=1
cargo test -p edda-mcp-server --test bridge_protocol
```

The proofs cover unchanged periodic reports, a 535-unit delivery, independent
contribution evidence, source-time and sequence lookup, stable history cursors,
invalid/unknown data, bounded history, filesystem gap/restart rebuilding, actual
SQL/HTTP/CLI crash recovery and MCP argument/result preservation. Queries remain
available from the in-memory view after fixture raw files are made unavailable.
