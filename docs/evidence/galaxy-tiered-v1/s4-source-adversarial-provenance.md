S4 focused combined source-batch acceptance (synthetic only).

Started clean at `7ad5bb6eed66e825d565a482cd35f08264546c2c`. Merged dispatch
`0df038a7d7828006df3f1ad8e56036af50e1bdba` without conflicts, producing
`56adb5f7a8fcd7e25c10f0d432fd9c94b285875f`. Verified ancestors 1d813ca,
7a4c3c6, 92a0a78, 79c3605, e188b1b and 0259e5d. S1–S3 and the red/green
evidence remain ancestors. No other checkout, source process, real artifact,
private payload or live service was accessed.

[Captured named-fixture transcript](s4-source-adversarial.txt) contains the exact
command, source hashes, per-batch allocations, final result and owned cleanup.

```sh
cargo test -p edda-galaxy --lib tiered::storage::import_batch::adversarial_tests::source_batches_split_reconcile_and_publish_atomically -- --exact --ignored --nocapture --test-threads=1
```

Result: exit 0; **1 passed, 0 failed, 0 ignored, 40 filtered out**; 85.50 seconds
inside the fixture's 240-second timeout (87.985 seconds with compile/monitoring).
No other fixture was run as part of final validation. Before the final capture,
an earlier complete version passed, and two development attempts correctly failed
on fixture-only setup mistakes (multi-statement prepared SQL and an insufficient
free-space margin charge). They were corrected only in the new test; no runtime
implementation defect or implementation edit was needed.

Concrete acceptance assertions:

- Eight source commits create 1,024 retained regional systems, plus one index-only
  system. The first call has 129 records; later calls have at most 128. Every
  source invocation asserts 1–1,024 complete records and serialized input <=8 MiB.
  Systems vary Y while actual X/Z stays in region 18. No private writer seeds the
  leaf; all systems enter through the typed combined SourceWrite boundary.
- Three seed witnesses derive complete nested bodies/stations, parents, materials,
  extensions and commerce from the shared semantic fixture. Unknown exponent and
  arbitrary-precision values are checked against their source-adapted first read.
  After unpacking the full 1,024-member leaf, a fourth witness forces an actual
  count split into depth-1 leaves at 1,025 members. The old root becomes internal.
- Every retained tree and its external metadata is compared to an input-derived
  expected aggregate. SQL assert_chunk guards run for every chunk; membership
  sets/counts are exact, no system appears twice, leaf bounds/addresses/depths
  match Cell, and logical/encoded envelope limits hold. Deferred FKs validate,
  including complete station-to-body parent rows. The index-only system has no
  invented detail tree. The old EDDN system projection remains empty.
- The facade owns real REPEATABLE READ requests paused between membership lookup
  and retrieval while another connection unpacks, splits, moves/unpacks and packs.
  Each paused reader equals its previous whole committed SystemRead; subsequent
  reads equal the expected new aggregate and geometry.
- A trigger gates the actual internal-node INSERT after old unpacked authority is
  removed. The blocked writer is tied to the owned locker's PID. Concurrent reads
  remain available; an independent root lock attempt is excluded. Dropping the
  pending combined write rolls back its index/replacement; checkpoint 8 and all
  1,024 previous trees survive. The later successful split commits checkpoint 9.
- Repeated source entries move one witness through Y=-2048 and Y=4096 with newer
  source clocks. Stale Y=-4096 loses both within that batch and on replay across a
  later batch. Older temperature 120.5 cannot replace retained 150.5; omitted
  bodies/station/parent and station extensions survive. Unknown partial-object
  history preserves both the old kept member and the stale record's added member.
- Every combined call follows empty market preparation/admission, exactly one
  source storage call, actual commerce when present, then checkpoint/outer commit.
  A fully staged rollback includes a fifth market-bearing witness: five heads are
  visible inside the transaction, four outside; rollback removes its directory,
  membership and market while preserving checkpoint 9. Final state is 1,026
  directory rows, 1,025 detail memberships, four exact source-derived commodity
  histories and checkpoint 11, with no old EDDN projection growth.

The fixture is one IsolatedPostgres cluster. External market file charges are
known empty by construction; other bytes conservatively include the entire owned
cluster plus the fixed 20 GiB margin. Actual temporary-volume free space is read
with df; no unknown production charge is assumed zero. Storage calls sample the
fixture bound every 200 ms while pending, with additional phase checks. The
capture monitor examines only its Cargo descendants and metadata in the generated
owned root, deduplicating allocated blocks/inodes and counting directories.
Maximum sampled allocation: **115,261,440 bytes**; maximum sampled logical file
bytes: **111,635,385**; 203 external samples, all below 256 MiB. These are periodic
samples, not a coherent peak, absolute quota, physical churn estimate or source
capacity forecast. The generated root was confirmed removed; no observed
initdb/postmaster PID remained. Fresh shared-volume free space was about 214 GiB.

Focused static validation on the final source passed (exit 0):

```sh
cargo clippy -p edda-galaxy --all-targets -- -D warnings
cargo fmt --all -- --check
git diff --check
```

Clippy compiles existing targets; it does not establish their unrun fixtures as
passed. This test uses a fixture checkpoint marker, not the production importer,
deferral/recovery engine or EOF protocol. It does not establish role/HTTP/MCP
acceptance, production accounting, migration/cutover or full V1 acceptance.
No contract deviation is proposed.

Integration: commit only the new test and focused evidence. Validation used this
exact uncommitted addition at the end of import_batch.rs; the lead owns wiring:

```rust
#[cfg(test)]
#[path = "source_batch_adversarial_tests.rs"]
mod adversarial_tests;
```

There is one separating blank line before this addition. No storage.rs, adapter,
read, market, schema, migration, contract or public API change is part of S4.

Transcript SHA-256: `1f911fe5e18a6f38143bd7df51120e3b195fb994d2c78eb3461b7460e4ad45a1`.
