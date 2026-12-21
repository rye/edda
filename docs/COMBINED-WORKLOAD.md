# Isolated combined workload measurement

The opt-in Rust proof runs journal receipt, repeated material searches and a
restricted importer simultaneously. It creates and removes its own PostgreSQL
process, private Unix socket, UUID database, roles, synthetic source, journal,
token files and API/collector/importer children. It does not connect to the host
database, download provider data, read live journals or change running services.

Build the local siblings explicitly, then select the ignored proof:

```sh
cargo build -p edd-ingest-api -p edd-collector -p edd-importer --bins
cargo test -p edd-runtime --test combined_workload -- --ignored --nocapture
```

The test locates already built binaries using offline Cargo metadata. It never
builds, installs or downloads implicitly. Installed local PostgreSQL binaries
are required; the fixture reports unavailable tools instead of installing them.
The ordinary test run only tests the numeric CPU-time parser and does not start
the workloads or write reports. Two ignored measurement scenarios exercise the
legacy filesystem API and the explicitly prepared optional SQL API separately.
A third ignored correctness scenario injects an importer crash, described below;
it does not publish a performance artifact. Two further correctness cases cover
source-budget pressure with live receipt/reads and expired-lease maintenance
while new claims are paused. They do not publish performance artifacts either.
A further OS-write-failure case covers extractor staging, retained acquisition
commitment and explicit retry while private receipt/public reads continue.
A native PostgreSQL temporary-file limit scenario additionally exercises failed
import checkpoint rollback and automatic retry by the same restricted worker.

## Workload and correctness

- One immutable synthetic prepared source has 64 public systems and 16 bodies
  per system. Sixteen jobs each import four systems through a real restricted
  importer login. Every job's validation budget covers the entire source,
  including rows outside its four-system merge scope.
- An owned loopback ingestion API uses separate synthetic transport and reader
  credentials. Its owned collector watches a generated journal while the test
  appends 320 material events in 32 groups at 150 ms intervals, in addition to
  two initial header/location records. The collector polls once per second.
- A real public-reader database login performs at least 120 material searches,
  each limited to ten results and partial coverage. The public reader is also
  denied private work-table access, and the collector credential is denied the
  private context endpoint.

The proof requires observed receipt-prefix progress while an import lease is
active, as well as searches while import leases are active. It verifies all 16
jobs complete, 64 systems / 1,024 body observations exist, all 322 journal records
are received/processed without a transport gap, and the private material count
is exactly 320. No artificial SQL delays are injected. The fixture's small
workload, controlled start barrier, bounded append cadence and normal source
validation provide overlap.

The legacy scenario uses filesystem receipt/reduction. The SQL scenario first
creates an owned collector stream, prepares the immutable raw authority and
uses the explicit Rust enrollment helper for three private SQL logins. The real
API then owns separate writer, private-reader and minimum-interest pools while
the public importer and search reader use their own restricted identities.
Minimum-interest reads run during the workload without exposing context/raw.
Raw content remains filesystem-authoritative; the optional raw SQL mirror is
unused. Neither scenario uses SSE, audio, public promotion or cloud integration.

SQL receipt can lead hash/reducer processing. The scenario checks monotonic
received/processed bounds and records the maximum observed difference, then
requires all 322 records indexed and processed with no final gap and the same
exact inventory count. A transient processing lag does not fail the sample or
silently become a completeness claim.

## Importer failure during receipt and searches

The separate `recovery::importer_crash_does_not_block_private_receipt_or_public_reads`
scenario uses the real SQL API, collector, restricted public importer and public
reader in an owned cluster. One job imports four systems and 64 body observations.
An owned trigger pauses its final checkpoint inside the uncommitted import
transaction. During that observed pause, public searches still return promptly
without seeing its uncommitted rows, and the collector delivers ten new private
material deltas. The test then kills only its directly spawned importer and
requires another ten deltas and successful searches before starting a replacement.

The old transaction must disappear without public publication or a completion
receipt. The replacement waits for natural lease expiry and claims a newer
fence; the test never edits lease times or inserts a successful work result.
Queries and API readiness continue during recovery. Exactly two attempt records
remain (`expired`, `complete`), public generation advances once, all four systems
and 64 bodies become queryable, and all 22 private raw facts produce exactly 20
material units without duplicate reduction. Secret checks, stopped child handles
and complete fixture removal are required before reporting success.

```sh
cargo test -p edd-runtime --test combined_workload recovery::importer_crash_does_not_block_private_receipt_or_public_reads -- --include-ignored --nocapture
```

This has a 60-second outer deadline and bounded observation/recovery waits. It
establishes this concurrent failure/retry path, without making a throughput,
physical disk-full, multi-hour, power-loss or target-platform claim. The injected
pause is distinct from the two performance samples, which inject no delay.
The integrated 25 October run passed in 15.86 seconds with 41 searches before the
kill, 36 after it and 274 during lease recovery. Those counts are observations,
not performance thresholds. Restricted-reader queries also see the recovered
public material results after completion.

## Resource pause while receipt and reads continue

