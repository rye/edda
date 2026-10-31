# Optional commander SQL authority acceptance

This is an opt-in, isolated acceptance proof for migration 27 and the API's
`--commander-sql-config` path. It does not activate SQL authority for an existing
installation. It starts an owned PostgreSQL cluster and API process, creates
three distinct restricted SQL LOGINs and synthetic HTTP credentials, and removes
the owned fixture on exit. No live journal, credentials, provider or Edda service
is read or changed. Tests are Unix-only and ignored during ordinary test runs.

```sh
cargo test -p edda-runtime --test commander_online_review -- --ignored
cargo test -p edda-ingest-api --test sql_process -- --ignored
```

## HTTP process contract

`apps/edda-ingest-api/tests/sql_process.rs` verifies:

| Case | Observed boundary |
| --- | --- |
| `sql_http_receipts_audiences_and_restart_keep_raw_and_live_boundaries` | Collector, private reader and minimum-interest HTTP bearers have separate audiences; real writer, reader and interest SQL logins back those routes. Sparse sequences 1/3 acknowledge through 1 while reduction lags; sequence 2 closes the gap. Duplicate and conflicting records do not duplicate raw facts. Private SSE retains an authorized raw chat payload; minimum interest and diagnostics exclude it. Original source time stays separate from receipt time. Startup catches up historical durable raw silently, then emits a new live event. |
| `sql_http_cancelled_work_retains_capacity_and_separate_pools_recover` | Two complete abandoned HTTP uploads retain the two upload slots while the actual writer is blocked on its SQL fence; a third receives 429 and liveness responds. The abandoned uploads subsequently persist. Two abandoned reader queries retain both slots past the two-second response timeout; a third receives 503 while minimum interest remains available. Disabling only the owned writer LOGIN and terminating its session makes readiness fail while liveness and reader/interest sessions remain available; restoring LOGIN reconnects and accepts another record. |
| `sql_http_startup_refuses_swapped_sql_audiences_without_raw_mutation` | Distinct but incorrectly assigned reader/interest SQL logins fail startup before listening, rewriting the authority marker or adding raw files/facts. |
| `sql_http_oversized_private_frame_reports_lag_without_losing_raw_receipt` | A raw record below its 1 MiB input limit is durably acknowledged and reduced, while its larger SSE envelope exceeds the frame budget and yields an explicit lag notice. A duplicate receipt confirms durable retention; a following small event reaches the same subscription. |

The cancellation fixture deliberately delays its private-reader view by four
seconds for that generated LOGIN only. It restores the exact view definition
afterward. This is a capacity/lifetime proof, not a latency benchmark. The lag
case uses the deterministic frame-size boundary; it does not claim to simulate
every kernel-buffer or slow-network queue overflow.

## Independent receipt authority review

`crates/edda-runtime/tests/commander_online_review.rs` uses actual restricted
writer sessions and verifies exact committed-retry metadata, refusal of offline
generation activation after online binding, sparse extents across unsigned
sequence boundaries, metadata-only durable intents and validation rollback,
capacity refusal retaining prior raw input, and old-profile upgrade refusal
without silently repairing either direct or PUBLIC grants.

The PUBLIC-grant upgrade case failed against the initial implementation: an
existing PUBLIC column grant was silently revoked before the upgrade audit.
The owning migration code now audits the existing boundary before migration;
the regression passes. Exact committed-retry and activation checks were found
by source review and fixed before their new tests ran, so these are passing
regressions rather than recorded pre-fix runtime failures.

The owner separately tests crash exits at durable receipt stages, unfinished
scratch retention, physical root/lock identity and writer-session takeover
fences in `crates/edda-runtime/tests/commander_online.rs`. This document does not
extend those checks into Windows, power-loss/filesystem durability, an automatic
live authority handover, a cross-host rebind, or automatic speech delivery.
