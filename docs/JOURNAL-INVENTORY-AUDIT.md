# Read-only inventory reconciliation

`edda-journal-audit` streams a directory of copied `Journal.*.log` files in
filename order and applies parser3 material rules. Immediately before each
`Materials` event replaces the inventory, it compares the previously calculated
counts with the new snapshot. No SQL connection, network request, archive write,
checkpoint mutation or service activation occurs.

```sh
cargo build --offline -p edda-ingest-api --bin edda-journal-audit
# Use the debug directory reported by cargo metadata's target_directory.
/absolute/cargo/target/debug/edda-journal-audit \
  --journal-dir .edda/journals \
  > .edda/results/inventory-reconciliation.json
```

Keep reports private: mismatch samples contain engineering material names and
counts. The output contains no raw journal payloads, file paths or commander
names. It identifies samples by the complete-record sequence within the supplied
sorted files, not by an enrollment's transport sequence.

Each present category gets one result:

- `matched`: a previously complete category agrees with the reported snapshot.
- `mismatched`: a previously complete category differs; samples show calculated
  and reported counts before the snapshot replaces them.
- `unverifiable`: there is no complete prior category, including the first
  snapshot or history following an unknown/malformed event.
- `invalid_snapshot`: the present category is malformed, oversized, or contains
  duplicate case-insensitive material names.

Absent categories are not empty inventories. Within a valid complete category,
an absent material entry means zero; explicit zero and omission compare equal.
Comparison never promotes completeness or changes reduction. A normal successful
exit means the audit completed, not that every comparison matched. Review
`snapshot_categories`, `warnings`, `unknown_events` and `malformed_events`.

Defaults are 100,000 complete records, 64 MiB source bytes and 20 mismatch samples;
`--max-records`, `--max-source-bytes` and `--max-samples` select explicit finite
bounds. The command also enforces 4,096 regular journal files, the transport's
record-size limit and a 1 MiB material projection envelope. Each sample retains
at most 20 differing materials; `different_materials` records its full count.
`mismatch_samples_omitted` reports category samples excluded by the sample cap.
`--max-samples 0` produces only aggregates. Exceeding a source/state limit fails
without printing a successful partial report. Incomplete final lines are ignored
and their byte count is reported. Complete malformed JSON remains counted as a
malformed record. Unrelated exploration/body dossiers are not retained.

## Copied-history result — 2026-10-31

The 36 copied journals / 33,369 complete records produced 129 category comparisons:
**117 matched, nine mismatched and three were unverifiable** (the initial
categories). There were no malformed or unsupported events and no reducer
warnings. All nine differences occurred across five snapshots immediately after
`Commander` session-start records, including session restarts within one file.
That locates the discrepancies but does not establish their cause. Missing
sessions, activity outside the supplied files, unreported game changes and
incomplete event interpretation remain possible explanations.

The nine mismatches are separate from the previous lossless transport acceptance
and final snapshot-derived completeness. A reducer recognizing every observed
event does not independently establish agreement with subsequent game snapshots.
The new command makes that distinction visible without changing saved parser3
semantics. Detailed evidence remains in
`.edda/results/journal-inventory-reconciliation-2026-10-31.json`.

Tests cover material costs followed by an independently specified snapshot,
count drift before replacement, omitted zeros, malformed/duplicate snapshots,
unknown/malformed history, CRLF, incomplete tails, sample caps, source/record
limits and unchanged source bytes.

Final verification passed architecture dependency checks, strict workspace Clippy
and **235 ordinary tests**. Thirteen selected PostgreSQL/HTTP acceptance cases
also passed for the SQL upgrade, including crash recovery and backup/restore.
The 201 ignored tests in the ordinary lane are explicit acceptance suites, not
additional passing tests. Fast-lane evidence:
`.edda/results/parser3-reconciliation-fast.log`.
