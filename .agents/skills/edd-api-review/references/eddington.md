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

For docs, use the checklist in `docs/HUMAN-RUSTDOC-REVIEW.md` from the
repository root. If the checkout does not have it, apply the generic
documentation questions in the skill and say so. Assume an Elite
Dangerous–literate caller unfamiliar with the crate, unless the API is
generic (then no game familiarity). Public first, private authored items
second. Do not guess or manufacture documentation or examples.

Run in the chosen checkout with the repository's pinned toolchain. The
[reviewer documentation](../../../../edd-api-review/README.md) describes
current supported rules and coverage. For example:

```sh
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --accepted .agents/skills/edd-api-review/references/accepted.toml --format json
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --module edd-galaxy-search::boxel_estimate --accepted .agents/skills/edd-api-review/references/accepted.toml --format json
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --file edd-galaxy-search/src/lib.rs --accepted .agents/skills/edd-api-review/references/accepted.toml --format json
# Documentation reviews only:
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --internal --rule missing-docs --rule missing-examples --format json
cargo clippy --locked -p edd-galaxy-search --lib --message-format=json
```

CI runs `python3 scripts/verify.py api-review`: the default rules on every library, with
`--check` and that list. So each new finding needs a change or an entry with a checked
reason in the same pull request, and an entry goes away together with its finding.

Text with a few values is often private in the applications, so add `--internal`
for a design review of `edd-ingest-api`, `edd-galaxy-sync` or `edd-mcp-server`. Give
such values an enum whose names are the stored or sent ones: `sqlx::Type` with
`type_name = "text"` for a column, read with `try_get` so that an unknown value is
an error, and `Serialize` for an answer. Test that the text stays the same.

Those enums are only for values that Eddington itself defines, such as its states,
kinds and file formats. The game, EDDN, Spansh and EDSM add ships, materials,
commodities, modules, services, station and body types, ranks and event kinds with
any update, and nobody announces them. For such a value:

- Keep the text that the source gave. `edd_galaxy_model::vocabulary::Code` is the
  pattern: `Known` for a value in the vocabulary, `New` with the text for any other, and
  a store gives the new one a code. Use an enum only for the values that the program
  acts on, next to a case for the rest.
- An unknown value costs at most that value. It must not refuse the event, message,
  system or file around it, or stop an import, a queue or a checkpoint.
- Do not use `deny_unknown_fields` on what a source sends. Compare versions of the game
  or of a format with "at least", and hold what can't be read yet instead of dropping it.
- Let a request name a value that only the store knows, as `edd_galaxy_search` does.
- Test with an invented value, such as `NewThing`.

`closed-values` lists the enums that would refuse one. Find out who writes the data of
each.

In the JSON report, `declaration` shows the item, and `returned_by` the
functions that return a type with JSON in it. Types that callers only pass in are
not reported. `callers` lists the files of other packages that seem to use an item.
Find the rest, and earlier changes, with:

```sh
git grep -n edd_galaxy_search -- '*.rs' ':!edd-galaxy-search' ':!*tests*'
git log --oneline -20 -- edd-galaxy-search/src
```

Follow HTTP and MCP answers to the dashboard in `apps/edd-ui`.

Keep `-p` with `--module` and `--file`. Without it, the reviewer compiles every
library, including `edd-ui`, whose build needs Bun and the installed dashboard
dependencies. A review of the whole workspace needs them too:

```sh
(cd apps/edd-ui && bun install --frozen-lockfile)
cargo run --locked -p edd-api-review -- --workspace . --accepted .agents/skills/edd-api-review/references/accepted.toml --format json
```

`--module` takes a public module, or also a private one with `--internal`.
For a design review, use the default rules. Use repeated `--rule` and
`--severity RULE=LEVEL` to tune supplemental policy per run; don't modify
workspace lint settings during review. The pinned reviewer currently uses host targets and the
features that the workspace switches on;
check the output status (0 completed, 1 policy errors, 2 failed) and report
uncovered configurations, rather than claiming all feature combinations.
Clippy has no lint for swappable arguments, so use the supplemental findings.
Functions with more than three `bool` parameters are left to
`clippy::fn_params_excessive_bools`, which the workspace's pedantic lints
already enable. Human doc review and safe doctests are separate from
missing-example inventory.

Review is read-only with respect to maintained source; Cargo creates build
artifacts. Do not start a server, use a live database, import, deploy, merge
or modify tracked code without separate authorization.

## Accepted designs

[`accepted.toml`](accepted.toml) lists the findings that were judged and stay as they are,
grouped by rule and reason. Pass it with `--accepted` in every design review, so that the
report marks them and the others stand out. In JSON, start with the findings whose
`accepted` is null.

Each group has a `why`, and usually a `reopen` that says what would change the judgment. A
subject is exactly what the report shows. So a type that gains a field like those named in
its entry is reported again, and has to be read again.

A review proposes entries; add them only when that is authorized. Read the code and its
callers first, and use an existing group only when its reason holds for the new item too.
After a change, remove the entries that the report lists as no longer found. Check them all,
with the dashboard dependencies installed, with:

```sh
cargo run --locked -p edd-api-review -- --workspace . --internal --accepted .agents/skills/edd-api-review/references/accepted.toml
```
