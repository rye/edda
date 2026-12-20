# Read-only inventory reconciliation

`edd-journal-audit` streams a directory of copied `Journal.*.log` files in
filename order and applies parser3 material rules. Immediately before each
`Materials` event replaces the inventory, it compares the previously calculated
counts with the new snapshot. No SQL connection, network request, archive write,
checkpoint mutation or service activation occurs.

```sh
cargo build --offline -p edd-ingest-api --bin edd-journal-audit
# Use the debug directory reported by cargo metadata's target_directory.
/absolute/cargo/target/debug/edd-journal-audit \
  --journal-dir .eddington/journals \
  > .eddington/results/inventory-reconciliation.json
```

Keep reports private: mismatch samples contain engineering material names and
counts. The output contains no raw journal payloads, file paths or commander
names. Report schema 2 adds bounded interval diagnostics; parser semantics stay
at version 3. It identifies samples by the complete-record sequence within the supplied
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
`.eddington/results/journal-inventory-reconciliation-2026-10-31.json`.

Tests cover material costs followed by an independently specified snapshot,
count drift before replacement, omitted zeros, malformed/duplicate snapshots,
unknown/malformed history, CRLF, incomplete tails, sample caps, source/record
limits and unchanged source bytes.

Final verification passed architecture dependency checks, strict workspace Clippy
and **235 ordinary tests**. Thirteen selected PostgreSQL/HTTP acceptance cases
also passed for the SQL upgrade, including crash recovery and backup/restore.
The 201 ignored tests in the ordinary lane are explicit acceptance suites, not
additional passing tests. Fast-lane evidence:
`.eddington/results/parser3-reconciliation-fast.log`.

## Reproducible interval diagnostics (report schema 2)

`snapshot_categories_by_session_boundary` groups all category results by whether
a `Commander` record occurred after that category's previous supplied snapshot,
or whether no prior snapshot exists. This is an observed boundary, not proof of
a missing session or a trustworthy game-server baseline. It does not use source
timestamps to reorder records or infer sessions from filenames.

Each retained mismatch sample adds an `interval`: the prior category snapshot
sequence, latest observed Commander sequence, whether a session start and file
change occurred since that snapshot, interpreted material-event counts, and the
last category evidence's sequence/event kind before replacement. A file change
compares sorted input file positions without exposing filenames. Session
restarts inside one file remain visible. Category baselines advance only when
that category is present, including invalid snapshots; these sequence markers
do not confer completeness. Missing session evidence remains null.

Material-event counts use reducer category evidence and fixed enum names, once
per record/category (a trade can affect two categories). They exclude snapshots,
neutral events and transactions that emitted no category evidence. They are
interpretation counts, not independent validation that every delta succeeded.
There are only three category baselines and at most seven enum counter keys per
category; raw records and unbounded event names are never retained. Aggregate
boundary counts remain available with `--max-samples 0`.

Re-running all 33,369 copied records with schema 2 preserved the original 117
matches, nine mismatches and three initial unverifiable categories. All 126
comparable categories followed an observed session start, **including every
match**. Session boundaries alone therefore do not distinguish the mismatches.
Two mismatched categories had no intervening interpreted material transactions;
the remaining seven had bounded counts of collection, synthesis, engineering or
trade events. These diagnostics narrow investigation without establishing a
cause or changing any parser, archive or checkpoint. Private evidence:
`.eddington/results/journal-inventory-intervals-2026-10-31.json`.

Four CLI regression tests and scoped strict Clippy passed. The interval proof
covers same-file restarts, cross-file transitions, per-category baselines,
transaction counter resets, sample-independent aggregates and omission of
commander names and paths.
