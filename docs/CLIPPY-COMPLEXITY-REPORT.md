# Cognitive-complexity report

This report runs Clippy's `cognitive_complexity` lint alongside the existing
pedantic checks. The lint remains advisory. The default
threshold is 25, and no `clippy.toml` overrides it.

## Reproduce

From the repository root, after `bun install --frozen-lockfile` in
`apps/edd-ui` (the `edd-ui` build script needs it, as described in
[Rust verification](RUST-VERIFICATION.md)):

```sh
cargo clippy --workspace --all-targets --locked -- \
	-W clippy::pedantic -W clippy::cognitive_complexity
```

The command needs no database or service. Add `--message-format=json` to
collect the diagnostics for sorting.

## Coverage

- Commit `1d623d76a7afd0ab9efedca28f68fa97267c7e4e`, Rust 1.100.0
  (the `mise.toml` version), macOS `aarch64-apple-darwin`, default features.
- The pass checked all 43 workspace packages: 42 libraries in normal and test
  mode, 152 test targets, 5 examples and the `eddington` binary. It exited 0.
- All 38 diagnostics were `cognitive_complexity`. No other pedantic warning
  remains. Counting each function once by its source location gives 28
  distinct functions.
- Code behind `cfg(windows)`, `cfg(target_os = "linux")` and other non-macOS
  conditions was not compiled. That includes parts of `edd-collector`,
  `edd-files`, `edd-events-client` audio and the platform branches in
  `edd-galaxy-sync`, `edd-commander` and `edd-pg-session`. CI's Ubuntu Clippy
  pass checks the Linux branches with pedantic only. The Windows CI job
  builds the collector without running Clippy.
- Panic review covered only the ten production functions below. It is not a
  workspace-wide panic audit. The non-Unix branch of `audit` was excluded.
  Line references use the commit above.

## Production findings, by priority

Ten production functions exceed 25. Most already carry a scoped
`too_many_lines` expectation explaining why one transaction or loop keeps its
steps together. Score is Clippy's cognitive complexity.

| Priority | Score | Function | Assessment |
|---|---:|---|---|
| 1 | 56 | [`dispatch`](../edd-galaxy-sync/src/cli.rs#L454) | Contains the one reachable panic found (below). The dispatch function could hand each subcommand to its own function. |
| 2 | 75 | [`load_extract_inner`](../edd-catalog/src/lib.rs#L204) | Highest production score. Manifest and quarantine validation, coverage classification and SQL writes share one function. Splitting validation from the transaction would let it be tested without PostgreSQL. |
| 3 | 55 | [`audit`](../edd-commander/src/backup.rs#L409) | Backup audit runs several independent consistency checks in sequence. Separate check functions would make each failure testable on its own. |
| 4 | 43 | [`configure_roles_checked`](../edd-runtime/src/roles.rs#L511) | Ordered preflight, migration, grant and postflight steps. Refactor only when touching it. |
| 4 | 36 | [`admit`](../edd-cache/src/store/demand.rs#L74) | Ordered demand transaction. Refactor only when touching it. |
| 4 | 32 | [`project_spool`](../edd-galaxy-sync/src/lib.rs#L492) | Ordered projection, durability and ACK loop. Refactor only when touching it. |
| 4 | 31 | [`tick`](../edd-cache/src/store/controller.rs#L14) | Ordered controller transaction. Refactor only when touching it. |
| 4 | 27 | [`claim_outcome`](../edd-ingestion/src/work.rs#L190) | Slightly over the threshold. No action. |
| 4 | 26 | [`run_on`](../edd-galaxy-sync/src/replay.rs#L668) | Slightly over the threshold. No action. |
| 5 | 29 | [`answer`](../edd-ingest-api/src/galaxy/typed.rs#L32) | Score comes from a local macro expanded once per query kind in a flat `match`. No action. |

### Panic reachability

One panic is reachable from user input. In `edd-galaxy-sync`, the top-level
`--coverage-detail` option is `Option<Vec<f64>>` with `num_args = 3`
([`cli.rs#L45-L47`](../edd-galaxy-sync/src/cli.rs#L45-L47)). Clap's default
action for a `Vec` appends, so repeating the option collects six values.
`dispatch` then panics at
[`cli.rs#L507`](../edd-galaxy-sync/src/cli.rs#L507) with "clap requires three
values" instead of printing a usage error. Every subcommand except `listen`
reaches that line before doing any work, so the impact is an abrupt exit, not
partial state. A standalone program using clap 4.6.7 with the same argument
attributes parsed one occurrence as 3 values and two occurrences as 6.
Proposal: declare the option with `ArgAction::Set` so clap rejects a repeat,
or return an error instead of calling `expect`.

The other panic sites depend on local invariants and SQL result shapes.

- `load_extract_inner`: `as_array_mut().unwrap()` acts on coverage reasons that
  [`coverage::classify`](../edd-catalog/src/coverage.rs#L18) always builds as
  JSON arrays. `families.as_array().unwrap()` follows
  [`projection::families`](../edd-catalog/src/projection.rs#L17), which
  returns an array or an error. `body_records.get(..).unwrap()` and
  `game_body_id.unwrap()` run only over bodies that were added to both maps
  because they had a game body ID.
- `audit`: `as_object_mut().unwrap()` acts on serialized `RecordMetadata`
  structs, which are always JSON objects. `extents[0]` is checked after
  `extents.len() == 1`. Its `row.get` calls would panic only if the SQL column
  names or types drift from the code, not on archive or user input.
- `admit` and `claim_outcome` also use `row.get` on their own queries. A
  mismatch in a column name or type could cause a panic.
- `dispatch`: `expect("listen subcommand")` runs inside the `Command::Listen`
  branch. `plan["artifacts"].as_array().unwrap()` reads an array the same
  function just built.
- `run_on`: `selected[0]` indexes a chunk from `slice::chunks`, which never
  yields an empty chunk.

## Test-only findings

Eighteen functions are integration tests, test support modules, or
`#[cfg(test)]` modules included by path such as
`edd-ingest-api/src/market_context_index_tests.rs`. Their complexity
comes from long end-to-end proofs with intermediate assertions. The largest are
`edd-commander/tests/processed_read.rs` (81),
`market_context_index_tests.rs` (80) and
`edd-galaxy-contract/tests/market_sql.rs` (73). They need no lint-driven
refactoring; split them only when a failing proof becomes hard to diagnose.
