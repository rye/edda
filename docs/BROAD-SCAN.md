# Bounded operator BroadScan

`edda-broad-scan` is a real, separate Spansh JSON/gzip ingestion path. It freezes
cache admission, authenticates the selected local artifact, streams permanent
system identities/coordinates independently of detail admission, and commits
bounded catalog chunks together with durable progress. Migration 0022 owns its
private run rows. No command downloads a source, copies the whole artifact,
starts a query-triggered scan, deletes source files or enables eviction.

This is a finite same-host Darwin/Linux operator slice. It is not a multi-hour
scanner or a declaration of complete regional coverage.

## Explicit invocation

First migrate and configure measured source/staging roots and a fresh resource
observation, following [resource admission](RESOURCE-ADMISSION.md). Place the
already acquired immutable source under the configured source root yourself;
the CLI refuses an outside, symlink or nonregular input. Configure the cache's
commander policy and confirmed interest before starting. A pending generation
reconciliation or unknown position refuses a new scan.

```sh
cargo run --quiet -p edda-importer --bin edda-broad-scan -- \
  --database edda-dev run \
  --input /measured/sources/sample.json.gz \
  --artifact-sha256 EXPECTED_64_HEX_SHA256 \
  --output-dir /measured/sources/new-scan-report \
  --resource-staging-dir /measured/staging/new-scan-work \
  --resource-bytes 67108864 --resource-seconds 60
```

The artifact hash must come from the operator's selected source identity. A
self-computed hash establishes which bytes were selected; it does not establish
provider authenticity. Both output entries must be new. The final directory
contains only a compact `scan-report.json`, rather than normalized chunks or a
retained artifact copy. Publication is an atomic no-replace rename; unsupported
platforms fail closed. Credentials are operator database credentials, never the
restricted worker or public-reader login. This implementation adds no runtime
SQL privileges.

Inspect a run without reading its private selection snapshot:

```sh
cargo run --quiet -p edda-importer --bin edda-broad-scan -- \
  --database edda-dev status --run-id RUN_UUID
```

Status includes committed counts, frozen revisions, limits, execution fence and
artifact identity. It omits commander IDs, selection centers, pins, paths and
source payloads. The frozen selection itself remains private operational data.

## Frozen admission and bounded work

At run creation, a repeatable-read snapshot records the configured policy and
interest revisions, exact confirmed-position sphere, at most 4,096 explicit
system pins and at most 256 active unexpired demand spheres. Later interest
movement or demand expiry does not change that run. Detail admission is the
union of those exact spheres and pins, subject to the frozen detail budgets.
Source ordering does not determine geographic membership. When a budget is
exhausted, source order does determine which remaining matching records are
deferred; this slice does not promise priority scheduling within an exhausted
budget.

Every valid system record imports its permanent public identity and available
coordinates even when its body detail is outside admission. A record with a
body field is admitted only if its whole normalized detail fits. Oversized or
budget-exhausted matching detail is counted as deferred while its system
identity continues. Unadmitted body identities/stubs are not imported by this
first slice. Broad merges do not fabricate completed demand/job receipts;
existing source-waiting jobs still need their separately supported accessible
source workflow.

| Limit | Default | Hard bound |
|---|---:|---:|
| Input artifact bytes | 64 MiB | 1 GiB |
| Parsed system records | 262,144 | 262,144 |
| Single source record | 16 MiB | 16 MiB |
| Chunk records | 32 | 64 |
| Combined identity/detail chunk bytes | 1 MiB | 4 MiB |
| Bodies in one detail record/chunk | 1,024 | 1,024 |
| Admitted system details | 4,096 | 262,144 |
| Admitted bodies | 100,000 | 1,000,000 |
| Cumulative normalized detail bytes | 64 MiB | 64 MiB |
| Run history | — | 128 rows; capacity refusal, no automatic pruning |
| Short reservation TTL | 60 seconds | 300 seconds |
| Opt-in overall execution budget | disabled | 86,400 seconds; never renewed |

Flags named `--max-input-bytes`, `--max-records`, `--max-record-bytes`,
`--chunk-records`, `--chunk-bytes`, `--max-detail-systems`,
`--max-detail-bodies` and `--max-detail-bytes` freeze these limits. Input byte
budget exhaustion is failure before parsing; a record-count cap before EOF
leaves a failed run with partial committed progress. The resource commitment
must cover one combined chunk, its metadata reserve and the integrity witness.
A bounded one-record channel applies backpressure between parser and merger.
No whole decompressed source is buffered.

