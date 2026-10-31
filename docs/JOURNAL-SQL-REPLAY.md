# Isolated SQL/HTTP journal-history replay

The SQL API process suite includes a bounded history harness that verifies the
optional SQL authority with actual HTTP and owned API/PostgreSQL processes.
It never connects to the host database or changes live collector enrollment.
The default input is 1,033 synthetic complete records across two files, including
CRLF, unsigned system/body IDs, scan/signal evidence, consumption/rewards,
malformed and future events, an authoritative recovery snapshot and a partial
tail. Its independent material expectation is 1,978 iron units.

```sh
cargo test --offline -p edda-ingest-api --test sql_process \
  history_replay::bounded_history_replay_preserves_raw_and_full_checkpoint_through_crash \
  -- --ignored --exact --nocapture
```

Copied private journals are selected only by an explicit absolute path. Cargo
runs tests in the package directory, so relative environment paths are refused.
The optional report path must also be absolute; it is created exclusively with
Unix 0600 permissions and never overwrites an existing report.

```sh
EDDA_SQL_REPLAY_JOURNAL_DIR=/absolute/copied-journals \
EDDA_SQL_REPLAY_REPORT=/absolute/private-results/new-sql-report.json \
cargo test --offline -p edda-ingest-api --test sql_process \
  history_replay::bounded_history_replay_preserves_raw_and_full_checkpoint_through_crash \
  -- --ignored --exact --nocapture
```

The owned fixture and child logs are removed on drop, including failure. Retain
command output separately when diagnosing a run. Aggregate progress/report output
contains no raw payload, source path, commander name or material names. Source
files are opened read-only as regular files with Unix no-follow/nonblocking
flags; file hashes and lists must agree before, during and after the run.

## Assertions and finite bounds

The harness selects parser3 through the explicit empty-authority upgrade path,
then sends exact newline-terminated UTF-8 source lines in sorted filename order.
It never parses and reserializes embedded game JSON for transport. It retains
only bounded sequence/file/offset/digest proofs and one bounded outbound batch;
malformed complete JSON remains transportable, and incomplete tails stay out of
transport. A pure ordered source replay provides full checkpoint parity, including
exploration/body state. Only receipt clocks are excluded from that comparison;
they differ because the preflight has no receipt observation.

Each batch must be accepted once, with a contiguous receipt/applied prefix. At a
batch boundary around the middle of a sufficiently large history, the owned API
is killed and restarted and that acknowledged batch must be classified entirely
as duplicate. Final restart/retry must preserve the full checkpoint and every raw
artifact hash. Every archived sequence, file ID, offset, event digest and exact
line digest is checked against the source proofs, and SQL index cardinality must
match. This does not simulate a crash inside an unacknowledged receipt; separate
online receipt tests cover those durability windows.

The fixture admits at most 100,000 records, 64 MiB source/unique raw bytes,
96 MiB raw archive bytes and 4,096 artifacts. Source traversal also caps total
directory entries at 100,000 and matching journal files at 4,096. Record and
encoded batch limits stay at the transport's 1 MiB and 4 MiB/256 records.
Checkpoint bounds remain 1 MiB, 512 materials/category, 128-byte material names,
1,024 exploration systems and 256 bodies/system. These are explicit isolated
fixture budgets, not new live defaults or raised production ceilings. The test
has a 600-second overall deadline, finite HTTP/process waits and the owned
PostgreSQL fixture's 256 MiB sampled storage check.

## Copied-history acceptance — 2026-10-31

All **36 files / 33,369 complete records / 20,103,953 source bytes** passed.
The authority retained **131 raw batch artifacts**; its full final normalized
checkpoint was **709,368 bytes**, under the existing 1 MiB ceiling. There were
zero unknown or malformed events, no partial tails, and all three material
categories were complete. The mid-replay API crash, duplicate retries, final
restart, source preservation, raw identity checks and full checkpoint parity
passed. Elapsed time was 140.844 seconds; this is not a controlled benchmark.
All eight SQL API process tests and scoped strict Clippy passed as well.

Private evidence: `.edda/results/journal-sql-history-2026-10-31.json`,
`journal-sql-history-2026-10-31.log` and
`sql-history-process-regression-2026-10-31.log` in the same results directory.

This proves the bounded SQL/HTTP history path. It does not exercise a collector
process, full-history backup/restore, Windows, million-record scale or physical
quotas. Checkpoint parity uses the same versioned reducer; it does not explain
the nine independent snapshot discrepancies from the
[inventory audit](JOURNAL-INVENTORY-AUDIT.md). No live service was activated.
