# Offline BroadScan recovery

Backup formats2/3 include migration22 BroadScan state and migration26's private
restore-review fields. The dedicated database dump retains all bounded frozen
plans, source/parser identity, committed counters/prefixes, execution fences and
completed EOF history. It does not copy upstream source bytes or create
acquisition directories, reservations, credentials or an executable task in a
new host environment. Original source/resource paths remain private metadata
and confer no availability or target-host attestation.

The ordinary [offline backup boundary](BACKUP-RESTORE.md) still applies: no other
database clients, active importer leases/attempts or outstanding acquisition
commitments, and the private raw archive must be locked. A run recorded as
`running` can be an interrupted historical attempt; the quiescence checks must
also pass. No process is stopped to make them pass.

## Capture and quarantine

The ingestion owner port accepts at most128 runs. It validates each typed frozen
plan and its stored checksum, limits/counters and EOF metadata, processing one
bounded row at a time. A rolling digest covers the complete canonical row
inventory, including private plans, without putting plans or source paths into
the manifest/report. SQL timestamps use UTC for stable source/target comparison.
The digest detects mismatch/corruption, not malicious bundle replacement.

Restore verifies that digest before changing any run. Completed history stays
unchanged, including its original execution token, fence and resource-policy
evidence. Every unfinished run receives a new token and higher fence, becomes
`failed` with `restore_review_required=true`, and loses any earlier reviewed
resource binding. Its source digest, parser revision, frozen plan/hash,
geographic selection, detail limits and committed prefix/counters stay exact.
Old execution objects cannot commit under the new fence. No new reservation or
scan is started.

Old physical observations are invalidated and available prepared-source paths
are marked missing under the existing restore contract. The database remains
closed to services. An audit/checksum/recovery failure retains the durable raw
`.restore-incomplete` quarantine marker; it does not silently activate partial
input. Prepared Commander23/24/27 SQL metadata has a separate format3 recovery
contract and retains quarantine after successful restore; see
[Commander recovery](BACKUP-COMMANDER-RECOVERY.md).

## Explicit operator review

An operator must review the restored host's resource policy and the original
scan's frozen selection/limits, explicitly supply/reverify the same source bytes,
and obtain a fresh committed same-host resource observation. If needed, explicitly
grant target database CONNECT to the inert ingestion owner for its size-measurement
port. This does not enroll a service login or open PUBLIC access.

Inspect the restored run with:

```text
edda-broad-scan --database <restored-db> status --run-id <run-id>
```

After reviewing its original private selection/caps through the operator's
private database access, acknowledge the displayed fence and plan checksum:

```text
edda-broad-scan --database <restored-db> review-restored --run-id <run-id> --expected-fence <fence> --expected-plan-sha256 <plan-sha256>
```

This operator-only port checks the restored marker, inactive state, fence and
plan checksum together. In the same locked committing transaction it requires
fresh resource admission, stores the current target resource-policy revision
separately, advances the fence and rotates the unused execution token. Wrong or
stale acknowledgement, completed history, an outstanding execution commitment,
or unknown/stale/pressured resources fail without modifying the row. Review
neither observes the filesystem itself nor reserves capacity or starts a scan.

The frozen plan and its original resource revision/hash are never rewritten.
The reviewed target binding is an additional constraint. Ordinary `run
--resume-run <run-id>` still needs a new acquisition guard under that reviewed
revision, the same artifact/parser and frozen limits, a newly chosen report/stage
path, verified input bytes, and replay from zero through the exact saved prefix.
It resumes new chunks after that prefix. Missing source bytes safely prevent
resume; no automatic acquisition occurs. A later resource-policy revision change
does not automatically update the reviewed binding.

The original selection can include old private interest, pins and demand
spheres. Review does not refresh that selection to the current game objective.
Completed EOF still describes this bounded source pass and partial coverage; it
does not certify complete geographic or game coverage.

## Compatibility and evidence

Format1 bundles are accepted only with empty Broad progress. An old empty22
schema without26 restores as-is; no migration runs during restore. Nonempty
source progress requires the operator to apply26 before backup. Catalog25's
whole-body selection view, normalized evidence SHA and selected provenance are
preserved with the same exported snapshot.

```sh
cargo build -p edda-importer --bin edda-broad-scan
cargo test -p edda-runtime --test backup_broad -- --ignored
```

The proof uses only generated data and owned PostgreSQL clusters. A real Broad
process commits one chunk, fails the next, and a separate pass completes. Both
are backed up/restored to a new cluster; the completed row and selected catalog25
evidence remain exact. Restricted importer recovery is denied, over-capacity
history is refused, stale resource/wrong-fence/wrong-hash/pre-review execution
are rejected, and the actual review/resume CLI finishes exactly the remaining
chunk without duplicating first-chunk detail. A separate format1/old-empty22
restore proves that the target is not silently migrated.
