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
exploration/body state. Only receipt clocks and the optional per-event receipt metadata are excluded
from that comparison;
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
has a 600-second cooperative test deadline (not an interrupt for blocked
filesystem calls), finite HTTP/process waits and the owned
PostgreSQL fixture's 256 MiB sampled storage check.

## Copied-history acceptance — 2026-10-31

All **36 files / 33,369 complete records / 20,103,953 source bytes** passed.
The authority retained **131 raw batch artifacts**. The current durable normalized
checkpoint, including body receipt metadata, is **709,620 bytes**, under the
existing 1 MiB ceiling; the receipt-free source replay checkpoint is **709,368
bytes**. Report schema2 distinguishes these sizes. Earlier schema1 reports used
the preflight size in `checkpoint_bytes`; that field did not measure the durable
receipt-bearing checkpoint. There were
zero unknown or malformed events, no partial tails, and all three material
categories were complete. The mid-replay API crash, duplicate retries, final
restart, source preservation, raw identity checks and full checkpoint parity
passed. The latest run elapsed 144.165 seconds; this is not a controlled benchmark.
All eight SQL API process tests and scoped strict Clippy passed as well.

Latest private evidence:
`.edda/results/journal-sql-body-receipts-v2-2026-10-31.json` and its matching
`.log`, plus `body-receipt-sql-process-2026-10-31.log` in the same directory.
The earlier `journal-sql-history-2026-10-31` reports retain the pre-receipt slice
evidence; their schema1 size field has the limitation described above.

This proves the bounded SQL/HTTP history path. It does not exercise a collector
process, full-history backup/restore, Windows, million-record scale or physical
quotas. Checkpoint parity uses the same versioned reducer; it does not explain
the nine independent snapshot discrepancies from the
[inventory audit](JOURNAL-INVENTORY-AUDIT.md). No live service was activated.

## Full-history backup/restore and resumed delta

A second explicit process test extends the same replay with the real offline
backup, quarantined restore and physical-rebind workflows:

```sh
cargo test --offline -p edda-ingest-api --test sql_process \
  history_replay::bounded_history_backup_restore_preserves_checkpoint_and_resumes_once \
  -- --ignored --exact --nocapture
```

The same absolute `EDDA_SQL_REPLAY_JOURNAL_DIR` and exclusive private report
options select copied input. The default remains synthetic. The recovery variant
requires room for one additional record within the existing 100,000-record
profile; it never raises capacity to admit that generated proof record. The
source API is stopped before capture. The fixture installs an empty public
operator foundation, with public capability names distinct from private service
logins. It closes PUBLIC CONNECT and explicitly grants CONNECT to its three
already enrolled private services. The [format4 opt-in](BACKUP-SERVICE-CONNECT.md)
audits those exact profile/capability declarations. Source database ACLs must be
identical before and after capture; default capture still refuses these grants.

Recovery checks exact checkpoint bytes, including every original body/inventory
receipt, and exact artifact hashes/record identities. Restore must retain its
exact quarantine marker and original authority. Every one of the ten bound
public/private roles must be NOLOGIN without CONNECT, PUBLIC must lack CONNECT,
and none of the three service logins may be copied. Online opening while
quarantined is refused. Explicit physical rebind must rotate authority/generation
without changing checkpoint bytes or raw history, opening CONNECT or starting
services.

The operator then appends one generated material collection only in the owned
restored authority. Closing/reopening the physical SQL session and ticking again
must preserve the expected single delta and exact full checkpoint. The original
raw artifacts remain unchanged; exactly one new artifact accounts for the new
record. The source authority and copied input stay unchanged. No restored API
is activated, and no source identity is merged into a different collector stream.

The 36-file / 33,369-record copied history passed this complete path with its
709,620-byte durable checkpoint and 131 original artifacts. The report records
10 closed target roles, exact checkpoint/raw preservation, verified quarantine,
explicit rebind and exactly-once post-restore collection. Elapsed time was
213.111 seconds under concurrent work, not a controlled benchmark. Private
report: `.edda/results/journal-sql-backup-recovery-2026-10-31.json`, with the matching
`.log`. The default synthetic recovery proof also passes.

The format4 source-CONNECT variant passed again with the same 33,369 records,
709,620-byte checkpoint and 131 artifacts. Three explicit source service grants
were audited and source database ACLs remained unchanged; target logins/access
were not restored. Its private aggregate report is
`.edda/results/journal-sql-service-connect-recovery-2026-10-31.json` (matching
`.log`); elapsed time was 231.585 seconds under concurrent verification.

This extends representative copied-history recovery evidence within unchanged
backup/rebind/fixture limits. Million-record scale, WAL/temp/backup pressure,
Windows/power-loss, credential deployment and explicit stream handover remain
open. It does not explain the inventory audit discrepancies or authorize any
live restore.

All nine owned SQL API process cases and strict test-target Clippy pass with
the recovery variant. Regression log:
`.edda/results/sql-history-recovery-process-2026-10-31.log`.
