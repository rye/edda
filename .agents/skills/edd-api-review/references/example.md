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
  --rule swappable-arguments --rule missing-docs --rule missing-examples \
  --format json > "$fixture/package.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" \
  --module meter::bounds --rule swappable-arguments --rule missing-docs \
  --rule missing-examples --format json > "$fixture/module.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" \
  --file meter/src/bounds.rs --rule swappable-arguments --rule missing-docs \
  --rule missing-examples --format json > "$fixture/file.json"
cargo run --locked -p edd-api-review -- --workspace "$fixture" -p meter \
  --rule swappable-arguments --rule missing-docs --rule missing-examples \
  > "$fixture/package.txt"
(cd "$fixture" && cargo rustdoc --locked --target-dir target -p meter --lib \
  --message-format=json -- -W rustdoc::missing_doc_code_examples) \
  > "$fixture/lint-probe.json"
```

## Deterministic evidence inventory

Observed with the pinned toolchain on the synthetic source. Paths here are
workspace-relative; diagnostic wording is abbreviated, not a new parser.
Policy: existing compiler levels; selected Clippy `new_without_default` at
warning, custom swappable arguments, missing docs and missing examples at
info; private fields and untyped JSON off. The custom doc inventory is used
for its prose and example distinction instead of running duplicate missing-doc
lints. The package review has one native lint and nine supplemental findings.

| Source | Rule | Location in `meter/src` | Subject |
|---|---|---|---|
| native Clippy | new_without_default | bounds.rs:9 | `Interval` |
| supplemental | missing-docs | bounds.rs:22 | `meter::bounds::Interval::contains` |
| supplemental | missing-examples | bounds.rs:2 | `meter::bounds::Interval` |
| supplemental | missing-examples | bounds.rs:9 | `meter::bounds::Interval::new` |
| supplemental | missing-examples | bounds.rs:17 | `meter::bounds::Interval::set_limits` |
| supplemental | missing-examples | bounds.rs:22 | `meter::bounds::Interval::contains` |
| supplemental | missing-examples | bounds.rs:28 | `meter::bounds::add_counts` |
| supplemental | missing-examples | lib.rs:1 | `meter` |
| supplemental | swappable-arguments | bounds.rs:17 | `meter::bounds::Interval::set_limits (lower, upper: u64)` |
| supplemental | swappable-arguments | bounds.rs:28 | `meter::bounds::add_counts (a, b: u64)` |

All three JSON reports have status `complete`, and the commands exit 0. The package
run analyzes only `meter` and returns nine findings. Module
`meter::bounds` and file `meter/src/bounds.rs` each return eight findings
(the crate-level example advisory is out of scope). Both latter commands
without `-p` analyze both packages to match selectors, but consumer findings
are excluded. In all cases, host library targets/default features only;
private inventory was not requested. Clippy was run for meter's library,
not independently for its modules. No doctests were run, so no claim about
example compilability.

The text report of the package run has the same nine findings. It marks the two
rules that did not run and ends with the status:

```text
private-fields: off

untyped-json: off

swappable-arguments: 2
Neighboring arguments of the same primitive or string type (C-NEWTYPE)
  [Info] meter/src/bounds.rs:17  meter::bounds::Interval::set_limits (lower, upper: u64)
  [Info] meter/src/bounds.rs:28  meter::bounds::add_counts (a, b: u64)

[...]

Checked 1 crates. Status: complete. Errors: 0. Other findings need review: 9.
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

## Example contextual dispositions

This is a sample review, not an assertion of repeatable LLM wording. All ten
distinct findings are accounted for:

| Finding(s) | Disposition and context |
|---|---|
| native new_without_default, new | **Actionable.** The unbounded interval created at bounds.rs:9 is an obvious default; the existing consumer constructs it before setting limits (consumer/src/lib.rs:5). Implement Default by delegating to new, test equality of behavior. |
| custom swappable-arguments, set_limits | **Actionable.** bounds.rs:17 takes two indistinguishable u64 values; the consumer passes max then min (consumer/src/lib.rs:6), opposite of the documented contract. Prefer a validated IntervalLimits with explicit named construction or separate bound newtypes; reject lower > upper. Update the caller and test inverted and equal bounds. |
| custom swappable-arguments, add_counts | **Acceptable.** bounds.rs:28 means saturating addition of two equivalent counts; swapping them cannot change the result. Distinct types would not improve the contract. |
| missing-docs, contains | **Actionable.** Its body at bounds.rs:22 uses inclusive comparisons. The consumer relies on the result (consumer/src/lib.rs:7); document inclusive endpoints and what happens for invalid bounds while proposing their prevention. Test exact endpoint inputs. |
| missing-examples, crate meter | **Actionable.** Show one complete normal interval check and an out-of-range measurement, using synthetic values. Test as an inline Rustdoc example. |
| missing-examples, Interval | **Needs evidence/decision.** Missing: the crate-level example proposed above. If it constructs and uses the type, link it from here; otherwise add an example. |
| missing-examples, new | **Needs evidence/decision.** Missing: whether the crate-level example will call this constructor. The prose already explains the initial range. |
| missing-examples, set_limits | **Actionable.** A short example should distinguish valid, equal and inverted bounds after the validated API change; test it independently if needed. |
| missing-examples, contains | **Needs evidence/decision.** Missing: whether the crate-level example will cover inclusive endpoints and values outside the interval. |
| missing-examples, add_counts | **Acceptable.** The short operation needs no standalone code fence; explicitly document saturation so callers know the overflow behavior. |

Additional contextual finding: `set_limits` can create an interval whose
lower bound exceeds its upper bound even if the caller correctly orders the
arguments. That is a separate invariant from the swapped-call symptom, but
the same proposed validated type can fix both. Confirm the desired behavior of
an empty interval before choosing rejection over a first-class empty-state
type; no semantics should be silently changed.

No source change, publication, live test, or CI policy change is part of
this review. The concrete next checks after an independently authorized
implementation are focused unit tests, caller migration checks and doctests.
