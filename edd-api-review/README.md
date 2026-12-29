# API review

Run `cargo run -p edd-api-review -- --workspace /path/to/workspace` to review a
Rust workspace. The executable does not depend on Eddington-specific names.
It reads library targets' compiler-generated public API descriptions; it does
not independently compile files, run servers, or execute documentation tests.

The tool supports Rust 1.100.0 and its matching rustdoc JSON format (0.61.0
rustdoc-types); the target workspace needs an up-to-date `Cargo.lock`, because
Cargo runs with `--locked`. Incompatible formats fail rather than silently
producing empty reports. Analysis uses the target workspace's default features and the
host library targets, even if the workspace configures a different build
target. It uses its own required Rustdoc JSON flags and per-review output
directory; a missing description is a failure, not a cached result. It does
not cover inactive configurations or private implementation details.

Use repeated `-p package` flags to choose packages (all libraries by default),
`--module package::public::nested` to choose an exposed module, and
`--file package/src/example.rs` for workspace-relative defining files.
Repeated selectors of one category are alternatives; module and file
categories intersect within selected packages. Public aliases count towards
module selection; authored items are reported once even when several aliases
reach them. A selected module includes everything it exports, also through
globs such as `pub use super::*`. A known public module may have zero findings.
An unmatched scope fails, including a file with no identifiable public authored
items.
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
rule, backend, severity, sorted public paths, workspace-relative file and line
(or null), subject and explanation. The paths are not every route to an item:
there is one for each module and name that export it, through that module's
shortest path, and those below a selected module. The subject has the shortest
one. Compiler-internal item IDs are not
exported. A failed analysis emits status `failed` and an error description
rather than an empty report. Exit 0 means completed with no error-level
violations, 1 means completed with configured errors, and 2 means invalid
invocation or failed analysis. No LLM is required.

## Documentation inventory

The `missing-docs` and `missing-examples` advisory rules inspect authored
crate/module docs, functions and methods, types, fields, variants, traits and
their associated items, constants, statics, aliases, and macros. Public paths
come from the public compiler output, including reexports; no-span and derived
items, foreign items, imports, trait implementation members (which inherit the
trait contract), and compiler-synthesized impls are excluded. `--internal`
adds a separate private-items compiler pass and reports implementation
missing-docs findings (not examples) with `scope: "internal"`. Public findings
are listed first. This second pass does not alter the design rules' public API
inventory. Findings add `scope` and `kind`; existing design findings have
scope public and kind null.

The documentation check treats nonblank text outside fenced code blocks as
prose; it cannot judge clarity, accuracy or completeness. The example check
looks for nonempty Markdown Rust fences (including untagged Rust, no_run and
edition flags), not ignored, non-Rust or compile-fail snippets. It flags
crate docs and callable/constructible public entry points, not every field or
variant. Indented code blocks and unusual Markdown formatting may require
manual inspection. It does not prove an example compiles: run
`cargo test --doc -p <library>` independently. Preserve the meaning of docs;
use small synthetic examples instead of filler or live services.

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
