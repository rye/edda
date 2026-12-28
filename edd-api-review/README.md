# API review

Run `cargo run -p edd-api-review -- --workspace /path/to/workspace` to review a
Rust workspace. The executable does not depend on Eddington-specific names.
It reads library targets' compiler-generated public API descriptions; it does
not independently compile files, run servers, or execute documentation tests.

The tool supports Rust 1.100.0 and its matching rustdoc JSON format (0.61.0
rustdoc-types); incompatible formats fail rather than silently producing
empty reports. Analysis uses the target workspace's default features and the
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
reach them. A known public module may have zero findings. An unmatched scope
fails, including a file with no identifiable public authored items.
Generated items without a source span have no file or line.

Use `--rule NAME` to select individual rules (all by default), and
`--severity NAME=off|info|warning|error` to override selection/severity.
Findings are informational by default. Last severity override wins.

The default human-readable report groups findings by rule. `--format json`
writes a version 1 JSON report alone to stdout; compiler progress goes to
stderr. A complete report contains status (`complete` or `violations`),
toolchain, analyzed library package/target/feature coverage, scope, effective
policy, and deterministically ordered findings. Each finding has package,
rule, backend, severity, sorted public paths, workspace-relative file and line
(or null), subject and explanation. Compiler-internal item IDs are not
exported. A failed analysis emits status `failed` and an error description
rather than an empty report. Exit 0 means completed with no error-level
violations, 1 means completed with configured errors, and 2 means invalid
invocation or failed analysis. No LLM is required.

A proposed Clippy comparison, `clippy::easy_swappable_parameters`, reports
an unknown lint on the pinned 1.100.0 toolchain. The compiler-backed
comparison fixture records that gap; the custom rule still reports the
public function with neighboring identical primitive types, not the
private one. Clippy remains appropriate for its existing rules, but
this tool does not pretend to consume a lint the toolchain lacks.
