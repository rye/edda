# Rule-to-evidence policy

These defaults are review prompts, not a mandatory universal design. Use the
[Rust API Guidelines checklist](https://rust-lang.github.io/api-guidelines/checklist.html)
and [Microsoft's Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines/)
as policy references. Use the actual project's semantics to adjudicate each
finding. Adjust rule applicability/normal severity here or in a project
overlay without changing the generic workflow. A project may explicitly
promote native lint levels or supplemental findings; otherwise preserve
configured compiler settings and use advisory findings.

| Rule / concern | Applies to | Normal severity | Best evidence | Exception or judgment |
|---|---|---|---|---|
| compiler correctness and existing lint policy | selected compiled targets | configured | rustc, [Clippy](https://doc.rust-lang.org/clippy/usage.html) | respect configured levels; do not suppress unexplained |
| `new_without_default`, naming/conventions | eligible public types/functions | native configured or advisory if explicitly selected | Clippy lint availability and spans | no obvious meaningful default; construction invariant |
| `private-fields` | public mutable fields | info | supplemental if no equivalent native check | deliberate plain data/wire record |
| `untyped-json` | public return containing untyped JSON, also in a public field of a returned type (one finding for the type, with the functions that return it) | info | supplemental if native check unavailable | dynamic extension/transport envelope |
| `swappable-arguments` | neighboring identical primitive/string types | info | supplemental, because Clippy has no lint for this; Clippy `fn_params_excessive_bools` for more than three `bool` parameters | interchangeable operands, coordinate convention |
| `missing-docs` | public and requested private authored items, in documentation reviews | info | rustc `missing_docs` when coverage matches; supplemental inventory for gaps | inherited or generated docs, intentional scope exclusion |
| `missing-examples` | crate and callable/constructible public items, in documentation reviews | info | supplemental fence inventory; the [Rustdoc lint](https://doc.rust-lang.org/rustdoc/lints.html) `missing_doc_code_examples` is unstable | trivial item, useful example elsewhere |
| doctest correctness | applicable documented examples | configured | `cargo test --doc` if authorized and safe | ignored, external-service example: report unverified |
| invalid states, primitive identity, ambiguous outcomes | semantic boundaries and transitions | contextual | definitions, tests, callers | domain/wire compatibility and complexity |
| hidden dependencies, over-generalization, errors, capability leakage | crate/module boundary | contextual | call graph and contract | established intentional mechanism |
| documentation clarity | every authored item in requested scope | contextual | prose, definitions and caller examples | proportional depth; no boilerplate |

Select only rules whose evidence has actually been collected. Native
diagnostic severity and review importance are separate: an informational
finding may justify a high-priority recommendation. A configured error cannot
be waived by the skill without the project's approval. If two tools flag the
same semantic problem, treat it as one lead and cite both sources.
If their coverage differs, report that distinction and use the supplemental
tool only on the uncovered cases.
