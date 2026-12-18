# Build and publish height-aware Explorer generations

Proposed change, dependent on the [height format](EXPLORER-HEIGHT-FORMAT.md).
Existing generations cannot recover measured height bands from their
aggregate moments. The [source scan](../../edda-galaxy-sync/src/explorer_scan.sql)
already reads Y from `galaxy.system`. The
[generation and tile tables](../../migrations/0085_galaxy_operations.sql)
already store a format number and compressed binary payloads. Start with
those columns and leave the migration that creates them unchanged.

## Approach

Add an opt-in format to the [resumable builder](../../edda-galaxy-sync/src/explorer_tiles.rs).
Accumulate bands after address deduplication and before any leaf truncation.
Carry counts through both partition subtrees and the level-5 scratch
summaries used for the upper levels. Version the checkpoint and summary
encoding together. Check the requested format and band definition against
the checkpoint and database generation on resume.

Keep the candidate in `building` while validating totals, payload bounds and
the matching coverage snapshot. Publish in one transaction. The current
[manifest query](../../apps/edda-ui/src/explorer.ts) picks the newest ready
generation, so require the [compatible reader](EXPLORER-HEIGHT-VIEW.md)
before making a new format visible. Protect the previous compatible
generation from pruning while it serves older clients or rollback.

## Acceptance

- Extend the [builder tests](../../edda-galaxy-sync/src/explorer_tiles_tests.rs)
  with synthetic systems across partition boundaries, duplicate addresses,
  missing coordinates, unknown ages and a truncated leaf. Compare the
  decoded counts at every level with independent bins of the retained rows.
- In a disposable PostgreSQL fixture, interrupt and resume each phase.
  Mismatched checkpoints fail without modifying the ready generation.
  A failed publish exposes neither partial tiles nor a mismatched snapshot.
  A successful publish preserves old generation URLs.
- Extend the existing estimate mode to report scratch, peak memory,
  compressed payload, database growth and space for overlapping generations.
  Include WAL and free-space reserves in the operator budget. Verify the
  estimate against a complete synthetic build and test low-space failure.
- Document a bounded build command, validation queries, publication step
  and rollback to the previous compatible manifest and matching snapshot.
  Exercise rollback without deleting or rewriting immutable tile payloads.

Any live build, publication or pruning needs a separate operator decision
with the exact scope, measured budget, commands and recovery procedure.
