# S6 bounded query-coverage SQL assignment

Original baseline1d813ca0268a27ebc2cb210daed9b5c6966cb622; original contract
7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5, runtime slice
92a0a7862c92e3ae5c3b3c3fecc3df3074120cfc; dispatch commit is the lead commit containing this brief and
compiled coverage contracts. Reuse existing S checkout, no new checkout. Verify
actual HEAD/dirty inputs and all required ancestors. Preserve S1-S4. Remove only
the previously reported exact import_batch.rs cfg(test) wiring patch if it is now
identical to lead dispatch, then merge dispatch without resetting other work.
Do not implement until the independent coverage contract gate passes and lead
provides its exact SHA/review result.

Objective: implement SELECT-only coverage loading against COVERAGE.md and the
frozen compiled coverage helpers/independent fixture. No new schema, migration,
canonical mapping, source identity/scope, authority, GUC mutation, public API,
retention or market policy. No source scan/real report/private/live data.

Owned files: new crates/edda-galaxy/src/tiered/coverage_io.rs and
coverage_io_tests.rs only. Consume coverage.rs helpers and shared source binding,
accounting/coverage types. Do not edit coverage.rs/contract fixtures/mod/read/markets
or app files. Propose exact lead wiring only. Approved implementation signature:

```rust,ignore
pub(crate) async fn load(
	tx: &mut Transaction<'_, Postgres>,
	world: World,
) -> Result<(IndexCoverage, DetailCoverage)>;
```

The file will be a private child of the lead's coverage module. It may use parent
helpers via super. Require an existing RR/serializable snapshot; do not begin,
commit, rollback or change caller transaction modes/GUCs. Read optional pin once,
validate before SQL key decoding, select at most2 world-scoped keys (or1 pinned
row), bounded UTF-8 byte metadata, existing conversion/membership presence and
witness aggregate. Reuse current helpers; an unsupported schema/version cannot
claim coverage. Escalate any conflict between the compiled helpers and SQL behavior
to lead before changing semantics. Missing/explicit wrong-world keys, corrupt
columns/hash/EOF/witnesses or oversized metadata must not silently substitute a run.
The lead helper applies shared source_outcomes::validate_committed only after
software compatibility. Do not substitute generic Accounting::validate: R24 showed
it accepts impossible combined source-run outcomes even with matching witnesses.

Tests: independent shared fixtures plus owned real PostgreSQL transactions for
unreceipted/partial/complete/index-only-complete, world isolation, two-run ambiguity
and exact pin, bad keys/columns/witnesses and metadata byte caps. Couple actual
synthetic source storage with run progress commits. Prove one old snapshot sees
old data+coverage while a concurrent commit publishes both and a fresh reader sees
the new pair. Test default isolation refusal, READ ONLY and query-role SELECT grants.
Do not replace the end-to-end proof with synthetic counts alone. Application and
market request wrapping remains lead-owned, so supply integration notes/patches.
Include a stored excess index-refusal case with matching witness totals and
complete=false; loading must refuse rather than report partial/complete coverage.

Limits: synthetic records only, <=64 systems/<=2MiB total source values per fixture;
one owned IsolatedPostgres at a time,256MiB periodic allocation,180s per exact test,
<=2MiB retained evidence. Metadata-limit fixture may add one128KiB synthetic
receipt; no unbounded converted copy. Use isolated Cargo target/build outputs to
avoid cross-checkout metadata reuse. Exact named ignored tests only. cargo fmt --all,
focused Clippy-Dwarnings, diff checks; report skipped tests honestly.

Deliver focused commits, baseline/contract ancestry, exact validation commands/
results/resource samples, limitations and proposed wiring. Do not touch active
lead code, original checkout/server, existing data or user sources. Escalate shared
contract/grant/locking changes; no independent decisions on them.
