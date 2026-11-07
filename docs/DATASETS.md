# Dataset inventory

Reviewed 2026-11-07 in the main checkout at `c98d854`. This is an inventory of
available artifacts and recorded processing, not a live database census. No SQL
load, upstream download, full checksum or full decompression was performed for
this review. Paths under `.edda` are ignored operational evidence and may not
exist in another clone. Do not commit their private contents.

## Available evidence

| Dataset | Local evidence | Recorded processing and limits |
| --- | --- | --- |
| Spansh full baseline, snapshot boundary 2026-10-30T06:39:56Z | `.edda/galaxy-sync/baseline-manifest.json`; artifact key `1823df20c7d5616d058651f75ddf2a75bf4569e38482d5d47fe70c3d28f64e28` under `artifacts/` | 118,495,356,573 compressed bytes. Matching scope-bound import checkpoint records 203,339,502 ordinals, 1,039,554 selected, 202,299,948 outside, zero deferred, `complete=true`. This is a full input traversal with box-selected retention, not a galaxy-wide stored index. |
| EDDN archive catch-up | `.edda/galaxy-sync/artifacts/*.manifest.json`, `*.complete.json`, `imports/*.json` | 29 archive manifests, bzip2, with declared daily intervals spanning October 30–November 1. Across full plus archive checkpoints: 29 complete and one incomplete. The incomplete archive checkpoint records 3,837 ordinals, 2,854 selected and 983 deferred. Intervals/counts do not establish gapless source coverage or unique systems. |
| Live EDDN capture | `.edda/galaxy-sync/queue.sqlite`, `ack.json`, `worker-state.json`, `capture-events.jsonl` | SQLite WAL spool is implemented in this checkout. Capture is separate from scoped projection. A retained queue/lock/PID does not establish a running healthy listener; inspect bounded status when requested. PUB/SUB cannot prove lossless receipt. |
| Early Spansh parser sample | `.edda/sources/sample-manifest.json`, `spansh-prefix-sample.json`, `spansh-prefix-sample.json.gz` | Manifest dated October 25 records 256 derived complete systems from an 8 MiB incomplete compressed prefix. Derived gzip is separately complete. Arbitrary source prefix, not a regional sample or geographic coverage proof. |
| EDSM paired point sample | Same sample manifest; `edsm-center-system.json`, `edsm-center-bodies.json` | One system, 12 G. Canis Minoris. Public-system and body wrappers are paired; surrounding body coverage remains unhydrated. |
| HIP 76875 prepared regional evidence | `.edda/regions/hip76875-identity-single-v2/region-manifest.json`; `.edda/extracts/`; [catalog sample](CATALOG-SAMPLE.md) | README records 45 public bodies loaded by operator preparation. Inspect actual extract manifest, revision, digest and retained coverage for current use; a requested 150 ly radius does not certify complete 150 ly coverage. |
| Copied private journals | `.edda/journals/`, aggregate results under `.edda/results/`; [event support](JOURNAL-EVENT-SUPPORT.md), [SQL replay](JOURNAL-SQL-REPLAY.md) | 36 local journal files; prior acceptance records 33,369 complete records. Parser recognition, inventory agreement and live transport continuity are separate. No raw contents were reviewed here. |
| Companion files and private market history | `.edda/server/companion/`, `market-history/`; [companion contract](COMPANION-FILES.md) | 22 immutable market-history files present at review. This is not 22 unique stations. Latest companion state and history are separate; use snapshot source time, stable market ID and digest. Contents remain private. |
| Tiered V1 regional scans/fixtures | Separate `tiered-galaxy-v1-integrate` checkout and its evidence register | Conversation reports a completed earlier scan of 203.3 million input records and about 43.0 million region-18 records, not distinct IDs or committed tiered rows. A new three-scenario estimator was reported started on November 7; no final result was verified here. |

## Full-source identity and accounting

At review, `.edda/sources/galaxy-20261030.json.gz.part` has the same device/inode
as `.edda/galaxy-sync/artifacts/1823df20c7d5616d058651f75ddf2a75bf4569e38482d5d47fe70c3d28f64e28.artifact`,
two hardlinks and the pinned size. Count this source allocation once. The suffix
alone is not evidence of incomplete download. The manifest SHA-256 field is null;
the artifact key and opaque completion-receipt string must not be presented as a
freshly verified content digest. Earlier conversation evidence reports gzip EOF
verification; this inventory did not rerun it.

The full-source manifest's epoch `coverage_start` is a declaration, not evidence
that every game observation since 1970 exists. `coverage.json` is a persisted
snapshot boundary, not live synchronization proof. Full traversal means every
input ordinal was processed according to that checkpoint's scope. It does not
prove address uniqueness, complete game knowledge, or current stock.

## Processing paths and refresh

The [data-model guide](DATA-MODEL.md) separates the prepared material catalog,
retained galaxy store and private commander pipeline. Tiered V1 is a separate
branch, with no verified live cutover here; its target scope is dump-wide index
plus region-18 details. Do not reinterpret current box-scoped checkpoints as V1
progress or load region-18 data based on this inventory.

To refresh, inspect bounded manifests/receipts and relevant file metadata first;
then, if needed, use restricted bounded reads for actual loaded/queryable state.
Record source, revision, scope, record versus unique counts, observed time,
verification date and missing evidence. Do not sum overlapping archive records.
Inspect completed scan reports and any active scan before scheduling expensive
measurement. Keep exact payload sizes distinct from projected database costs.
The overall design ceiling is 236,990,713,146 bytes, separate from currently free
disk space. It includes source, database/indexes, staging/WAL and recovery overhead;
small successful fixtures do not prove the full design fits.
