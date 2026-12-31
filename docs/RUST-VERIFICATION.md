# Rust verification parity

## Refactoring verification lanes

CI runs on GitHub-hosted Ubuntu runners. Each job installs a pinned mise
release, checks its SHA-256 digest, and runs `mise install`. That installs the
Rust toolchain, Bun and cargo-nextest versions listed in `mise.toml`, using the
download URLs and checksums recorded in `mise.lock`.

Install the same versions locally from the repository root:

```sh
mise install
(cd apps/edd-ui && bun install --frozen-lockfile)
cargo nextest --version
```

After changing a version in `mise.toml`, run
`mise lock --platform linux-x64,macos-arm64` and commit both files.

Then run the routine checks from the repository root:

```sh
cargo fetch --locked
mise run verify
```

Run `mise run fmt`, `mise run clippy`, `mise run api-review`, or `mise run test` for
individual checks.
The routine task runs the same commands as CI, which can also be run directly
without mise after fetching dependencies:

```sh
cargo fmt --all -- --check
python3 scripts/verify.py fast
```

All workspace packages inherit Clippy's pedantic lints and the lints that
[`Cargo.toml`](../Cargo.toml) names, and the fast lane treats those warnings as
errors. Four of them need a choice:

- Every public type needs `Debug`. Derive it for plain values. For a type that
  holds a connection, a credential, a message payload or journal data, write it by hand,
  show only the fields that are safe in a log, and end with
  `finish_non_exhaustive`.
- An exception to a lint uses `#[expect(..., reason = "...")]`, which reports when
  it is no longer needed. Test modules that several tests share use
  `#![allow(..., reason = "...")]`, because each test needs a different part.
- `map_err(|_| ...)` is refused, because it hides why something failed. Keep the
  cause with `context`, or log it with `edd_pg_session::safe_cause` if the client
  gets a fixed code. If the cause says nothing, or can quote private text, give the
  parameter a name that says so, such as `_elapsed`, `_poisoned` or `_withheld`.
- `unwrap` is refused outside tests. Return an error if the value depends on a file, a
  row or a response. If the program itself guarantees the value, use `expect` and
  say what guarantees it. `clippy.toml` allows `unwrap` in tests. A helper outside a
  `#[test]` function needs the exception at the top of its file.