```sh
cargo test --offline -p edd-runtime --test combined_workload pressure:: \
  -- --include-ignored --test-threads=1 --nocapture
```

The real restricted worker now idles on a fixed resource-admission reason
instead of exiting on the claim trigger's pressure exception. It keeps its
existing finite polling/job/time budgets. No attempt is consumed by the pause,
and the SQL trigger still denies direct lease updates. A refusal from that final
trigger after preflight rolls back before returning idle; unrelated SQL errors
remain errors. No role, trigger or schema permission is weakened.

The owned concurrent proof registers four public systems with 64 bodies and
retains a separate existing public identity outside the query sphere. It fixes
the source ceiling at existing measured bytes plus 16 MiB, writes one owned
20 MiB padding file and takes a real local-volume observation. While admission
is latched, the actual worker reports idle repeatedly without taking a lease.
Private SQL receipt advances to exactly 12 raw facts / 10 material units, public
searches continue with partial coverage, and existing catalog identities,
prepared source hashes, queued fence/attempt and completion metadata stay intact.

Removing only the padding and observing again admits the same running worker.
Exactly one attempt publishes four systems/64 bodies and one public generation;
the original identity and private count remain. The proof also invalidates a
measurement inside a trusted test trigger between preflight and the real final
gate, verifying both invalidation and claim roll back. A separate unrelated
trigger exception must propagate. All owned processes/files are cleaned before
success. This is bounded measured source-budget pressure, not host ENOSPC,
WAL/temp exhaustion, cold I/O, aggregate quotas, hours-long or Windows acceptance.

The lease-maintenance case lets one restricted one-second lease expire before
denying new work. Cleanup must fence it into `retry_wait`, mark its one attempt
expired, acquire no replacement and reject the expired writer. The prepared
source remains intact. This preserves explicit expiry/recovery during pressure.

All six combined cases (two measurements, importer crash, both pressure cases
and CPU-parser unit), six durable queue cases, scoped runtime/importer/bounds/
transaction regressions and strict ingestion/runtime Clippy pass. Evidence:
`.eddington/results/combined-resource-pause-2026-10-31.log`,
`resource-pause-combined-regression-2026-10-31.log`,
`resource-pause-durable-regression-2026-10-31.log` and
`resource-pause-runtime-regression-2026-10-31.log` in the same directory.

## Extractor OS write failure and explicit recovery

```sh
cargo test --offline -p edd-runtime --test combined_workload \
  storage_failure::extractor_write_failure_preserves_reservation_and_private_progress_then_recovers \
  -- --ignored --exact --nocapture
```

This owned Unix scenario sets an 8 KiB `RLIMIT_FSIZE` only on the directly spawned
extractor and ignores `SIGXFSZ` in that child so the output write returns `EFBIG`.
It does not restrict PostgreSQL/API/collector or fill a host volume. A bounded
synthetic FIFO gates the source before its single 128-body system is completed,
proving the extractor is live with one measured reservation while actual private
SQL receipt and restricted public searches make progress. The gate then supplies
the complete source; the extractor must exit with its ordinary OS write error.

The failed run must publish no source, remove its owned staging directory, retain
the exact same SQL commitment, register no source and preserve existing catalog
identities/generation. Private receipt and searches progress again after that
error, reaching exactly 22 raw facts and 20 material units. Recovery inspects the
known absent output/scratch, releases only the exact retained reservation,
observes resources and retries with a regular source and no injected limit.
Only that retry may publish the complete prepared source and release its new
commitment. Explicit registration/enqueue then lets a real restricted worker
publish 128 body observations in one attempt and one catalog generation, with
private counts unchanged. All owned files/children are removed before success.

This proves one real OS output-write failure and explicit recovery path.
It does not simulate host ENOSPC, PostgreSQL WAL/temp failure, failed fsync,
power loss or Windows. It publishes no performance artifact.

The focused proof, all seven combined cases, four acquisition/registration
regressions and strict combined-test Clippy pass with freshly built siblings.
Private logs: `.eddington/results/combined-extractor-write-failure-2026-10-31.log`,
`combined-storage-failure-regression-2026-10-31.log` and
`storage-failure-acquisition-regression-2026-10-31.log` in the same directory.

## Native PostgreSQL temporary-file failure

```sh
cargo test --offline -p edd-runtime --test combined_workload \
  recovery::temporary_file_limit_failure_rolls_back_and_same_worker_recovers \
  -- --ignored --exact --nocapture
```

The owned PostgreSQL fixture already starts with `temp_file_limit=16MB`; this
scenario changes no host setting or live cluster. A trusted test trigger at the
importer's final checkpoint gates observation of receipt/public-query progress,
then runs one bounded temporary-data query on the first attempt. The server must
raise its native temporary-file size error under the existing quota. Bounded
server-log checks require both that native ERROR and a marker reached only by
the configuration-limit exception handler; a generic merge failure is insufficient.

