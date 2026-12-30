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
| `switch-arguments` | public `bool` arguments | info | supplemental; Clippy `fn_params_excessive_bools` for more than three | the value is a property that the function stores or filters by; callers pass a variable, not a literal |
| `text-values` | text arguments and fields named like a state, or compared with literals; private types with `--internal` | info | supplemental; `compared_in` shows where code tells the values apart | another system can add to the values (use a type with a place for unknown ones, or keep the text); nothing in the program tells them apart |
| `closed-values` | enums of plain names with a derived `Deserialize` and no `#[serde(other)]`; private enums with `--internal` | info | supplemental, because no compiler or Clippy lint sees serde attributes; find who writes the data | the program itself defines and writes the values, or an unknown value is a caller's mistake |
| `repeated-enums` | enums of plain names that have all names of another one; private enums with `--internal`, across all reviewed packages | info | supplemental; look for code that converts one into the other or repeats their names as text, and for a crate that both can use | the crates or programs should not depend on each other, one is a subset on purpose, or they only happen to have the same words |
| `enum-traits` | public enums of plain names without `Copy` or `Eq` | info | supplemental; rustc `missing_copy_implementations` covers `Copy`, with many structs besides | variants with data are planned |
| `plain-durations` | public number arguments named with a unit of time | info | supplemental | the number is a time, not a duration, or goes to a format that has it |
| `unnamed-parts` | tuples with more than two parts, two numbers or two equal types in public signatures, fields and aliases | info | supplemental; Clippy `type_complexity` only counts how deep a type is; look for `.0` and `.1`, and for a comment that says which part is which | a map key or a point in an order that every user knows; parts of distinct types that the caller takes apart at once |
| `weak-errors` | public functions whose error is text, `()` or no `Error` | info | supplemental; Clippy `result_unit_err` for `()` | the value is a normal outcome, which would be clearer as its own type than as an error |
| `glob-reexports` | public globs of modules of the crate | info | supplemental, because Clippy `wildcard_imports` leaves out `pub use` | a generated or closed list, such as constants |
| `foreign-reexports` | public `use` of another crate's item | info | supplemental; `cargo metadata` shows which callers depend on the original crate already | the crate is split for technical reasons and callers should know only this half, or it exists to gather other crates |
| `several-paths` | items of the crate with more than one public path | info | supplemental; search the workspace for both paths and keep the one that fits the crate's other items, by making the module private or removing the reexport | a published crate keeps an old path for its users |
| `not-send` | public types that are not `Send` for any parameters | info | supplemental, because the compiler complains only where a caller spawns; it can't show functions whose future is not `Send`, for which there is Clippy `future_not_send` | the type stands for something that belongs to one thread, such as a guard of a standard mutex |
| `unused-items` | public functions, types and constants of packages with `publish = false` | info | supplemental, because rustc's `dead_code` takes public items for used; search the name before removal | a documented operator or test hook; a value that tests need to check behavior |
| `missing-summaries` | public items with documentation | info | supplemental; Clippy `too_long_first_doc_paragraph` only measures the first paragraph, and leaves out methods and other parts of a type | crate documentation that starts with the title of a README; read the code before you write the sentence, and check the `# Errors` section with it |
| `missing-docs` | public and requested private authored items, in documentation reviews | info | rustc `missing_docs` when coverage matches; supplemental inventory for gaps | inherited or generated docs, intentional scope exclusion |
| `missing-examples` | crate and callable/constructible public items, in documentation reviews | info | supplemental fence inventory; the [Rustdoc lint](https://doc.rust-lang.org/rustdoc/lints.html) `missing_doc_code_examples` is unstable | trivial item, useful example elsewhere |
| doctest correctness | applicable documented examples | configured | `cargo test --doc` if authorized and safe | ignored, external-service example: report unverified |
| invalid states, primitive identity, ambiguous outcomes | semantic boundaries and transitions | contextual | definitions, tests, callers | domain/wire compatibility and complexity |
| hidden dependencies, over-generalization, errors, capability leakage | crate/module boundary | contextual | call graph and contract | established intentional mechanism |
| documentation clarity | every authored item in requested scope | contextual | prose, definitions and caller examples | proportional depth; no boilerplate |

## Lints that are off by default

These need no supplemental tool. Give them to one run of Clippy as `-W` flags, without
changing the project's settings, and with `avoid-breaking-exported-api = false`, because
some of them otherwise leave out public items. Read each hit, because most of them are
fine. Check the list again after a new toolchain, and never switch on the group
`clippy::cargo` by a flag.

| Lints | What a hit can mean |
|---|---|
| `clippy::unused_self`, `clippy::unnecessary_wraps` | A method that could be a function, or a result that cannot fail |
| `clippy::wrong_self_convention`, on by default except for public items | A name such as `to_bytes` or `as_str` that does not fit how the method takes `self` |
| `clippy::needless_pass_by_ref_mut` | `&mut` that no caller needs, unless it stands for exclusive use |
| `clippy::string_slice` | A panic on text from outside, if nothing before it checks the length and the characters |
| `clippy::let_underscore_must_use`, `clippy::collection_is_never_read` | An error or a result that nobody looks at |
| `clippy::suspicious_operation_groupings`, `clippy::same_name_method` | A mistake in a condition, or a call of the wrong method |
| `clippy::future_not_send` | A public future that callers cannot spawn; one that is generic over a type can be fine |
| `clippy::needless_collect` | A collection that nothing needs; threads to join and values that a test reads twice do need theirs |
| `clippy::infinite_loop`, on in this workspace | A function that never returns and doesn't say so with `-> !` |
| `clippy::too_long_first_doc_paragraph`, on in this workspace | A comment without a short summary, which lists of items show; often it doesn't say first what the item does |
| `rustdoc::missing_crate_level_docs`, `rustdoc::unescaped_backticks`, on in this workspace, elsewhere through `RUSTDOCFLAGS` | A crate that doesn't say what it is for, or broken markup |

`cargo doc --document-private-items` also checks the links in private documentation, such as a
link to a name that is both a function and a module.

`clippy::struct_field_names` and `clippy::filetype_is_file` say little about code that reads
and writes given formats or refuses anything but regular files. `clippy::multiple_inherent_impl`,
`clippy::suboptimal_flops` and `clippy::significant_drop_tightening` are matters of style
or speed. `clippy::semicolon_outside_block` and `clippy::deref_by_slicing` ask for code that is
harder to read, and the first contradicts `clippy::semicolon_if_nothing_returned`.

There is no rule for several `bool` fields that contradict each other. Most types with two
or more of them hold independent facts, and nothing in a type's description tells those from
states that exclude each other. `clippy::struct_excessive_bools` asks for a reason from four
on; look for the others while you read a type and the code that sets its fields.

## Selection

Select only rules whose evidence has actually been collected. Native
diagnostic severity and review importance are separate: an informational
finding may justify a high-priority recommendation. A configured error cannot
be waived by the skill without the project's approval. If two tools flag the
same semantic problem, treat it as one lead and cite both sources.
If their coverage differs, report that distinction and use the supplemental
tool only on the uncovered cases.
