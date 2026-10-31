# Bounded durable public ingestion

`edda-ingestion` owns migration 0008, immutable prepared-source references,
source-access state, durable work and attempt/checkpoint history. It reads no
private journals or commander facts. The catalog owns all public merge SQL.
Maintenance commands use explicit operator credentials; the worker defaults to
a verified restricted importer login. Catalog-owned leased merge ports and
ingestion-owned commit fences are tested with that login. See
[SERVICE-ROLES.md](SERVICE-ROLES.md) and [LEASED-IMPORT-PORTS.md](LEASED-IMPORT-PORTS.md).

The executable is `edda-import-work` in the importer package. Registration
requires measured roots and a resource reservation:

```sh
cargo run --quiet -p edda-importer --bin edda-import-work -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/register-token \
  register --extract-dir /path/to/measured-sources/prepared-extract
```

These paths require prior explicit resource configuration, not inferred defaults;
see [ACQUISITION-RESOURCES.md](ACQUISITION-RESOURCES.md). Operator maintenance
also remains under `edda-catalog-cli ingest`:

```sh
cargo run --quiet -p edda-catalog-cli -- ingest migrate
cargo run --quiet -p edda-catalog-cli -- ingest enqueue --request-file request.json
cargo run --quiet -p edda-catalog-cli -- ingest status --limit 20
cargo run --quiet -p edda-importer --bin edda-import-work -- work --max-jobs 1
```

The old catalog `ingest register` alias refuses by default. Its explicit
`--allow-unmeasured-resources-for-development` flag retains isolated legacy
compatibility. It does not remove the SQL admission checks. The catalog
maintenance interface remains an operator boundary; run the worker binary for
default restricted-login verification.

A request document uses exact public system addresses, not a private location:

```json
{
  "systems": ["1419260217731"],
  "tier": "body_materials",
  "priority": 50,
  "reasons": ["operator_public_proof"],
  "policy_version": "bounded-prepared-v1",
  "required_generation": 0,
  "required_revision": 2,
  "required_observed_after": null,
  "retry_seconds": 3600,
  "max_attempts": 2,
  "max_bytes": 1048576,
  "max_bodies": 100
}
```

Equivalent system-set/tier requests coalesce. Newer required generation,
normalizer revision, source freshness, changed policy or tighter budgets fence
old work and reopen it. The generation is a demand/hydration requirement token,
not a claim that the global catalog must already have that number. Coalescing
does not relax an existing freshness or resource requirement. Reason codes and
request documents are bounded. A failed unchanged request stays failed; a new
requirement generation is needed to reopen it.

Registration verifies normalized format, EOF, stream/manifest digests, declared
counts and exact identities before advertising access. The immutable source
reference preserves provider, upstream digest, normalizer revision and original
manifest, including acquisition/window metadata when present. The local path
is separately mutable access metadata, never source identity. Legacy EDSM date
strings use its documented UTC format; unknown times never satisfy freshness.
No downloads, raw gzip traversal, arbitrary gzip offsets or geographic
preparation are started by queue demand.

A source must contain the entire bounded requested system set and satisfy the
tier, revision, freshness and byte/body limits before leasing. Missing source
bytes leave work waiting; waiting does not consume an attempt. Source arrival
wakes waiting work, and bounded worker checks also recover missed wake-ups.
The worker re-verifies pinned bytes before merging. Replaced or missing files
become source-waiting and require verified preparation/registration to recover.

Each claim uses SQL row locking and a monotonically increasing fence. Leases
last at most 300 seconds; the normal worker uses 120 seconds and a 30-second
merge deadline. Operator `work --lease-seconds` accepts 1–300 seconds for
explicit tuning/recovery trials; default remains 120. Claim/retry/recovery and lease changes invalidate catalog
retention guards in the same transaction. No automatic eviction is enabled.

