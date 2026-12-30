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
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --format json
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --module edd-galaxy-search::boxel_estimate --format json
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --file edd-galaxy-search/src/lib.rs --format json
# Documentation reviews only:
cargo run --locked -p edd-api-review -- --workspace . -p edd-galaxy-search --internal --rule missing-docs --rule missing-examples --format json
cargo clippy --locked -p edd-galaxy-search --lib --message-format=json
```

Text with a few values is often private in the applications, so add `--internal`
for a design review of `edd-ingest-api`, `edd-galaxy-sync` or `edd-mcp-server`. Give
such values an enum whose names are the stored or sent ones: `sqlx::Type` with
`type_name = "text"` for a column, read with `try_get` so that an unknown value is
an error, and `Serialize` for an answer. Test that the text stays the same.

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
cargo run --locked -p edd-api-review -- --workspace . --format json
```

`--module` takes a public module, or also a private one with `--internal`.
For a design review, use the default rules. Use repeated `--rule` and
`--severity RULE=LEVEL` to tune supplemental policy per run; don't modify
workspace lint settings during review. The pinned reviewer currently uses host targets/default features;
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

APIs that stay as they are despite a finding. A review proposes an entry; add it
only when that is authorized:

| Item | Rule | Why it stays | What would reopen it |
|---|---|---|---|
| `edd_galaxy_search::AnalyzedGenera` (`coverage`) | `untyped-json` | The caller writes it, and the search never reads it. The HTTP API copies it into the answer as it is. | A search or another Rust caller decides something from it. |
| `edd_galaxy_search::qualify::Question` and `Candidate` (`filter`) | `untyped-json` | One type holds the filter of every kind of search. `Candidate::read` checks it against the type of its kind and writes out every default. Callers store it, or compare it field by field in the same way for all kinds. | A caller reads a named field of one kind of filter. |
| `edd_galaxy_search::Found` (`rows`) | `untyped-json` | Callers outside the crate pass the rows on to clients. A type for each search would repeat its SQL answer without a reader. | Rust code reads the rows of a search by key. Then give that one search typed rows, as `find_carrier_materials` has. |
| `edd_events::JournalEvent`, `edd_commander_state::event_support::JournalEvent`, `edd_event_narration::Narration` (`kind`) | `text-values` | The game decides the names of journal events and adds new ones. | None; an unknown event has to pass through. |
| Mission, passenger and rank `kind` in `edd_commander_state` | `text-values` | The words of the journal, shown as they are. | Code decides something from one of them. |
| `pending: bool` in `edd_commander_state` totals and ledgers | `switch-arguments` | It selects rows by a property that they have, and callers pass it on from a request. | A caller passes a literal. |
| `DemandClient::new`, `InterestClient::new` (`allow_loopback_http`), `edd_reader_client::server_url` (`allow_insecure_http`) | `switch-arguments` | They carry a setting with the same name. | A second setting next to it. |
| `edd_runtime::storage` (`exact_catalog_counts`), `Accounts::link_commander` (`is_added`), `CellSum::add` (`populated`) | `switch-arguments` | They carry a command-line option, a check box, and a property of a system. | A caller passes a literal. |
| `edd_galaxy_model::vocabulary` (`lists::*`) | `glob-reexports` | The module has nothing but the vocabularies and the list of all of them. | Anything else in that module. |
| `edd_collector` answers of the server (`status`) | `text-values` | A collector has to understand a newer server, so an unknown status is no error. | Versioned answers. |
