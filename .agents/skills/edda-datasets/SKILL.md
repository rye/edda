---
name: edda-datasets
description: Inventory Edda dumps, prepared extracts, import receipts and data coverage, or prepare storage estimates and import plans. Use for availability and capacity questions without automatically loading or rescanning sources.
---

# Inventory datasets and estimate processing

Read `docs/DATASETS.md` and `docs/AGENT-CONTEXT.md` from the repository root. Their
counts are dated evidence. Locate relevant manifests/checkpoints before opening
payloads. Inspect bounded metadata, not all of `.edda` or credential files.

Distinguish downloaded, integrity-verified, scanned, selected, committed, indexed
and queryable. Checkpoint ordinals count records, not necessarily unique systems.
Do not sum overlapping snapshots or revisions into unique-system totals. A scope
hash binds selection; keep its private commander-derived center out of tracked docs.

Compare source pin, file size, completion receipt and recorded EOF verification.
A `.part` suffix may be a complete hardlink; `.gz` does not prove a complete gzip
stream. Do not relabel an opaque completion receipt as file SHA-256. Hashing or
decompressing the 118 GB source is expensive: reuse evidence and say what was not
reverified. Inspect device/inode/link counts before accounting for copies; never
modify a hardlinked artifact.

When refreshing the inventory, record date, checkout, artifact/revision, scope,
evidence location, verification status and uncertainty. Keep raw inputs/private
operational metadata ignored.

For estimates, name requested scenarios first: region-only index, dump-wide index
and regional full details differ. Reuse completed Rust scan reports before
launching another long pass. Check for an active scan and avoid duplicates. A
partial progress file is not a completed estimate.

Separate measurements from projections. String/raw JSON bytes do not upper-bound
PostgreSQL storage. Account for heap, TOAST, indexes, provenance, membership,
markets, WAL, staging, migration overlap, backups and free margin per volume.
Include large/refused records; biased prefix or size-capped samples cannot prove
whole-dataset fit. Do not extrapolate an experimental layout's percentage saving
into a full-capacity claim.

Before a substantial live load, make the command, input pin, scope, estimated and
peak bytes, ceiling and recovery path reviewable. Follow session authorization
and `AGENTS.md`; inventory does not authorize a load, replacement server or source
retirement.

Relevant code: `apps/edda-galaxy-sync/src/{parser,chunks,checkpoint,download,budget,
spool}.rs`. `crates/edda-galaxy/examples/measure-sample.rs` uses a disposable
PostgreSQL fixture; it is not a pure in-memory counter. Read `docs/GALAXY-SYNC.md`
for the operation and `docs/PREPARED-SOURCE-FORMAT.md` for prepared identities.
