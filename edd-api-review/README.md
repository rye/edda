# API review

Run `cargo run -p edd-api-review -- --workspace /path/to/workspace` to review a
Rust workspace. The executable does not depend on Eddington-specific names.
It reads the compiler's descriptions of library targets: their public API, and
with `--internal` also their private items. It does not run servers or execute
documentation tests.

The tool supports Rust 1.100.0 and its matching rustdoc JSON format (0.61.0
rustdoc-types); the target workspace needs an up-to-date `Cargo.lock`, because
Cargo runs with `--locked`. Incompatible formats fail rather than silently
producing empty reports. Analysis uses the target workspace's default features and the
host library targets, even if the workspace configures a different build
target. It uses its own required Rustdoc JSON flags and per-review output
directory; a missing description is a failure, not a cached result. It does
not cover inactive configurations.

Use repeated `-p package` flags to choose packages (all libraries by default),
`--module package::public::nested` to choose an exposed module, and
`--file package/src/example.rs` for workspace-relative defining files.
Repeated selectors of one category are alternatives; module and file
categories intersect within selected packages. Public aliases count towards
module selection; authored items are reported once even when several aliases
reach them. A selected module includes everything it exports, also through
globs such as `pub use super::*`. A known public module may have zero findings.
An unmatched scope fails, including a file with no identifiable authored items
of the reviewed scope.
Generated items without a source span have no file or line.

Use `--rule NAME` to select individual rules (all by default), and
`--severity NAME=off|info|warning|error` to override selection/severity.
Findings are informational by default. Last severity override wins.

The default human-readable report groups findings by rule, marks disabled
rules as `off`, and ends with the status and the number of errors.
`--format json` writes a version 1 JSON report alone to stdout; compiler progress goes to
stderr. A complete report contains status (`complete` or `violations`),
toolchain, analyzed library package/target/feature coverage, scope, effective
policy, and deterministically ordered findings. Each finding has package,
rule, backend, severity, scope, item kind (null for design rules), sorted paths,
workspace-relative file and line (or null), subject and explanation. The paths are not every route to an item:
there is one for each module and name that export it, through that module's
shortest path, and those below a selected module. The subject has the shortest
one. Compiler-internal item IDs are not
exported. A failed analysis emits status `failed` and an error description
rather than an empty report. Exit 0 means completed with no error-level
violations, 1 means completed with configured errors, and 2 means invalid
invocation or failed analysis. No LLM is required.

## Documentation inventory

`missing-docs` reports items without documentation text. `missing-examples`
reports crates, functions, methods, types, traits and macros without a Rust
example; fields, variants and other items do not need one. Both run by default,
next to the design rules. Use `--rule` to run only some.

The inventory has crates, modules, types, fields, variants, functions, methods,
traits and their associated items, constants, statics, aliases and macros. It
leaves out reexports themselves, items of other crates, derived items, items
without a source span, and `#[doc(hidden)]` items. It also leaves out the members
of trait implementations, which inherit the documentation of the trait.

`--internal` adds a second compiler pass with private items. It reports missing
documentation, not examples, of items that callers cannot reach. These findings
have the scope `internal`, come after the public ones, and have as their path
the place where the item is written. All other findings have the scope `public`.
The design rules never report internal items.

With `--internal`, `--module` also accepts a private module. That selects the
internal items in it, and the public items that are written in it and
reexported elsewhere, for every rule. The paths of those items stay the public
ones.

Text outside fenced code blocks counts as documentation, whatever it says. An
example is a fence with content that rustdoc compiles as Rust: one without a tag,
or with tags such as `rust`, `no_run` or `should_panic`. Fences tagged `ignore`,
`compile_fail` or with another language do not count. Indented code blocks count
as text. The report does not run examples; `cargo test --doc -p <library>` does.
A finding is a place to look, not a reason to add filler.

## Overlap with Clippy

Clippy 1.100.0 has no lint for neighboring arguments of the same type. Its
nearest one is `clippy::fn_params_excessive_bools`, a pedantic lint that
reports functions with more than three `bool` parameters. A test compares the
two on the same crate:

| Function | Clippy | `swappable-arguments` |
|---|---|---|
| Public, more than three `bool` | Reported | Left to Clippy |
| Public, two or three neighboring `bool` | Not reported | Reported |
| Public, neighboring numbers or strings | Not reported | Reported |
| Public, more than three `bool`, not the Rust ABI | Not reported | Reported |
| Private, more than three `bool` | Reported | Not public API |

So turn on that Clippy lint to cover functions with many `bool` parameters.
The rule assumes Clippy's default limit, not a `max-fn-params-bools` setting.
Neither tool reports such a function when a macro generates it, or when an
`allow` attribute silences Clippy.
