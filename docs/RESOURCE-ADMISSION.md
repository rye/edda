# Resource admission and pressure recovery

Migrations 0020/0021 add explicit resource admission for source registration,
new work/leases, cache demand/background admission and acquisition. Retained
queries and independent journal receipt do not depend on a resource policy.
Nothing configures a live policy, measures a remote host, deletes files or
activates eviction automatically.

## Operator setup

The Rust runtime commands are available under `edda-catalog-cli runtime`:

```sh
cargo run --quiet -p edda-catalog-cli -- runtime resource-host
cargo run --quiet -p edda-catalog-cli -- runtime resource-configure --policy-file resource-policy.json
cargo run --quiet -p edda-catalog-cli -- runtime resource-observe
cargo run --quiet -p edda-catalog-cli -- runtime resource-status
```

These are explicit setup operations for an already selected dedicated database.
`resource-host` reports local PostgreSQL identity for the operator's attestation.
The policy has no defaults and rejects unknown fields. All these fields are
required; production budgets must be chosen from measurements:

| Fields | Meaning and bounds |
|---|---|
| `max_database_bytes`, `high_percent`, `low_percent` | Database allocation ceiling (1 MiB–1 TiB), high watermark 2–99%, low watermark 1% through high minus one |
| `max_source_bytes`, `max_staging_bytes` | Finite file-tree byte ceilings, at most 1 TiB and 64 GiB respectively |
| `min_free_bytes`, `wal_temp_backup_reserve_bytes` | Required actual filesystem availability plus explicit reserve; each at most 1 TiB |
| `database_growth_factor` | Conservative projected database growth multiplier, 1–128 |
| `max_acquisition_bytes`, `max_reservations` | Each acquisition at most 64 MiB; at most two outstanding commitments |
| `observation_max_age_seconds`, `max_tree_entries` | Freshness 1–300 seconds; bounded source/staging traversal of at most 100,000 entries |
| `source_root`, `staging_root`, `pg_data_directory` | Existing canonical absolute paths, disjoint and on the attested device |
| `pg_system_identifier`, `volume_device` | Exact bounded numeric identities returned by host inspection |
| `same_host_untunneled_unix_socket` | Explicit `true` operator attestation; a Unix socket path alone does not prove locality |

Observation verifies the server system identifier/data directory and every used
tablespace's device. It refuses TCP/remote PostgreSQL, cross-volume roots,
symlinks, unsupported entries, changed roots or an overlarge tree. It measures
source/staging file bytes and available filesystem space, and SQL measures
actual database allocation. The observer invalidates the previous sample in a
committed transaction **before** filesystem I/O, so a failed measurement cannot
leave an earlier usable sample. Policy replacement likewise invalidates it and
refuses outstanding acquisition commitments.

## Admission and hysteresis

Check an import estimate against current admission evidence:

```sh
cargo run --quiet -p edda-catalog-cli -- runtime import-readiness \
  --database-growth-bytes 1048576 --source-growth-bytes 0 --staging-growth-bytes 262144
```

Supply all three additional byte estimates. Use zero only when no growth is
expected for that resource. The JSON status is `ready`, `over_budget`, or
`insufficient_evidence`. The report is advisory and reserves no capacity.
Runtime admission and write-time budget checks still apply.

Unknown, unconfigured, stale, invalid or pre-restart samples deny new resource
work. Pressure, insufficient projected space and expired unresolved acquisition
commitments also deny it. The SQL gate repeats checks for direct runtime callers;
an application preflight is not sufficient authority. Already leased completion,
expiry and explicit recovery remain possible. Missing resource readiness makes
the cache HTTP readiness endpoint return 503 while liveness remains available.

Only a committed fresh observation changes the durable pressure latch. Reaching
the high database watermark latches pressure; it stays latched until a fresh
observation is at or below the low watermark and other pressure has cleared.
A live high-watermark check can refuse admission even before a new observation.
The implementation does not raise after an update and claim the rolled-back
update persisted.

Restricted workers now return a bounded `state=idle`, `resource_paused=true`,
`lease_acquired=false` result with a fixed resource reason when admission is
unavailable. The normal finite idle/time/job budgets still apply; `--max-jobs 1`
reports idle and exits. A running worker can resume without restart when a fresh
operator observation admits work before those budgets expire. Workers do not
measure the filesystem, refresh stale observations, clear latches, release
reservations or delete input automatically.

