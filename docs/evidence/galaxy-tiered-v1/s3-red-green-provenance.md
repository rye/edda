S3 red/green runtime control, captured 2026-11-02 UTC in the existing approved
checkout. Actual starting HEAD was `cf50c14a956822d1eae1ed84727cb2a2ab9c7a66`;
tracked and ordinary untracked inventory was empty before creating evidence.
No implementation or regression-test edit is included in this evidence commit.

[Red transcript](s3-red-control.txt): temporarily installed only `storage.rs` from
`16548fb9c64f8363da653be558ffd45659e4e039`, leaving the S3 regression test fixed.
Cargo exited **101**, running exactly one ignored fixture (0 passed, 1 failed,
30 filtered out; fixture 0.85 seconds). The error is a PostgreSQL lock timeout;
backtrace frames 6–8 identify `Write::root` → `ingest_index_batch_tx` →
`root_exclusion` at the all-new batch call, while another connection holds the
existing detail root. This is a runtime causal failure, not a compilation failure.
The transcript includes the complete temporary `git diff`.

[Green transcript](s3-green-control.txt): restored only `storage.rs` byte-for-byte
from the verified S3 HEAD, verified zero tracked/index diff, and reran the identical
fixture with the unchanged test. Cargo exited **0** (1 passed, no failed/ignored,
30 filtered out; fixture 4.34 seconds). The fixed test proves actual outer commit
under the held root, unchanged retained authority/membership, and continued
retained/repeated-key root exclusion and cancellation safety. Other suites were
not run for this evidence follow-up.

Both runs used exactly:

```sh
RUST_BACKTRACE=1 cargo test -p edda-galaxy --lib tiered::storage::import_storage_tests::import_transaction_composition_and_bulk_index -- --exact --ignored --nocapture --test-threads=1
```

SHA-256 byte identities (also accompanied by Git blob IDs in each transcript):

- Pre-change `storage.rs`: `4067e098272fa720e741c90be77df0a898cccd78aa5be24bfe5bb7060f621b26`.
- S3/restored `storage.rs`: `96754db40aa09002f6e716753f4b5216050f6908fb5a3fb071300fe13001e14c`.
- Fixed `import_storage_tests.rs`, both runs: `2bc28539d7c1f2fceac1735dc3f96a4306ca56c5daaf9fa55656130852095cad`.

To reproduce the controlled source substitution from a clean S3 checkout (with the
owned-fixture authorization and installed PostgreSQL tools), this changes/restores
only that one file and keeps the test fixed even on a failed assertion:

```python
import os, pathlib, subprocess
s = pathlib.Path("crates/edda-galaxy/src/tiered/storage.rs")
t = pathlib.Path("crates/edda-galaxy/src/tiered/import_storage_tests.rs")
def git(*args):
	return subprocess.check_output(["git", *args])
assert git("rev-parse", "HEAD").strip() == b"cf50c14a956822d1eae1ed84727cb2a2ab9c7a66"
assert not git("status", "--porcelain=v1", "--untracked-files=all")
original = git("show", "cf50c14:" + str(s))
fixed_test = git("show", "cf50c14:" + str(t))
assert s.read_bytes() == original and t.read_bytes() == fixed_test
cmd = ["cargo", "test", "-p", "edda-galaxy", "--lib",
	"tiered::storage::import_storage_tests::import_transaction_composition_and_bulk_index",
	"--", "--exact", "--ignored", "--nocapture", "--test-threads=1"]
env = dict(os.environ, RUST_BACKTRACE="1")
try:
	s.write_bytes(git("show", "16548fb:" + str(s)))
	print(git("diff", "--", str(s)).decode())
	assert t.read_bytes() == fixed_test
	assert subprocess.run(cmd, env=env).returncode == 101
finally:
	s.write_bytes(original)
assert not git("diff", "--name-only") and not git("diff", "--cached", "--name-only")
assert t.read_bytes() == fixed_test
assert subprocess.run(cmd, env=env).returncode == 0
assert s.read_bytes() == original and t.read_bytes() == fixed_test
```

The capture harness additionally sampled only this Cargo invocation's descendant
initdb/postmaster processes (via `pgrep -P` and PID-specific `ps`), then walked
metadata only within their generated owned fixture root. It counted allocated
blocks with inode deduplication including directories. One cluster per run was
observed, sequentially: maximum sampled allocated bytes were **41,889,792 red**
and **101,539,840 green**, below 256 MiB; the unchanged test has a 180-second
runtime timeout. These are periodic samples, not a coherent peak or absolute quota.
The green fixture's own final sample was 101,384,192 bytes; the external monitor
sampled a slightly higher transient allocation. Timings include monitoring overhead
and are not a performance/capacity forecast.

Both generated fixture directories were confirmed removed after their respective
process exits; no observed initdb/postmaster PID remained. Red used fixture Drop
cleanup on error; green completed explicit owned stop plus Drop directory cleanup.
Neither run targeted live services, real source, private payloads, or the lead's
preflight. Disk availability was rechecked at approximately 215 GiB.

The transcripts' `Initial status` lines were sampled immediately after opening
their own new output file, so they list that report (and, for green, the preceding
red report). The clean-inventory prerequisite was checked before opening red;
before green, the only input was this task's red transcript. No unexpected input
was removed. Final tracked code/index diffs were empty, and both source/test hashes
were reverified after each run. Only these two transcripts and this note are added.

Transcript SHA-256: red `d1f11081a379cd349f8982aef24f2e6bfb6fee70da95b85332083b3469e3851e`;
green `11f47db239a9042873ef0a599238df4d1907165ddcdf59e5ff3e8b28dc1bade7`.

Whitespace check: default `git diff --cached --check` reports space-before-tab
inside the captured temporary Git diff (context marker space followed by Rust
tabs). These literal transcript bytes are preserved. With only that rule disabled
for this one check, `git -c core.whitespace=-space-before-tab diff --cached --check`
passes; no implementation or test whitespace changed.