`clippy::cognitive_complexity` is not part of the gate, and no other complexity is. See
[readability](#readability) for how to find functions that are hard to follow.

Process tests invoke the unified CLI. The harness builds it and sets
`EDDINGTON_TEST_BINARY` for split Cargo build directories. For individual
process tests, build `cargo build -p eddington` first and set this variable
to its absolute path if the test executable lives outside the target directory.

The fast lane uses nextest for ordinary workspace tests and Cargo for workspace
doctests. Both use their default ignored-test selection. To list ordinary
tests without executing them, run `cargo nextest list --workspace --locked --offline`.

Run `python3 scripts/verify.py boundaries` for the checks of the crates' manifests:
which crates may depend on which, and that each crate takes its version, lints and
dependencies from the workspace and uses every dependency it lists. A new
dependency goes into `[workspace.dependencies]` of the root
[`Cargo.toml`](../Cargo.toml) first; crates then name it with `workspace = true`
and add the features and `optional` they need.

Or choose one of these explicit offline lanes:

- `api-review`: the [review of public APIs](#api-review), which fails on a finding
  that nobody has judged.
- `fast`: architecture checks, strict workspace Clippy, the API review, and ordinary
  workspace tests. Ignored database acceptance is not implied by this lane.
- `database`: every test marked `#[ignore]`. These start PostgreSQL servers,
  `eddington` processes or loopback listeners of their own. The lane needs
  PostgreSQL 17 or later with `pg_stat_statements` (the `contrib` package on
  some systems). A missing prerequisite fails the lane rather than skipping it.
- `roles`: starts and stops the named roles, and runs the tunnel role against a
  fake tunnel.
- `platform`: reports the separate manual Windows/TLS acceptance guides and exits
  unsuccessfully. It never claims a platform proof or deploys a binary.

CI runs all of these lanes but `platform`. It splits the database tests over two
jobs with `--partition`, and leaves them out when a pull request changes only
documentation.

A new test that needs PostgreSQL gets `#[ignore = "reason"]`. No list has to name
it. Start its name with `manual_` if it measures something or needs data that only
some computers have: [`.config/nextest.toml`](../.config/nextest.toml) keeps those
out of the lane, and they run only when asked for by name. An example is
`manual_real_public_catalog`, which reads a retained extract and expects `edda-dev`.

Older fixtures use `TestDatabase`, which connects to the server that the `PG*`
variables name. The lane starts a private server for them through the
`edd-test-support` example `verify-postgres`, so they never reach the host's own.
Use the same example for a single test:

```sh
cargo run -p edd-test-support --example verify-postgres --offline -- \
  test --offline -p edd-search --test material_query -- --ignored
```

The metadata check follows workspace normal/build edges, including all target
conditions, and excludes dev dependencies used by test fixtures. Pure components
cannot acquire SQL, HTTP, Tokio, CLI or filesystem infrastructure through another
workspace crate; the collector cannot acquire server/domain dependencies.
This guards package dependencies, not arbitrary filesystem calls inside Rust.

The lane also checks the crates listed in `DATABASE_MODULES` in
[`scripts/verify.py`](../scripts/verify.py), now
`edd-galaxy-sync` and `edd-ingest-api`. Outside its tests, such a crate may use
`sqlx` only in `src/database.rs` and `src/database/`. So a change there needs the crate's database tests, and a change
elsewhere in the crate leaves its SQL as it was.

## API review

```sh
# What CI runs:
python3 scripts/verify.py api-review
cargo run -p edd-api-review
cargo run -p edd-api-review -- -p edd-commander-state
# Only the documentation rules that do not run by default:
cargo run -p edd-api-review -- --rule missing-docs --rule missing-examples
# Undocumented items, including private ones:
cargo run -p edd-api-review -- -p edd-commander-state --internal --rule missing-docs
```

The report reads the compiler's description of every library crate's public
API. The [README](../edd-api-review/README.md) describes the selectors, the JSON
report, severities and exit codes. The report lists each match with its source
line. The README lists all rules, which are mostly from the
[Rust API Guidelines](https://rust-lang.github.io/api-guidelines/checklist.html)
and the [Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines/).
These are some of them:

| Rule | Reports | Often fine when |
|---|---|---|
| `private-fields` | A struct with public fields and public `&mut self` methods, so callers can bypass the methods | The struct is plain data with a convenience method |
| `untyped-json` | A public function that returns `serde_json`'s `Value` or `Map`, or a returned type with one in a public field | The caller only forwards the JSON |
| `swappable-arguments` | Neighboring arguments of the same primitive or string type | Their order is conventional, as in `min, max` |
| `foreign-reexports` | `pub use` of another crate's item | The crate exists to gather other crates |
| `several-paths` | An item that callers can name by more than one path | A published crate keeps an old path for its users |
| `missing-summaries` | Documentation that does not start with a short text | A crate's documentation starts with the title of its README |
| `missing-docs` | An item without documentation text | The name and type say everything |
| `missing-examples` | A crate, function, method, type, trait or macro without a Rust example | An example nearby shows how to use it |

A match is a question for a reviewer, not a defect. CI fails on a match that nobody has
answered. Either change the API, or add the subject to
[`accepted.toml`](../.agents/skills/edd-api-review/references/accepted.toml) with a reason
that you checked in the code. CI also fails on an entry that matches nothing any more, so
remove or rename the entry together with the code. The command alone doesn't fail on a match
unless `--check` or `--severity RULE=error` asks for it. The rules see
only what a crate exports, on this platform with default features, except that
`missing-docs` also sees private items with `--internal`. None sees
`#[doc(hidden)]` items. The design rules do not see trait methods, or JSON inside
a returned type of another crate.

[`edd-api-review`](../edd-api-review/src/main.rs) has one module for each design
rule, and one for the documentation rules. Its
tests run with the workspace tests, against a small sample crate.

The compiler's format is unstable. The report sets `RUSTC_BOOTSTRAP=1` for that
one command, so the Rust version in `mise.toml` can write it without a nightly
toolchain. The version of `rustdoc-types` has to match: if a Rust upgrade
changes the format, these tests fail until `rustdoc-types` is updated too.

The report builds in `target/api-review` of the workspace it reviews, even when
Cargo is configured to use another target directory. The workspace needs the same
`bun install` as the other lanes.

## Readability

```sh
# The functions that are probably the hardest to read, and what could be split off:
cargo run -p edd-readability
cargo run -p edd-readability -- edd-commander/src --limit 5
# Code that rustfmt skipped without a word. The clippy lane runs this:
cargo run -p edd-readability -- --unformatted
```

The first list is a hint for where to look, not a check, and no lane fails for it. The
[README](../edd-readability/README.md) says what the numbers mean. The
[edd-readability skill](../.agents/skills/edd-readability/SKILL.md) describes how to
rewrite such a function.

## Test locations and replaced scripts

Ingestion and MCP unit tests now belong to their application libraries. Use
`cargo test -p edd-ingest-api --lib` and `cargo test -p edd-mcp-server --lib`;
`eddington` subcommands are the actual processes exercised by integration tests.

The `check-private-projection.py`, `check-material-mcp.py` and
`check-mcp-bridge.py` and `check-catalog-sample.py` workflows are replaced by Rust integration tests and
explicit Rust live maintenance command. The mappings below record the important
assertions and workflows before retiring those scripts. Acceptance tests create only generated
disposable databases, scoped test roles, synthetic archives/credentials and
owned child binaries. They do not read live journals, write `edda-dev`, restart
user services, contact source providers or play speech.

Build the `eddington` binary used by process proofs:

```sh
cargo build -p eddington
cargo test -p edd-private-journal --test projection -- --ignored
cargo test -p edd-mcp-server --test commander_catalog -- --ignored
cargo test -p edd-mcp-server --test bridge_protocol
```

Binary discovery reads offline Cargo
metadata, respects the configured target directory and never launches a nested
build or download. The ignored tests require local disposable-database creation
privileges; they accept no caller-selected database/archive destination.

## Assertion mapping

| Retired workflow assertion | Rust evidence |
|---|---|
| Repeat private migration, mixed legacy/batch archives, contiguous checkpoint stops at a gap, retry inserts zero and verifies old prefix | [Private projection test](../edd-private-journal/tests/projection.rs), using the actual `eddington journal-projector` command |
| Arrival of the missing record unlocks buffered later records; source files remain byte-identical | Private projection test compares SQL fact/cursor counts and hashes of enrolled raw archive files |
| Unsigned address and inventory-delta payload are preserved | Private projection test queries PostgreSQL JSON fields, including `18446744073709551615`; every original raw line is compared to `BYTEA` |
| Below-cursor source rewrite fails without changing prior facts/cursor | Private projection test replaces/restores an actual legacy fixture file and runs a new projector process |
| Malformed JSON, CRLF, escaped NUL, literal NUL and enormous numeric JSON literal remain lossless | Private projection test checks exact raw bytes, null text convenience fields only for literal NUL, malformed disposition and preserved PostgreSQL JSON text |
| Follow/restart and exactly-once raw delta | Private projection test runs the actual follow process; [commander/catalog test](../edd-mcp-server/tests/commander_catalog.rs) also follows a movement batch durably written by the actual ingestion API, then verifies repeat projection |
| CLI status uses the contiguous checkpoint; duplicate event IDs are scoped to collector/stream | Private projection test invokes CLI status and mirrors the same event into a distinct stream |
| Invalid digest rejects the source before any new fact; SQL failure on a later row rolls back all rows in that batch and its checkpoint | Private projection test injects an invalid record and a disposable SQL CHECK constraint, then verifies retry after removing each fault |
| Actual API-centered catalog CLI and MCP queries honor old confirmed position, ignore planned jump, preserve source versus receipt ages and return partial provenance | Commander/catalog test starts the actual API with independent collector/reader files and calls both real catalog CLI and MCP binaries |
| Confirmed movement changes the center/empty reason without creating public identities from private coordinates | Commander/catalog test posts through the transport credential, waits for raw mirror follow, checks both query paths and unchanged public count/generation |
| Healthy API without location refuses implicit query; explicit public coordinates still work, including with private API stopped | Commander/catalog test starts a separate empty archive and tests missing center, explicit center and offline private API |
| Actual MCP discovery, case normalization, percentage/distance/provenance, malformed bounds/SQL-like keys/foreign commander fields | Commander/catalog test uses actual MCP JSON-RPC calls; [query test](../edd-mcp-server/tests/search_query.rs) adds filter/cursor schema and generation checks |
| Restricted reader cannot turn off a read-only convention and write; owner credentials fail; private mirror is inaccessible | Commander/catalog test uses an actual restricted login and negative writes/private reads/owner MCP calls; [reader-scope test](../edd-mcp-server/tests/reader_scope.rs) adds dormant column-grant cases |
| Private or unrelated fields from even an authenticated API never enter MCP output/errors; source and receipt ages stay separate | Commander/catalog test includes an adversarial synthetic HTTP response with extra private chat, a target and moving/missing confirmed coordinates |
| Unconfigured catalog is visibly unavailable while private context remains usable; absent demand service does not imply hydration | Commander/catalog test plus [hydration protocol proof](../edd-mcp-server/tests/hydration.rs) for controller rejection/outage/timeout/cancellation |
| Public selection labels/geometry stay private | Commander/catalog test loads a manifest containing synthetic private selection metadata and checks the public result; [manifest privacy test](../edd-catalog/tests/manifest_privacy.rs) verifies the SQL whitelist/CHECK and legacy redaction |

The old material script asserted a universal read-only tool hint. That assertion
is deliberately replaced by `readOnlyHint=false` for search, matching the now
implemented optional background demand side effect. Public SQL remains read-only;
pure lookup hints and side-effect opt-out are tested separately. Retaining the
obsolete hint would contradict the current MCP contract.

## MCP protocol and live-workflow parity

The default-running [bridge protocol proof](../edd-mcp-server/tests/bridge_protocol.rs)
replaces the broad synthetic Python bridge harness. It starts a generated
loopback HTTP/SSE fixture and the real MCP subprocess. It needs no database,
live credential or running ingestion service.

| Former bridge assertion/workflow | Rust evidence |
|---|---|
| Actual stdio initialize/initialized handshake, tools capability, clean JSON-RPC stdout, exact tool inventory and object schemas | Bridge protocol proof uses a bounded wire client against the pinned `rmcp = 3.7.0` server; malformed/non-protocol stdout cannot become a success |
| Tool annotations reflect side effects | Discovery checks `readOnlyHint=false` and `idempotentHint=false` for `search_bodies`, true for pure tools, and `destructiveHint=false` throughout; the obsolete universal live-mode read-only assertion is intentionally corrected |
| No catalog configuration reports `catalog_unavailable`; private context still works | Actual protocol call plus the commander/catalog proof above; no demand server or search call is configured in the live command |
| Unsigned maximum system address and original source/receipt ages survive context projection | Protocol proof checks exact `18446744073709551615`, old source timestamp and separate receipt value |
| Inventory, landed-body basis, unknown landability, mining signal count/evidence, unsupported selected target, incomplete journal coverage and unavailable public enrichment | Actual inventory/body/opportunity MCP calls retain all former assertions, including unknown footfall |
| Private chat, raw signal locations and unrelated fields never appear in tool output or HTTP errors | Adversarial synthetic API values at root/nested levels, unauthorized response containing both private text and the credential, and exact absence checks |
| Fragmented SSE framing, ready cutoff, replay exclusion, duplicate ID suppression and generic chat-event summary | Real HTTP writes fragmented into 17-byte pieces; old/replayed/duplicate bounty events excluded, reward 42 retained, ReceiveText content withheld |
| Honest no-event deadline and lag report | One-second bounded wait returns `deadline` under three seconds; lag returns dropped 3 and `lagged` |
| Invalid event filters/bounds/unknown fields and unsupported tools fail | Wire requests are rejected; invalid waits cause no private HTTP request |
| Redirect, HTTP body, SSE frame and compact-result limits | Additional actual-server tests reject redirected credential forwarding, known/unknown-length JSON over 1 MiB, malformed/missing ready, frames over 1 MiB and compact results over 256 KiB |
| Former `--live` initialize/discover/context/one wait workflow | [Rust example](../edd-mcp-server/examples/check_bridge.rs), using the same [bounded client/summary](../edd-mcp-server/tests/support/bridge_check.rs); its synthetic workflow test verifies exactly one context GET plus one event GET, no writes or extra calls |

The client deliberately speaks newline-delimited JSON-RPC rather than adding a
second SDK dependency. The server continues to use the pinned local rmcp server
implementation. No rmcp client API or undocumented SDK behavior is assumed.
The client's stdout line is capped at 1 MiB, notifications at 32 per request, and
every request/child shutdown has a deadline. Error details and child stderr are
withheld in maintenance output, so raw HTTP error bodies and credentials are not
echoed by the check.

Live access is a separate **explicit command**, never an ignored test. Running
`cargo test -- --include-ignored` cannot launch it. Build the `eddington` binary once,
then run this only when live private reads are intended:

```sh
cargo build -p eddington
cargo run --quiet -p edd-mcp-server --example check_bridge -- \
  --live --reader-token-file .eddington/reader.token \
  --allow-insecure-http --timeout-seconds 5
```

`--live` and an existing `--reader-token-file` are required. There is no collector
credential fallback, token creation, journal write, audio, public query or demand
submission. The command defaults to `http://127.0.0.1:8733`; HTTP requires the
explicit development flag. `--server https://…` supports HTTPS without that flag.
Credentials/query/fragments in URLs fail before startup; redirects are disabled
by the actual bridge. Tokens remain in the bounded local file and child memory.
The wait must be 1–10 seconds, with at most five compact confirmations of
Disembark, Embark, Scan, FSSBodySignals, Docked or Touchdown. The child exits after
that operation; no automatic subscription or continuous listener remains.

Output is one JSON report, capped at 32 KiB, containing a bounded current-system
name/address, processed sequence, source timestamp, transport gap and bounded
event kind/summary/sequence/source timestamps, plus stop reason and drop count.
Coordinates, raw payloads, credentials, arbitrary error bodies and DTO fields are
omitted. No-event output is an empty list with an explicit stop reason. This live
command is tested against synthetic fixtures; it was not run on a private live
session as part of this migration.

## Preserve the disposable-database debugging workflow

The former private script's `--keep-database` option has a test-only equivalent:

```sh
EDDINGTON_KEEP_PRIVATE_TEST_DATABASE=1 cargo test -p edd-private-journal \
  --test projection -- --ignored --nocapture
```

It retains only the newly generated synthetic database and prints its non-secret
name for debugging, on success or a returned test error. The default always
cleans it up. Synthetic archive files and owned children are still cleaned up,
as with the former script; retained SQL is not a new durable archive. Unexpected
panics still use ordinary test cleanup. No option accepts an existing/live
database name. The test makes no live credential or role changes.

## Catalog sample parity

Run `mise run postgres-smoke` from the repository root with PostgreSQL tools
installed to opt in to the catalog CLI smoke test. Routine
verification runs without PostgreSQL. The harness provides its own disposable cluster and
connection settings. The equivalent command without mise is:

```sh
cargo run --locked --offline -p edd-test-support --example verify-postgres -- \
  test --offline -p edd-catalog-cli --test sample_proof -- \
  --ignored --exact actual_cli_sample_retry_failures_and_readonly_public_workflow
```

The old catalog script mixed migration/loading and rollback-only fixture writes
with reads against a caller-selected database, defaulting to `edda-dev`. Those
mutation assertions now run only in generated disposable databases, through the
actual `eddington catalog` command. The explicit public-read workflow is preserved
as a separate Rust maintenance example and never performs those mutations.

```sh
cargo test -p edd-catalog-cli --test sample_proof -- --include-ignored
```

This target has two isolated PostgreSQL tests and one ordinary synthetic input
test. It never selects a live database, loads the operator's existing extract or
contacts a source provider. No Python, `psql` subprocess or regex copy of production
SQL is needed. [Sample proof](../edd-catalog-cli/tests/sample_proof.rs) records
the exact assertions before retirement of `check-catalog-sample.py`:

| Former catalog assertion/workflow | Rust evidence |
|---|---|
| Apply migration twice, load once, repeat load returns `already_loaded=true` without increasing artifact/body/material/observation counts | Actual CLI processes against generated disposable PostgreSQL; counts and public catalog generation stay unchanged on retry |
| Compare every source-reported landable Polonium body/percentage; preserve partial coverage, zero-distance reference and no extra rows | Independently parsed checksum-verified frozen fixture compared by unsigned system address plus body ID, name, percentage and exact distance; actual CLI `--explain` returns a plan |
| Limit1 gives one result and `has_more=true`; unknown material gives empty partial result | Actual CLI search calls preserve both assertions |
| Byte-corrupt extract fails checksum without changing loaded counts | Separate generated source with changed JSONL bytes and original checksum; actual CLI failure checked, all four count categories/generation unchanged |
| Checksum-valid conflicting body ID64 fails, committed counts and previous query results unchanged | Generated second manifest/payload binds existing body identity to a conflicting unsigned address; exact `body address conflict` failure and prior results verified |
| Positive/negative 150 ly boundary, 150.0001 outside point, cube corner outside exact sphere, false/unknown landability and unsigned maximum system identity | Second isolated database imports valid projection/coverage fixtures; actual production CLI query returns exactly the two 150 ly boundary bodies, including `18446744073709551615` |
| Read-only transaction rejects deletion and leaves counts unchanged | Negative DELETE occurs only inside a disposable database READ ONLY transaction, then rollback; no such write is attempted in live-public mode |
| Preserve public result/EXPLAIN artifact and print candidate metadata | Shared [public sample helper](../edd-catalog-cli/tests/support/sample_check.rs) and [explicit Rust example](../edd-catalog-cli/examples/check_sample.rs); synthetic proof verifies artifact round-trip and refusal to overwrite an existing file |
| Useful proof against already prepared public data | Explicit `--live-public` example reads a chosen existing catalog through a required restricted reader; source comparison and query run without migrate/load/seed/DELETE/source download |

[Material query acceptance](../edd-search/tests/material_query.rs) adds
filter/pagination/tie and generation fencing. [Spatial plan acceptance](../edd-search/tests/spatial_plan.rs)
measures selective dense/sparse fixtures with natural plans. The earlier
`manual_real_public_catalog` MCP proof remains separate saved public
evidence; it was not invoked by this migration. Existing historical artifacts
were not overwritten or regenerated.

An operator may explicitly run the following against an existing prepared public
sample. Neither Cargo's default tests nor `--include-ignored` executes this
example's main function:

```sh
cargo run --quiet -p edd-catalog-cli --example check_sample -- \
  --live-public --database edda-dev --reader-user edda_material_reader \
  --extract-dir .eddington/extracts/edsm-center-150ly \
  --center-file .eddington/sources/edsm-center-system.json --radius-ly 150
```

Database, restricted reader, frozen public extract and public coordinate file
are required; no private commander API or implicit live credential is used.
The helper rejects owner/admin/writer credentials and dormant private column
read grants. Connection setup has a three-second deadline, SQL statements have
five seconds and the complete database proof has twenty seconds. It uses the
typed search's repeatable READ ONLY transaction. A stable generation and unchanged
catalog counts are required across the comparison; concurrent public changes
fail the proof rather than producing a false match.

Frozen JSONL is checksum-verified and capped at 32 MiB, 4,096 systems and 100,000 bodies;
manifest/coordinate JSON is capped at 1 MiB. Comparison is intentionally bounded
to 100 matches; narrow the public scope if it does not fit. Output is a JSON summary
of at most 100 candidate identities/names/percentages/distances, capped at 128 KiB.
Names have controls removed and are limited to 128 characters. A complete result
with `EXPLAIN (ANALYZE, BUFFERS)` may be saved with `--output NEW_PATH` (2 MiB cap,
0600 on Unix, existing files refused). Omitting output writes no artifact. The
example was tested through the same helper using generated SQL/reader fixtures;
it was not run against `edda-dev` or another live public catalog here.

## Remaining maintenance migration

The core Python verification scripts have Rust replacements with recorded parity.
Token creation and commander reads now use the Rust commands documented in
[local maintenance](LOCAL-MAINTENANCE.md). The [Rust launcher](LOCAL-LAUNCH.md)
owns local client defaults and process launch; shell files remain minimal
compatibility delegates for existing host configurations. The SQL reader-setup
wrapper was retired in favor of checked Rust `configure-reader`.
The Python cloud/tunnel/voice prototype
is outside this core implementation loop. See [core acceptance](CORE-ACCEPTANCE.md)
for broader requirements; the verification migrations themselves make no
full-history scale, Windows deployment or operational backup/restore claim.