The catalog receives a frozen explicit scope, tier, manifest hash and resource
limits. Coordinate-only jobs do not hydrate bodies. Body-detail jobs do not
hydrate composition; its read status is unhydrated, distinct from eviction.
Body-material jobs also import their required body attributes. Out-of-scope
records are counted as discarded. All normalized bytes still pass checksums
and count validation, even for scoped or unchanged replay.

The nested catalog merge is a savepoint inside the ingestion transaction.
Before committing, the worker checks fence, owner and lease using PostgreSQL
`clock_timestamp()`, then records the checkpoint and completed attempt, and
checks the lease/retry deadlines again after all checkpoint/guard writes. A lost
lease, source error, cancellation or checkpoint failure rolls back public rows,
coverage and generation together. Checkpoints report committed processing,
not present complete coverage; catalog retention/freshness remains separate.
Expired attempts are reclaimed with finite retry/backoff/deadline limits.
Rolling-source omissions never delete permanent identities.

Hard bounds for this path: 64 MiB per prepared extract, 32 MiB per record,
64 source/request systems, 100,000 source/request bodies, two active leases,
five attempts per requirement generation, 128 historical attempts per job,
8,192 work-history rows, 4,096 source references and 4 GiB registered source
bytes. Registry exhaustion pauses admission instead of unbounded growth.
The source files remain operator-owned: `source-missing` refuses an active
lease and marks runnable references waiting before an operator removes bytes;
it never deletes the files. These are small-sample defaults, not measured
full-galaxy capacity or throughput claims. The Rust operator
[storage report](STORAGE-MEASUREMENTS.md) measures retained PostgreSQL costs and
aggregate registered-source declarations without exposing manifests or paths.

`work` defaults to one bounded unit. A process loop accepts explicit finite
job/time/idle limits; Ctrl-C stops taking work and cancels an active transaction.
Crash recovery uses persisted leases rather than process memory. Status reports
operator-only queue states, errors, attempts, fences, leases and checkpoints;
exception bodies, source paths and private payloads are not progress logs.

The disposable-database proof is:

```sh
cargo test -p edda-ingestion --tests -- --include-ignored
```

It verifies duplicate/coalesced requests, inaccessible/freshness-waiting sources,
concurrent unique claims, global lease caps, changed-requirement fencing,
bounded retries, source retirement protection, replaced-source recovery,
scoped tier admission, expired commits after a delayed merge, checkpoint
failure/expiry after nested merge, replay and retained generation rollback.

Actual process interruption/restart is tested separately:

```sh
cargo test -p edda-importer --test recovery -- --ignored
```

It confirms an in-flight checkpoint, sends SIGINT or kills only its test child,
checks rollback, then lets a restarted worker recover through natural lease
expiry/backoff and a newer fence. The worker uses a real restricted login in a
disposable database and refuses operator credentials at default startup.

The bounded [BroadScan operator path](BROAD-SCAN.md) now freezes cache admission,
streams permanent system identities independently of retained detail, commits
bounded staging/progress, and verifies restart-from-zero replay. Its explicit
source, history, byte and deadline caps are not a galaxy-scale throughput proof.
Long scans, renewal, full resource metrics and complete backup/restore acceptance
remain open. Initial resource admission and isolated database restart/crash
proofs exist; the [combined workload sample](COMBINED-WORKLOAD.md) measures warm
synthetic journal/query/import overlap. No live controller was activated.
Ordinary gzip recovery restarts verified extraction from zero. Indexed gzip
versus derived geographic storage remains an unselected, measurement-driven
proposal.

## Operational selection metadata stays private

An extract's full manifest can include a selection center derived from private
commander context, along with input hashes, labels and preparation metadata.
Treat those archives as private operational files. New Unix publication
packages use owner-only directories; existing archives are not automatically
repermissioned. The catalog stores a whitelisted public projection enforced by
migration 0011, and source search output excludes selection geometry/labels.
Complete original manifests stay in ingestion's private source registry and
operator archives; public source hashes and observation identities are retained.
