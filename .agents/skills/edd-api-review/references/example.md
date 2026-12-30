# Worked synthetic review

The [fixture](../assets/synthetic-workspace/Cargo.toml) contains independent
library packages `meter` and `consumer`. It intentionally contains misuse;
do not change it to silence the lints. The downstream caller in
[`consumer/src/lib.rs`](../assets/synthetic-workspace/consumer/src/lib.rs)
is evidence for reviewing `meter`, not a second API review.

From the reviewer repository root, copy the fixture to a scratch directory
to avoid placing generated files in the skill. The lockfile is included and
there are no registry dependencies. Use the configured Rust 1.100.0 toolchain.
The last command probes for a lint that this toolchain does not offer.

```sh
fixture="$(mktemp -d)"
cp -R .agents/skills/edd-api-review/assets/synthetic-workspace/. "$fixture/"
(cd "$fixture" && cargo clippy --locked --target-dir target -p meter --lib \
  --message-format=json -- -W clippy::new_without_default) > "$fixture/clippy.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" -p meter \
  --format json > "$fixture/package.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" \
  --module meter::bounds --format json > "$fixture/module.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" \
  --file meter/src/bounds.rs --format json > "$fixture/file.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" -p meter \
  > "$fixture/package.txt"
# Only for a documentation review:
cargo run --locked -p edd-api-review -- --workspace "$fixture" -p meter \
  --rule missing-docs --rule missing-examples > "$fixture/docs.txt"
(cd "$fixture" && cargo rustdoc --locked --target-dir target -p meter --lib \
  --message-format=json -- -W rustdoc::missing_doc_code_examples) \
  > "$fixture/lint-probe.json"
```

## Deterministic evidence inventory

Observed with the pinned toolchain on the synthetic source. Paths here are
workspace-relative; diagnostic wording is abbreviated, not a new parser.
Policy: existing compiler levels; selected Clippy `new_without_default` at
warning; the default design rules at info. The package review has one native
lint and two supplemental findings.

| Source | Rule | Location in `meter/src` | Subject |
|---|---|---|---|
| native Clippy | new_without_default | bounds.rs:9 | `Interval` |
| supplemental | swappable-arguments | bounds.rs:17 | `meter::bounds::Interval::set_limits (lower, upper: u64)` |
| supplemental | swappable-arguments | bounds.rs:28 | `meter::bounds::add_counts (a, b: u64)` |

All three JSON reports have status `complete`, and the commands exit 0. Each
returns the two supplemental findings. The commands without `-p` analyze both
packages to match selectors, but consumer findings are excluded. In all cases,
host library targets/default features only. Clippy was run for meter's library,
not independently for its modules.

The JSON findings have the declarations, so that a reader needs no search for
them. The first one has:

```json
"declaration": "pub fn set_limits(&mut self, lower: u64, upper: u64)"
```

It also has the one place that calls it:

```json
"callers": [
  {
    "package": "consumer",
    "file": "consumer/src/lib.rs",
    "test": false,
    "lines": [
      6
    ]
  }
]
```

The text report has the same findings, marks the rules that did not run, and
ends with the status:

```text
private-fields: 0
Public fields on a type with public `&mut self` methods (C-STRUCT-PRIVATE)

untyped-json: 0
Public function that returns serde_json's `Value` or `Map`, or a type with one in a public field (C-CUSTOM-TYPE)

swappable-arguments: 2
Neighboring arguments of the same primitive or string type (C-NEWTYPE)
  [Info] meter/src/bounds.rs:17  meter::bounds::Interval::set_limits (lower, upper: u64)
    used in consumer/src/lib.rs:6
  [Info] meter/src/bounds.rs:28  meter::bounds::add_counts (a, b: u64)

switch-arguments: 0
`bool` argument of a public function, which may choose between two functions (C-CUSTOM-TYPE)

text-values: 0
Text that may stand for one of a few values, by its name or by comparisons with literals (C-CUSTOM-TYPE)

plain-durations: 0
Number argument with a unit of time in its name (C-NEWTYPE, M-STRONG-TYPES)

weak-errors: 0
Public function whose error does not implement `Error` (C-GOOD-ERR)

glob-reexports: 0
Reexport of everything in a module of the crate (M-NO-GLOB-REEXPORTS)

missing-docs: off

missing-examples: off

Checked 1 crates. Status: complete. Errors: 0. Other findings need review: 2.
```

A documentation review has four findings. A type has one for each rule, which
names its parts:

```text
missing-docs: 1
Authored item has no documentation prose outside fences
  [Info] meter/src/bounds.rs:2  meter::bounds::Interval (contains)

missing-examples: 3
Public item has no nonempty Rust doctest fence
  [Info] meter/src/bounds.rs:2  meter::bounds::Interval (itself, new, set_limits, contains)
  [Info] meter/src/bounds.rs:28  meter::bounds::add_counts
  [Info] meter/src/lib.rs:1  meter
```

Two native checks are **unavailable**, which is not the same as passing:

- `rustdoc::missing_doc_code_examples` is unstable. The probe exits 0, but its
  only diagnostic is `unknown_lints`: the lint did not run. The supplemental
  `missing-examples` rule covers this concern.
- Clippy has no lint for neighboring arguments of the same type, so there is
  nothing to run. The supplemental `swappable-arguments` rule covers it.

The findings are based on
[`meter/src/bounds.rs`](../assets/synthetic-workspace/meter/src/bounds.rs)
and [crate docs](../assets/synthetic-workspace/meter/src/lib.rs).

## Example triage

This is a sample review, not an assertion of repeatable wording.

**1. Make `Interval` impossible to build with reversed limits.** The one real
caller has the mistake now. `consumer/src/lib.rs:6` passes the maximum first, so
every measurement is outside the interval, unless the limits are equal:

```rust
// Before
let mut interval = meter::bounds::Interval::new();
interval.set_limits(max, min);
interval.contains(value)

// After
let limits = meter::bounds::Limits { lower: min, upper: max };
let interval = meter::bounds::Interval::within(limits)?;
interval.contains(value)
```

- **Prevents:** swapped arguments, by naming them, and an interval whose lower
  limit is above its upper one, which `set_limits` accepts even from a caller
  who has the order right. No rule reports the second problem.
- **Costs:** one caller changes and has to handle an error. No wire format or
  stored data has these types. Two items to maintain, `Limits` and the error.
- **First step:** add `within` and move the caller. Remove `set_limits` after it.
  Test reversed and equal limits and both endpoints. First confirm that no caller
  wants an empty interval, because `within` would refuse it.
- **Answers:** `swappable-arguments` on `set_limits`.

Left as they are:

- `add_counts` (`swappable-arguments`): the two counts mean the same, so swapping
  them changes nothing. Proposed for the accepted designs; a version that does
  not commute would reopen it.
- `Interval::new` (`new_without_default`): a `Default` would be correct, but no
  caller needs one. Add it if the type is used in a generic context.

Not read: documentation, because the request was about design. No source changed,
and no doctests ran.
