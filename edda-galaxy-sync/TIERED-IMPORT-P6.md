# P6: source CLI cancellation correction

Lead owner: integration/contracts. Original baseline
1d813ca0268a27ebc2cb210daed9b5c6966cb622; shared contract7a4c3c6; runtime92a0a78;
R17 source gate0259e5d; reviewed integrated candidate3b3e018. This assignment's
commit is the dispatch baseline. Reuse the existing P checkout; preserve P1-P5.
Merge the dispatch commit, verify ancestors/status, preserve any unrelated input.

R18 found a P2: SIGINT/SIGTERM only sets the private Cancel token. SQL batch waits
ignore it and EOF publication can succeed after cancellation. The prior proof
aborts a task, not the CLI token. Original cancellation/atomicity requirements
already prohibit this; identity/schema/coverage/admission contracts do not change.

Objective: make the actual token path interrupt owned SQL waits and refuse batch/
EOF publication after observed cancellation. Preserve the previous committed batch
and checkpoint; use the existing outer transaction and durable recovery rules.
Never manage a server or another process's connection. Cancel only this invocation's
owned futures/connections/readers. Check before committing a batch and publishing
EOF. Once a database commit has actually won a cancellation race, its DB progress
is authoritative and later recovery must repair file publication; do not claim
that a completed commit can be undone. Never return terminal success after token
cancellation has been observed. Terminal repair must also respect cancellation.

Owned files: the existing six P5 engine/bin files only. No shared crates, parser,
preflight, codecs, schema, Cargo/root, ledger, queue, grants or contract changes.
No source/report/live/private input. Root connection/logging/admission behavior,
raw-digest binding, source counts, MARKET->storage->commerce lock order and terminal
SELECT-only checks stay frozen. Escalate any necessary shared change to lead first.

Add a named exact owned proof using <=64 records and <=2 MiB compressed AND decoded
synthetic gzip. Hold MARKET on an independent fixture connection, wait until the
engine blocks in empty market preparation for its final batch, then call the same
Cancel::cancel used by the CLI. Prove prompt error without releasing the lock,
no canonical/commerce/witness/progress batch publication or terminal success,
release the owned lock and successfully recover without duplication. Also cover
cancel before EOF advancement/receipt publication and keep task-abort regression.
Use deterministic barriers or bounded polling, not an unbounded sleep. Test the
signal-token path directly, without sending signals to the user's processes.

Limits: one owned IsolatedPostgres at a time, 256 MiB periodic allocation bound,
240 s per exact proof, synthetic artifacts above bounds, <=2 MiB retained reports.
Use isolated target/build directories to avoid cross-checkout Cargo metadata reuse.
Run exact named P5/P6 tests only; do not rerun inherited 10,050-header fixture.
Run cargo fmt --all and focused Clippy. Record failing unchanged-test pre-fix and
passing post-fix evidence when practical. Deliver focused commits, exact commands/
results/limits and integration notes. No other implementation or new checkout.