Migration 29 adds explicit `--overall-resource-seconds` renewal for this command.
The single async operator services the short lease while awaiting initial
hashing or parser output and between chunks. Each extension requires a new
committed physical observation, the same policy/host/targets and byte budget,
an unexpired old lease and a matching renewal fence. The absolute execution
deadline, frozen source/selection and all limits above stay unchanged. No
renewal runs inside a chunk transaction. Failure or cancellation terminalizes
cloned local guards and retains the commitment for operator review. See
[ACQUISITION-RENEWAL.md](ACQUISITION-RENEWAL.md) for commands and exact evidence.

## Integrity, commits and restart

Pass one hashes the selected artifact under the deadline and byte cap. It also
writes a transient witness containing one SHA-256 digest per 64 KiB raw block.
The expected whole-artifact hash must match before any catalog merge. At the
1 GiB input bound, this witness contains at most 16,384 entries / 512 KiB; its
authenticated digest list is also held in bounded memory.

Pass two rewinds the same open file. Each complete raw block must match its
authenticated witness digest **before** any of that block reaches the
decompressor/parser. An in-place change cannot authorize a new partial record;
tampering with the on-disk witness cannot replace the in-memory digests.
Truncation, growth, malformed JSON and gzip trailer/CRC failures prevent verified
EOF. Previously committed valid prefixes remain queryable.

For each chunk, a resource observation commits outside the merge transaction,
so failure cannot restore an older usable observation. Inside one transaction,
the ingestion owner checks the execution fence and prior checkpoint, calls the
catalog's bounded identity/detail ports, writes cumulative progress and verifies
the matching live resource reservation/policy immediately before commit. A
failure after catalog merge rolls back that chunk's public rows, coverage,
generation and checkpoint together. Successful chunks are removed from owned
temporary staging; no ephemeral chunk is advertised as a durable source
reference.

Recovery requires inspecting known files and explicitly releasing the old
resource reservation, then taking a fresh observation, as described in
[resource recovery](RESOURCE-ADMISSION.md#watermark-plans-and-acquisition-recovery).
Run the same command with `--resume-run RUN_UUID`, the same artifact hash,
parser revision and all frozen limits, and new staging/report targets. Resume
keeps the saved selection and resource-policy revision, obtains a new execution
fence, hashes again and parses gzip from byte zero. The committed normalized
prefix must reproduce its saved digest before later records can merge. There
are no persisted gzip offsets or selected geographic restart sidecars.

Success releases the reservation and invalidates resource observation. Error,
cancellation or unknown process outcome retains the commitment until explicit
operator recovery. Normal error cleanup only removes staging created by this
invocation; process death may leave it. No automatic sweep or source retirement
occurs. A report-publication failure can follow a completed database scan;
durable status remains authoritative for the completed merges.

Run `complete` means authenticated raw EOF, successful decoded EOF/gzip checks
and all admitted chunk merges. **Public coverage always remains partial**, even
when a run completes; the scanner does not certify geographic union coverage,
provider completeness or all deferred detail. Baseline backup/restore refuses
every nonempty BroadScan table, including complete/failed runs, until a separate
run-state backup contract is implemented. It still accepts pre-0022 bundles.

## Acceptance and remaining scope

```sh
cargo test -p edda-importer --test broad_scan -- --ignored --nocapture
```

Five disposable tests exercise the real CLI and actual catalog SQL: forward and
reverse shuffled geography; moving interest and expired demands after freeze;
near/pinned/requested detail and far unsigned identities; restricted-role denial;
rollback after nested merge; wrong-artifact and corrupted-prefix refusal;
idempotent zero replay; detail exhaustion; pre-parser changed-block rejection;
truncated gzip with valid partial progress; measured-root refusal; owned cleanup;
and durable physical-observation invalidation outside failed chunk transactions.
The latest sample passed all five tests in 2.33 seconds. This is correctness
evidence for small synthetic sources, not a throughput measurement.

Still outstanding: hours-long and larger-source acceptance, measured aggregate
memory/CPU/WAL/disk/throughput under concurrent workloads, explicit BroadScan
kill/restart and storage-failure acceptance, bounded history retirement,
unadmitted body-stub policy, EDSM broad composition, recoverable malformed-record
quarantine, demand completion integration, BroadScan backup/restore and Windows
acceptance. Indexed gzip versus derived geographic storage remains a separate
measurement-driven choice. None of these limits authorizes raising caps toward
a galaxy-scale scan without measurements.