After failure, no catalog system/body row, public generation, work receipt or
attempt checkpoint may be published. The source ID must remain exact and the
default temporary directory must contain no leftover file. The actual worker
stays alive, records one ordinary transient retry and claims a newer fence after
normal backoff. Its second checkpoint is gated only long enough to observe
private receipt and public reads after the failure, then finishes normally.
No lease time, retry deadline or outcome is rewritten. The fixture verifies
attempt states `retry_wait`, `complete`, one public generation/four systems/64
bodies, exactly 22 private raw facts/20 material units, readiness, secret-free
child diagnostics and complete cleanup.

This is one controlled native temp-budget failure and retry path. The test-only
query creates the first-attempt spill; it is not a representative public import
benchmark. It establishes neither production temp/WAL sizing nor filesystem
ENOSPC, failed fsync, power loss or Windows behavior.

Both focused recovery cases and all eight combined cases pass with rebuilt
siblings, strict combined-test Clippy and architecture checks. Private logs:
`.eddington/results/combined-postgres-temp-failure-2026-10-31.log` and
`combined-native-temp-regression-2026-10-31.log` in the same results directory.

## What is measured

The test records monotonic search/context latency, append-to-observed-processed
prefix latency for each appended group, and observed cumulative job completion
times. Throughput divides counts by the complete concurrent workload interval;
it is not a service-only benchmark. Receipt latency includes collector polling,
filesystem persistence, reducer work and the test's polling delay. It is not
the collector HTTP acknowledgement latency.

Before/after snapshots include managed table bytes with TOAST and forks,
indexes, total database bytes, prepared-source/staging/journal/collector/raw
archive bytes, complete owned-cluster tree bytes and actual available volume
space. A WAL insert-LSN difference measures writes to the owned cluster during
the interval. API state bytes include the separately reported raw archive bytes;
these fields must not be summed as independent allocations. Filesystem lengths
are logical file sizes, not allocated blocks or a storage-recovery guarantee.

Process samples request only the test runner, known child PIDs, the generated
cluster's postmaster PID and PIDs returned by that cluster's `pg_stat_activity`.
The fixed `/bin/ps` invocation asks for numeric PID, RSS and cumulative CPU time
for that explicit list. It never lists other processes or reads command lines.
The list is limited to 64 PIDs, output to 8 KiB and each subprocess to one second.
Sampling targets 75 ms between observations; queries and sampling overhead can
make the actual interval longer.

RSS is the sampled sum of resident sets, including shared pages multiple times.
It is not unique physical memory, a hard peak or a quota. CPU is a sampled sum
of cumulative process times after the initial baseline, with newly observed
owned PIDs counted from birth. Short-lived descendants, work after a final
sample, CPU-time rounding and sampler subprocess overhead can be missed.
The reported percent is CPU seconds / workload seconds as a percentage of one
core, not a machine-wide utilization measurement. Setup before the baseline
and graceful cleanup afterward are outside the measured interval.

## Artifact and limits

Only after correctness checks, successful child shutdown and verified removal
of the owned fixture does the proof atomically replace
`.eddington/results/combined-runtime-sample.json` for legacy mode or
`.eddington/results/combined-sql-runtime-sample.json` for SQL mode. Schema2 records
the selected authority mode explicitly. The bounded aggregate artifact
contains no credentials, raw records, public/private names, paths, centers,
database names, PIDs or command lines. A failed run does not publish a new
artifact; an older successful artifact may still exist. Check its timestamp
and the current test result when interpreting it.

The outer test deadline is 75 seconds, with a 25-second workload deadline,
700-query cap and 256 MiB owned-cluster footprint check. The PostgreSQL fixture
uses fsync and synchronous commit, 8 MiB shared buffers, at most 12 connections,
no parallel workers, disabled autovacuum and bounded work/temp/WAL settings.
These deliberately small fixture settings do not describe a deployment policy.
Resource observations remain cooperative; the test installs no OS CPU, memory
or filesystem quota. All owned children and fixture directories have Drop
cleanup on failure, including timeout cancellation.

## Recorded SQL-authority sample

The 25 October run completed in 6.20 seconds, with 127 bounded searches, all
16 jobs, 1,024 public body observations and 322 private raw receipts. It observed
49 searches and private receipt progress during active import leases. Its
aggregate artifact reports:

| Measurement | Observation |
|---|---|
| Material search p95 | 22.87 ms |
| Private context p95 | 0.96 ms |
| Append to polled processed prefix p95 | 1,126.63 ms, including one-second collector polling |
| Maximum observed received minus processed | 70 records |
| Sampled sum of RSS | 278,609,920 bytes, about 265.7 MiB |
| Sampled owned CPU | 4.45 seconds |
| WAL insert-LSN delta | 7,482,272 bytes |

The revised legacy scenario also passes, with 120 searches and 56 searches
during active leases. These runs occurred at different times, including other
owned test work; they are separate observations rather than a controlled
performance comparison. Both verify cleanup before publishing their reports.

This warm synthetic sample provides a reproducible measurement point. It does
not establish galaxy-scale fit, cold-cache cost, an SLA, low-disk recovery,
pressure/backup/temp-spill behavior, full-spool performance, platform acceptance
or performance isolation from unrelated machine activity. Available space is a
volume-wide observation affected by other processes. Compare repeated samples
and larger representative workloads before choosing production budgets.
