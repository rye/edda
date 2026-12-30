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
| `Plan.selection` in `edd_ingestion::broad` | `untyped-json` | Its type belongs to `edd-cache`, which depends on `edd-ingestion`, and the hash of a plan covers its text. | The type of the selection moves to a crate below both. |
| `edd_prepared_source::ManifestDocument` and `PreparedSource` (`manifest`) | `untyped-json` | Three versions of the format are accepted, and the exact bytes identify a source. Readers need few keys, and the crate reads those with a fallback for them. | A second crate needs its own fallback or default for a key. |
| `edd_private_journal::verify_archive_mirror` | `untyped-json` | A backup stores the report, and a restore compares all of it. | A caller decides from more than `present`. |
| Reports of commands and roles (`execute`, `status`, `configure…` and similar in `edd-cache`, `edd-catalog`, `edd-collector`, `edd-commander`, `edd-ingestion` and `edd-runtime`) | `untyped-json` | Callers print the report or send it on. | Rust code reads a key of it. Then type that one, as `advance_receipt` is. |
| `edd_galaxy_search::qualify::Candidate::read` (error `Reason`) | `weak-errors` | The reason belongs to the same list as the other outcomes in a `Decision`, and callers record or show it as one of them. | A caller has to add it to a chain of errors. |
| Seconds in `edd_catalog::retention::replace_guards` and the leases and reservations of `edd-ingestion` | `plain-durations` | They are whole seconds with a checked range, which PostgreSQL counts from its own clock. | A caller has a `Duration`, or passes another unit. |
| `max_seconds` in `edd_commander` (`prepare_api`, `bootstrap_archive`, `replay_generation`) | `plain-durations` | It carries a command-line option with the same name and range. | A caller calculates it. |
| `Site::as_of_time` (`millis`) in `edd_commander_state` | `plain-durations` | It is a point in time, not a duration. | None. |
| Text about the state of something in answers, such as `SourceRegistration::state` and `MaterialCoverage::status` | `text-values` | One place writes it and callers pass it on. | Code decides something from it. |
| `edd_galaxy_model::report::SystemReport`, `edd_commander_state::body_scans::Findings` | `private-fields` | Plain data. The readers of the sources fill a report field by field and check it, and the store completes its codes and places. | A report with fields that contradict each other reaches the store. |
| Pairs such as parser and reducer, collector and stream, generation and revision, source and staging bytes, and coordinates | `swappable-arguments` | Callers pass variables or fields with the same names, and most functions check the pair. | A pair was swapped, or a caller passes literals that look alike. |
| `edd_collector` answers of the server (`status`) | `text-values` | A collector has to understand a newer server, so an unknown status is no error. | Versioned answers. |
| States, kinds, phases and choices with a derived `Deserialize` | `closed-values` | Eddington writes the data itself, and defines almost all of the values. Where the names are those of the game, its own code picks them first: journal events go through `MaterialCategory::parse` in `edd_commander_state`, which has no error for another name, and a colony plan's `Reserve` comes from a form. `RejectionReason` in `edd-collector` has a case for new answers of a server. | An enum that is read directly from the journal, a companion file, EDDN, Spansh or EDSM, or from a service that is deployed on its own. |
| States in the answers that `edd_cache_client` reads | `closed-values` | The client takes an answer that it cannot check in full for an unavailable service, and the search goes on without it. | A client has to tell a new state from an outage. |
| `MaterialCount`, `Presence` and `ObservationRef` in `edd-domain` | `unused-items` | The [domain specification](../../../../specs/domain/SPEC.md) names them for all components, and the move to them is not finished. | The specification drops one. |
| `edd_catalog::coverage_for_region` | `unused-items` | It reads the coverage proofs that imports still store. | The imports stop storing them. |
| Functions that only tests call, such as `with_prefix`, `run_one`, `withdraw_interest`, `load_scoped_extract`, `edsm_system`, `from_spansh`, `create_indexes`, `commander_upgrade_parser_with_hook`, `record_event`, and `with_radius` and `with_limit` of `Near`, and what tests compare with, such as `projected_schemas`, `keeps_outline`, `RAW_MATERIAL_REGISTRY_VERSION` and `STATION_SERVICES` | `unused-items` | Tests use them to prepare or check what other code does. | The last test of one goes away. |
| `edd_galaxy::grant_reader` | `unused-items` | It is documented as the way to give another login read access. | A command replaces it. |
