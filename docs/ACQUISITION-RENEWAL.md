# Explicit renewable acquisition

Migration 29 adds operator-only short-lease renewal for the real BroadScan
command. It keeps the existing 1 GiB artifact, 262,144 record, chunk, detail,
witness and 64 MiB reservation caps. Ordinary extractor/region/register commands
remain finite. No service, source download or live policy is started by migration.

After explicitly placing an immutable artifact beneath the measured source
root and obtaining a fresh resource observation, an operator may add an overall
execution budget to the existing command:

```sh
cargo run --quiet -p edda-importer --bin edda-broad-scan -- \
  --database ISOLATED_OR_REVIEWED_DATABASE run \
  --input /measured/source/artifact.json.gz --artifact-sha256 EXPECTED_SHA256 \
  --output-dir /measured/source/new-report \
  --resource-staging-dir /measured/staging/new-scan \
  --resource-bytes 67108864 --resource-seconds 60 \
  --overall-resource-seconds 14400
```

The overall budget must be at least the short TTL and at most 86,400 seconds.
It is an absolute per-execution deadline, not an inactivity timer. Omitting the
flag preserves the finite TTL and performs no renewal. The example is a command
shape, not evidence that a four-hour workload or a larger source has been run.

The single async operator owns SQL and all temporary chunk entry changes. It
services a half-TTL timer while awaiting the blocking whole-source hash/witness
or parser channel, including producer backpressure, and before bounded merge
phases. The blocking producer only grows the one reserved witness or reads
authenticated source blocks; it cannot publish chunks. Renewal and chunk entry
creation/removal therefore cannot race through separate operator connections.
No implicit renewal occurs inside a merge transaction.

## Frozen commitment and refusal

`begin_renewable_acquisition` and `renew_acquisition` reuse the normal measured
host, canonical target and per-target byte validation. The SQL row adds only a
policy revision, absolute overall deadline, frozen short TTL, latest accepted
observation time and renewal fence. Existing legacy rows remain nonrenewable;
there is no arbitrary history or retained source copy.

Renewal first commits observation invalidation and a fresh measured sample
outside its SQL transaction. Under the resource fence it then requires:

- The same reservation, policy revision, attested host, targets and byte caps.
- A new observation newer than the previous successful renewal, fresh under
  that policy, with sufficient measured headroom and conservative commitments.
- A matching renewal fence and a still-live old lease and overall deadline.
- An extension strictly forward, bounded by the original absolute deadline.

Both new SQL ports are SECURITY INVOKER and require current and session
operator authority before touching resource state. The Rust creation/renewal
entry points enforce the same bounded read-only check before invalidating or
measuring any observation, including an operator session downscoped to a schema
owner. They grant no runtime
capabilities. A bound pre-29 migration assigns only the two newly created ports
to its existing isolated ingestion owner and preserves old ownership/ACLs.
Library creation/renewal requires its own idle connection; SQLx and literal
`BEGIN` are refused before observation using own virtual-transaction metadata.

Monotonic local checks and a terminal flag are shared by every producer clone.
Failure, expiry, cancellation, a dropped renewal future or a late/lost renewal
acknowledgement cannot revive local work. Even if a server extension committed,
the local operation stops when its old lease was observed expired. Source and
selection policy do not refresh on renewal. Each chunk retains its original
catalog/checkpoint CAS, validates the live reservation immediately before
commit, and rolls back together on failure.

Success releases the commitment only after known publication and invalidates the
physical observation. Failures retain it, including expired tokens. Recovery
requires explicit file review, release and fresh observation. A later explicit
zero-replay resume gets a new execution token/fence and its own budget while
preserving the saved artifact, parser, normalized prefix and frozen plan.
Outstanding renewed reservations also prevent quiescent backup capture.

## Bounded acceptance

```sh
cargo test -p edda-importer --test acquisition_renewal -- --ignored
cargo test -p edda-importer --lib renewable_ -- --ignored
cargo test -p edda-runtime --test service_upgrade_review -- --ignored
```

Owned PostgreSQL and synthetic regular files exercise actual two-second leases
across more than four seconds of real BroadScan chunk work, an absolute
three-second cutoff, pressure from an actual owned staging file after renewal,
retained partial progress/token, and explicit same-plan zero replay. Deliberate
fixture-only 350 ms SQL chunk delays make the short-TTL boundary reproducible;
they are not throughput measurements. SQL fences remain unchanged within each
chunk, and renewal and chunk commits have separate transaction IDs.

Additional proofs cover fresh-observation CAS, stale/deleted/legacy/expired
tokens, partial/oversized metadata, same-policy rejection, failed physical
observation invalidation, actual restricted role denial, a successful server
extension with late acknowledgement, blocking-worker and empty-receiver timer
maintenance, and async-owner cancellation of a cloned producer without release.
The bound-profile standalone-migrate test verifies that existing function
ownership and ACLs survive migration 29.
Independent operator, raw-transaction, pressure and dropped-future review is
recorded in [ACQUISITION-RENEWAL-REVIEW.md](ACQUISITION-RENEWAL-REVIEW.md).

These are short controlled correctness samples. Checks cannot interrupt an
already blocked OS read/write/fsync, and observations remain cooperative
headroom accounting rather than quotas. Hours-long stress, larger-source/RSS/
CPU/WAL acceptance, multiple volumes and Windows remain separate work; the
existing caps must not be raised on the strength of these tests.
