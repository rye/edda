# Resource admission for acquisition and registration

The default `edda-importer`, `edda-region-prepare` and `edda-import-work register`
paths require an explicit resource policy, verified same-host PostgreSQL/volume
identity, fresh physical observation and a finite acquisition reservation before
source processing. No policy, host attestation, directory, credential or running
service is installed or inferred by these commands.

The operator configures measured source/staging roots and records a fresh
observation through the runtime resource commands. Source publication must be
beneath the source root, and `--resource-staging-dir` must be a new directory
beneath the staging root. Targets must be absolute normalized paths: parent
traversal, escape through symlinks and unmeasured volumes fail. The application
uses the reservation's canonical targets for actual I/O. Existing staging or
output directories are refused; a failed CREATE never grants cleanup ownership
over an existing directory. macOS/Linux publication uses the shared atomic
no-replace operation, so a target created after the existence check also survives.
Symlink-aware absence checks refuse dangling targets. Native Windows publication
durability remains separate acceptance; measured-resource operation is the
attested Unix/local-volume first slice.

For a configured test/deployment environment, the normal extraction shape is:

```sh
cargo run --quiet -p edda-importer -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/extract-work \
  --resource-bytes 67108864 --resource-seconds 60 \
  --source spansh --input /path/to/existing-public-artifact.json.gz \
  --center-file /path/to/frozen-center.json --radius-ly 150 \
  --output-dir /path/to/measured-sources/prepared-extract
```

The paths above are placeholders for already configured roots. The command reads
an existing input; it performs no source download. A new acquisition reservation
defaults to 64 MiB for each source/staging target and a 60-second cooperative
deadline. Policy can impose a lower cap. Guarded extraction clamps the old
128 MiB output default to the reservation; actual output and metadata bytes must
fit together. Region preparation counts raw responses, normalized extracts and
metadata against one cumulative stage budget. Both paths revalidate actual
bounded tree sizes, policy revision, server identity and SQL reservation before
the final atomic rename. Successful publication releases the reservation and
invalidates the physical observation; another acquisition needs fresh observation.

Public region preparation uses the same resource flags:

```sh
cargo run --quiet -p edda-importer --bin edda-region-prepare -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/region-work \
  --resource-bytes 67108864 --resource-seconds 120 \
  --center-system 'HIP 76875' --radius-ly 30 --max-systems 24 \
  --output-dir /path/to/measured-sources/region
```

HTTP requests, rate-limit sleeps, bounded response reads, local parser reads and
record/body processing check the cooperative deadline. Requests cannot outlive
the region acquisition deadline. Redirects/retries stay disabled. Source URL
overrides require HTTPS; an explicit loopback HTTP development transport flag is
available for fixtures and does not bypass resource checks. Per-adapter mapping
revisions, capability/container metadata and partial-coverage statements remain
unchanged. Owner-only staging/publication directories retain private selection
metadata; nothing is promoted into the public catalog by preparation.

For registration, the prepared source must already be beneath the measured
source root. Its contents are checked for regular files and bounded usage before
inspection; symlinked manifest/JSONL files are refused. Streaming inspection checks
the reservation while validating checksums, counts and source scope. The guarded
registration API binds that inspected directory to the reservation target and
validates again inside the owning SQL transaction immediately before commit:

```sh
cargo run --quiet -p edda-importer --bin edda-import-work -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/register-token \
  --resource-bytes 67108864 --resource-seconds 60 \
  register --extract-dir /path/to/measured-sources/prepared-extract
```

Registration creates no staging files; its staging target binds the token to the
attested staging root. This private metadata operation does not merge public
facts. The existing worker login verification and fixed search path are retained.
Low-level legacy library/operator APIs remain explicit maintenance composition
points; they do not acquire resource reservations automatically.

## Failure and recovery

Owned unpublished staging is removed on ordinary errors when possible. Every
error, cancellation or process drop conservatively retains its SQL reservation;
neither deadline expiry nor a failed cleanup silently returns committed capacity.
The operator diagnostic prints the non-secret reservation ID. An error after a
rename or uncertain SQL commit also retains the reservation: inspect publication
and staging before deciding that capacity is safe to release.

After reviewing/cleaning only the operation's known files, the operator can list
and explicitly release its reservation, then measure again:

```sh
cargo run --quiet -p edda-catalog-cli -- --database edda-dev runtime resource-reservations
cargo run --quiet -p edda-catalog-cli -- --database edda-dev runtime resource-release --reservation-id RESERVATION_UUID
cargo run --quiet -p edda-catalog-cli -- --database edda-dev runtime resource-observe
```

These recovery commands are documentation, not actions performed by the tests.
Expired retained reservations keep admission blocked until reviewed/released.
No automatic file deletion, database shrink estimate or eviction is introduced.

`--allow-unmeasured-resources-for-development` is a deliberate isolated-development
application bypass. It restores the pure extractor's historical local-file
behavior and does not connect to the resource database for extraction/preparation.
For Register it skips application path/reservation checks; SQL's resource
admission still applies. It never implicitly enables itself or grants worker
credentials. Pure library extraction remains usable without SQL for controlled
embedding and tests; callers that need measured publication must use the guarded
application path.

## Acceptance and limits

```sh
cargo test -p edda-importer --test acquisition -- --include-ignored
cargo test -p edda-importer --lib
```

The four acquisition tests use generated disposable databases, operator-created
synthetic resource roots, synthetic source files and loopback HTTP fixtures. They
verify missing/stale policy refusal before content I/O, success release plus
observation invalidation, byte limits, path/traversal/symlink rejection, existing
stage ownership, explicit development behavior, HTTP timeout, failed database
postflight, callback checks inside reads and transactional Register expiry rollback
with the reservation retained. The tests make no live configuration, provider
request, source download, credential or service changes.

The [combined OS-write-failure proof](COMBINED-WORKLOAD.md) additionally applies
an 8 KiB file-size limit only to an owned extractor child, causing a real `EFBIG`
write error while the SQL API/collector and public reader remain usable. Failed
staging is removed, no source is published/registered, and the exact acquisition
reservation is retained. Explicit release/fresh observation/retry produces a
complete source; explicit registration and one restricted import then succeed
without duplicating private facts. This is not host ENOSPC or fsync/power-loss
acceptance and changes no production resource setting.

These extractor, region-preparation and registration commands retain a finite
1–300 second TTL. BroadScan separately provides durable chunk progress and
explicit opt-in renewal with an absolute execution budget; see
[ACQUISITION-RENEWAL.md](ACQUISITION-RENEWAL.md). Renewal does not raise its
existing input/row/byte caps or certify hours-long full-dump acceptance.
Checks are cooperative and
cannot preempt an already blocked OS read, write or fsync. A forced termination
keeps the commitment for recovery. These bounds do not constitute measured
aggregate RSS/CPU limits, galaxy-scale throughput acceptance or crash/backup
recovery certification.