The preflight shares the claim transaction's existing admission lock. Expired
lease fencing and interest maintenance remain possible while new leases pause.
The unchanged SQL trigger remains the final gate against direct callers and
pressure that changes after preflight. An exact recognized trigger refusal rolls
back the claim before returning idle; unrelated SQL/auth/connection errors still
propagate. No new attempt or lease is acquired on a resource pause. Existing
explicit operator/development exceptions remain unchanged.

Admission includes conservative pending-job and acquisition commitments. Cache
also accounts for frozen active intent and background slots; a bound job can
be counted twice deliberately. Database growth uses the configured multiplier,
and source/staging headroom includes its commitments. These are admission
estimates, not measurements of allocated memory or an entitlement to space.
The [storage report](STORAGE-MEASUREMENTS.md) separately explains retained
heap/index and source-declaration measurements.

## Watermark plans and acquisition recovery

`cache watermark-plan` accepts explicit bounded system IDs, detail tier and row
limit. It saves a guarded dry run with an advisory target to the low watermark.
It never executes deletion automatically. Normal saved-plan execution still
requires explicit eviction permission, unchanged generation/protection and
eligible detail; permanent identities, coordinates, pins and leases survive.
Removing rows does not establish recovered filesystem bytes. Measure again
before treating space as available.

Acquisition and registration bind one finite SQL reservation to canonical
source/staging targets. See [ACQUISITION-RESOURCES.md](ACQUISITION-RESOURCES.md)
for command flags, publication checks and staging ownership. Success releases
the commitment and invalidates observation. Error, cancellation, expiry or
process death retains it because partially published bytes may still exist.
An operator must inspect the operation's known files before recovery:

```sh
cargo run --quiet -p edda-catalog-cli -- runtime resource-reservations
cargo run --quiet -p edda-catalog-cli -- runtime resource-release --reservation-id RESERVATION_UUID
cargo run --quiet -p edda-catalog-cli -- runtime resource-observe
```

Listing is bounded to two records and omits paths/manifests. Release deletes no
files and requires a fresh observation afterward. Migration 29 supports
operator-only explicit BroadScan renewal under a frozen absolute execution
deadline; see [ACQUISITION-RENEWAL.md](ACQUISITION-RENEWAL.md). Finite commands
do not enable it automatically. No automatic directory sweep or live policy
activation is implied.

## Evidence and limits

```sh
cargo test -p edda-cache --test resources --test http -- --include-ignored
cargo test -p edda-runtime --test resources -- --include-ignored
cargo test -p edda-importer --test acquisition -- --include-ignored
```

Tests use disposable databases, generated roots and synthetic sources. They
exercise missing/stale policy, host/volume/path checks, budgets and unresolved
commitments, direct-SQL gates, high/low hysteresis, guard-safe dry runs, failed
measurement invalidation, readiness recovery and transactional registration.
Consult the test inventory if a named target changes during integration.

This is a cooperative same-host/same-volume first slice. Filesystem observation
is advisory against unrelated processes; it is not a filesystem quota. WAL,
temporary and backup headroom is reserved rather than continuously measured.
Checks cannot preempt an already blocked OS read/write/fsync. Aggregate RSS,
CPU, throughput, multi-volume/remote accounting and full pressure recovery
under concurrent journal/query/import workloads still need acceptance. No
small-sample policy or row count establishes galaxy-wide capacity.

A bounded concurrent source-budget proof now verifies actual restricted-worker
idling while SQL API receipt and public queries continue. It allocates only an
owned 20 MiB padding file against a fixed source ceiling of existing bytes plus
16 MiB, then removes only that file and takes a fresh observation. The same
worker completes one fenced attempt. Existing public identities, prepared source
hashes and exact private counts survive. A real final-trigger race rolls back
both an injected observation invalidation and the claim; an unrelated trigger
error is not converted into idle. A separate real lease-expiry case confirms
maintenance fencing continues during pause and rejects the expired writer.
See [combined evidence](COMBINED-WORKLOAD.md). This is source-budget pressure,
not physical ENOSPC, WAL/temp exhaustion or representative aggregate pressure.
