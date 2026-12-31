# Collector delivery, rejection diagnostics and safe retry

The thin collector still transports opaque complete lines. Only a
[paired](../edd-collector/README.md#pair-the-collector) one looks into them, to find out
which commander is playing. No collector may edit raw records or decide which inventory facts are correct.
Transient send/receipt interruptions and HTTP 429/5xx retain the spool and retry
with capped exponential equal jitter (half to all of a 1–60 second base).
`--once` instead exits on delivery failure. Ctrl-C cancels HTTP waits or idle/
retry sleeps; an uncertain acknowledgement leaves unchanged records for retry.

A matching receipt that classifies no sent record is a retryable protocol
failure in continuous mode. After normal schema/batch/record validation, the
store returns a typed no-progress error without changing any raw record, cursor
or rejection state. Continuous delivery uses the same bounded jitter rather
than stopping permanently. `--once` exits nonzero with its spool intact. Wrong
receipt identities, malformed receipts and explicit rejections keep their
existing refusal/blocking behavior; an empty receipt does not authorize a
permanent rejection or silently acknowledge the server's sequence watermark.

A matching valid receipt removes only accepted/duplicate records. Explicit
per-record rejections create one durable report in the same snapshot as that
acknowledgement update. Even an all-rejected receipt persists a report. The
report holds at most 256 sequence/digest/reason entries and blocks both new
capture and upload until explicit operator reconciliation. Rejected raw records
stay in the existing spool with the original sequence, file identity, offset
and exact line bytes. No second dead-letter content copy is created.

Known transport reason codes are retained. Unknown server strings become
`unrecognized_server_reason`; raw bodies, arbitrary error text, journal paths
and raw lines do not enter diagnostics. Invalid/mismatched/duplicate receipt IDs
cannot advance state or remove data. HTTP authentication/enrollment failures
also preserve pending data and exit with a bounded status; they do not create a
per-record rejection report without such a receipt.

## Offline operator commands

These Rust commands require the existing stopped collector's state directory;
they never stop a running process, create a new enrollment, contact a server or
read a token. The same exclusive state lock prevents concurrent modification.

```sh
cargo run --quiet -p eddington --no-default-features --features collector -- collector-admin \
  --state-dir /path/to/existing/collector-state status
```

Status reports pending/checkpoint counts, stream identity, bounded rejection
codes/digests and persisted count-only source health. Investigate enrollment, server retention/conflicts or protocol
compatibility using those identifiers. Correct the server-side issue through
its explicit reconciliation/recovery workflow; do not reset collector state,
change sequences, skip rejected input or manually edit raw lines to hide a
conflict. This diagnostic command does not perform stream handover or certify
inventory completeness.

After resolving the issue, authorize retry against the exact current report ID:

```sh
cargo run --quiet -p eddington --no-default-features --features collector -- collector-admin \
  --state-dir /path/to/existing/collector-state retry-rejections \
  --report-id REPORT_UUID_FROM_STATUS
```

A stale/wrong ID fails. Success only clears that diagnostic block; it removes
zero records, changes no sequence/cursor and uploads nothing. Starting the
collector then retries the retained records. If the server still rejects them,
a new report blocks again. Reports do not accumulate without bound.

## Durable local pause

Stop the collector, then run these commands against its existing state:

```sh
eddington collector-admin --state-dir /path/to/existing/collector-state pause
eddington collector-admin --state-dir /path/to/existing/collector-state status
eddington collector-admin --state-dir /path/to/existing/collector-state resume
```

Pause and resume use the same exclusive state lock and refuse access while a
collector is running. They do not signal a process or create new state. Pause
persists one optional boolean in the existing bounded snapshot. It retains exact
raw pending records, cursors, enrollment, next sequence, source observations and
rejection report. Repeating the same command does not write another generation.
Old snapshots omit the flag and default to unpaused. A failed snapshot publication
returns an error and rolls back the in-memory flag; existing immutable publication
and crash-recovery rules still apply.

Both continuous and `--once` startup inspect initialized state under its lock.
When paused they print how many lines wait and the command to resume, and exit
successfully before opening credentials, CA files or journal sources, or sending
HTTP. This exit means **paused**, not delivered or fully captured. Status reports `paused`
separately from the durable rejection `blocked` flag. Library capture, batch
construction, acknowledgement and enrollment changes also refuse while paused.
Retain source journals while paused; uncaptured data is not protected by a spool.

Resume clears only the pause. It uploads nothing, preserves any rejection block
and requires a later normal collector start with valid credentials. Conversely,
retrying a rejection never clears a pause. The process proof checks a locked
pause refusal, paused restart with missing credential/source files, zero receiver
calls, exact pending identity after resume and no acknowledged-input reupload.
Local tests cover legacy decoding, idempotence, failed publication and independence
of pause/rejection state. These are development-host proofs; Windows power-loss
acceptance remains separate.

## Bounds, permissions and evidence

`--max-spool-bytes` bounds captured raw/checkpoint snapshots (2–64 MiB supported,
16 MiB default). One current
rejection report adds at most 64 KiB diagnostic allowance; allow two committed
snapshots plus one temporary generation on disk. New Unix state directories
use 0700 and new snapshots/lock files 0600. Existing directories/files are not
automatically repermissioned; Windows ACL deployment acceptance is separate.
On macOS/Linux, immutable snapshots use atomic no-replace publication, including
when a target appears after an earlier check. The existing Windows publication
path is unchanged pending native durability verification. Temporary cleanup
recognizes only collector-generated snapshot names and
preserves unrelated `.tmp` files. Credential input is bounded to 4096 bytes
and validated before new state creation or network use; values are never printed.
Credentials must be regular files. Final symlinks, directories and special files
are refused before reading; Unix no-follow/nonblocking opens prevent a replaced
symlink or FIFO from redirecting or hanging startup. Opened identity, length and
modification time are checked through the bounded read, with Unix change-time
checks as well. This does not change existing permission policy: keep credentials
and their parent directories private. OS credential-store integration and native
Windows ACL/reparse-point acceptance remain separate.

The actual startup proof refuses a synthetic credential symlink, directory,
FIFO and invalid UTF-8 within its deadline, without creating state or opening a
receiver connection. Boundary tests retain visible-ASCII validation, trimming
and the 4096-byte file limit. The ordinary collector process/recovery/TLS tests
continue to pass; no live credential is read by these tests.

Startup checks the latest snapshot's regular-file size before decoding and caps
the read even if that file grows. Encoding uses a capped writer/counting sink,
so checking escaped JSON size does not first allocate a larger encoded copy.
The hard snapshot envelope is 64 MiB plus its diagnostic allowance. Oversized
legacy snapshots are refused with their data intact; the collector never falls
back to an older sequence generation. State/journal traversal stops at 100,000
directory entries and snapshot discovery at 256 generations. Unknown files are
not deleted to satisfy these caps. Checkpoint history still needs explicit
storage/lifecycle work; these are safe stop conditions, not automatic pruning.

## Source retention and full-spool backpressure

Capture commits raw lines and their cursor advances in the same snapshot. When
the next complete record cannot fit the encoded spool budget, capture leaves
that record and its cursor/sequence untouched. The running collector drains
previously captured input before reading more source history, so a delivery
outage applies backpressure rather than repeatedly growing the spool. Keep the
original journal files available for the uncaptured tail; source growth alone
does not mean that tail has reached durable collector storage.

Previously captured records can be delivered after their source file disappears.
Restoring the exact same file generation lets capture continue from its saved
offset without changing file/event IDs. Input deleted before capture cannot be
reconstructed from a checkpoint. No count or sequence is invented to hide that
loss. A scan reports one bounded count-only warning for unavailable previously
checkpointed files when its count changes (or after restart); it prints no
filenames or raw content and retains every checkpoint. Missing history is not
silently pruned or marked complete.

`--once` success means its captured delivery/backfill attempt completed for
currently accessible inputs. Pending count zero and checkpoint count are
transport bookkeeping, **not certification that all source history exists or
was captured**. Source observations now persist in the same bounded snapshot as checkpoints,
even on a scan that captures no new records. Offline status exposes
`source_health.unavailable_checkpoint_files` for the last completed directory
listing and `checkpoint_files_with_unavailability_observed` for filenames ever
observed absent since this tracking was introduced. Reappearance clears the
current count but retains the historical caveat, including after a replacement
file generation. Neither count identifies how many bytes were lost, certifies
continuity, or blocks delivery of already captured records. No raw payload or
filename enters status. A failed directory listing does not clear observations;
a failed snapshot commit rolls them back along with cursor changes.

Older checkpoints decode with no recorded observations; zero counts therefore
also cover unobserved history. The two optional flags add bounded metadata per
existing checkpoint under the hard snapshot envelope, with no second history
list or automatic checkpoint pruning. This records absence, not an operator
resolution or full-history completeness contract. Restoring missing bytes,
reconciling actual loss and checkpoint lifecycle remain explicit work.

```sh
cargo test -p edd-collector
cargo clippy -p edd-collector --all-targets -- -D warnings
```

Local tests and the original four process proofs cover all-rejected/mixed
receipts, restart blocking, exact/stale retry, unknown-text redaction, retained
byte/sequence identity, accepted-input non-reupload, malformed receipt refusal,
private new files, owned temporary cleanup, credential bounds, transient retry
and SIGINT during a long poll or active request, including an interrupted
receipt body. Two additional process proofs saturate a 2 MiB encoded spool
with quote-heavy opaque lines, verify no uncaptured cursor advance, preserve
raw identity across outage/kill/restart, deliver captured input with its source
absent, resume the restored uncaptured tail and prevent accepted-input reupload
or checkpoint pruning. They also verify bounded no-progress receipt retry and
`--once` failure with unchanged records and no rejection block.

These use synthetic local sources/HTTP and no live game, credential or service.
The bounded outage sample does not simulate multi-hour wall time or prove disk
full/power-loss behavior. Windows acceptance, explicit loss reconciliation,
checkpoint-history lifecycle and gameplay resource/lag measurements remain
separate work. The synthetic HTTP receiver asserts collector bookkeeping; it
does not add server-disk durability acceptance beyond the existing real API
integration proofs.

Persisted source-health regression tests additionally cover metadata-only commits,
no repeated snapshot write for unchanged observations, restart, exact-source
reappearance without recapture, generation replacement, legacy checkpoint decode
and commit-failure rollback. The full-spool process proof checks these counts
across missing-source delivery, restart and restored-tail continuation.

Source-health slice verification: all 23 collector tests (16 library and seven
process/transport tests) and strict all-target collector Clippy passed.

## Replacement observations before complete input

A checkpointed source observed shorter than its saved offset, or without a
complete first line, now retains a durable `replacement_pending` marker while
keeping its original cursor, file identity and pending records. Empty and partial
rewrites do not upload partial bytes or consume transport sequences. Once a
complete first line is available, the next captured record starts a new file
generation at offset zero. Its cursor and identity commit atomically with that
record. This applies even if the file regrew with identical first/last lines
before restart. Full-spool refusal retains the old cursor and marker until
capture has capacity; no generation is committed without its raw record.

Status exposes count-only `replacement_pending_checkpoint_files` and
`checkpoint_files_with_replacement_observed` under `source_health`. The latter
survives replacement, including replacements detected by first/last line checks.
Restoring an identical file after an observed truncation still starts a new
transport generation; no game-semantic deduplication is inferred. Legacy
checkpoints omit these flags and decode without recorded observations.

This closes an observed-empty/partial rewrite gap, not every possible rewrite:
a middle-only edit between scans with unchanged length and boundary lines still
cannot be detected by these bounded checks. Changes entirely between scans and
concurrent writer races also remain outside a complete continuity proof.
Tests cover empty/restart/regrowth with equal boundaries, partial rewrite,
retained pending identities and full-spool retry. All 26 collector tests and
strict all-target collector Clippy passed for this slice.

## Regular journal source files

Matching `Journal.*.log` entries must be regular files, checked before opening
and on the opened handle. Directories, symlinks and special files are refused
without reading their contents. Unix opens additionally use `O_NOFOLLOW` and
`O_NONBLOCK` so replacing the final entry with a symlink or FIFO between the
check and open cannot follow that link or hang capture. This does not freeze a
regular file against concurrent game writes or validate parent-directory trust.
Windows regular-file checks are present, but native reparse-point/race and
power-loss acceptance remain separate.

A later refused entry does not discard earlier valid captures: their exact raw
records and cursor advances commit before the error is returned. Retrying after
restart does not recapture them. Tests cover directory refusal after a valid
record, unchanged restart state, symlink refusal and deadline-bounded FIFO
refusal, in addition to the existing opaque line/process recovery proofs.

Integrated follow-up verification passed architecture checks, strict workspace
Clippy and 244 ordinary tests (201 explicit acceptance tests remain ignored).
The collector contributes 28 passing tests, including the seven existing
process/transport cases. Private log:
`.eddington/results/collector-source-health-fast-2026-10-31.log`.
