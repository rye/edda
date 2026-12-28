# Eddington overlay

Read [AGENTS.md](../../../../AGENTS.md) and
[verification routing](../../../../docs/AGENT-CONTEXT.md#verification).
Treat every library crate's public surface as a real library API even though
the workspace produces a CLI. Preserve HTTP/MCP serialization, session
authority, resource budgets, cancellation, ingestion and shutdown semantics.
Domain types should carry validated state, identities and units into core
APIs; free-form text or deliberate wire primitives are fine at appropriate
boundaries. Prefer typed library errors; use erased errors where application
reporting genuinely needs them. Do not introduce generic wrappers without a
real shared contract.

For docs, use `docs/HUMAN-RUSTDOC-REVIEW.md` when present (the checklist
introduced in [#665](https://github.com/rye/edda/issues/665)); otherwise apply
the generic documentation checklist in the skill and report the unavailable
overlay. Assume an Elite Dangerous–literate caller unfamiliar with the crate,
unless the API is generic (then no game familiarity). Public first, private
authored items second. Do not guess or manufacture documentation or examples.

Run in the chosen checkout with the repository's pinned toolchain. The
[reviewer documentation](../../../../edd-api-review/README.md) describes
current supported rules and coverage. For example:

```sh
cargo run --locked -p edd-api-review -- --workspace . --format json
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --format json
cargo run --locked -p edd-api-review -- --workspace . --module edd-galaxy-search::MODULE --format json
cargo run --locked -p edd-api-review -- --workspace . --file edd-galaxy-search/src/lib.rs --format json
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --internal --rule missing-docs --rule missing-examples --format json
cargo clippy --locked -p edd-galaxy-search --lib --message-format=json
```

Replace `MODULE` with the actual reachable path; do not assume the sample
package has that module. Select only supplemental rules for which native
checks do not cover the requested evidence. Use repeated `--rule` and
`--severity RULE=LEVEL` to tune supplemental policy per run; don't modify
workspace lint settings during review. The pinned reviewer currently uses
host targets/default features; check the output status (0 completed, 1
policy errors, 2 failed) and report uncovered configurations, rather than
claiming all feature combinations. The pinned Clippy version does not
recognize `clippy::easy_swappable_parameters`; use custom swappable-argument
findings unless a future toolchain provides equivalent coverage. Human doc
review and safe doctests are separate from missing-example inventory.

Review is read-only with respect to maintained source; Cargo creates build
artifacts. Do not start a server, use a live database, import, deploy, merge
or modify tracked code without separate authorization.
