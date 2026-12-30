# API review

Run `cargo run -p edd-api-review -- --workspace /path/to/workspace` to review a
Rust workspace. The executable does not depend on Eddington-specific names.
It reads the compiler's descriptions of library targets: their public API, and
with `--internal` also their private items. It does not run servers or execute
documentation tests.

The tool supports Rust 1.100.0 and its matching rustdoc JSON format (0.61.0
rustdoc-types); the target workspace needs an up-to-date `Cargo.lock`, because
Cargo runs with `--locked`. Incompatible formats fail rather than silently
producing empty reports. Each library has the features that a build of the whole
workspace gives it, also in a review of that library alone. Features that only tests or other
platforms switch on are left out. Analysis uses the host library
targets, even if the workspace configures a different build target. It uses its own required Rustdoc JSON flags and per-review output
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

These rules run by default:

| Rule | Reports |
|---|---|
| `private-fields` | Public fields of a type whose public methods change it |
| `untyped-json` | JSON that a public function returns, alone or in a public field |
| `swappable-arguments` | Neighboring arguments of the same plain type |
| `switch-arguments` | `bool` arguments, unless the function's name says what the value is, as in `set_paused(paused)` |
| `text-values` | Text arguments and fields that may stand for one of a few values |
| `closed-values` | Enums of plain names that refuse any other name when they are read |
| `repeated-enums` | Enums of plain names with the names of another one |
| `enum-traits` | Enums of plain names that callers can't copy or compare |
| `plain-durations` | Number arguments with a unit of time in their name, such as `timeout_ms` |
| `unnamed-parts` | Tuples in signatures and public fields whose parts are easy to confuse |
| `weak-errors` | Functions whose error is text, `()`, or a type of the crate that does not implement `Error` |
| `glob-reexports` | `pub use module::*` of a module of the crate |
| `foreign-reexports` | `pub use` of an item that another crate defines |
| `several-paths` | Items of the crate that callers can name by more than one path |
| `not-send` | Types that can't move to another thread because of a part, such as an `Rc` or a raw pointer |
| `unused-items` | Functions, types and constants that no code of the workspace names, or only tests |
| `missing-summaries` | Documentation that starts with something else than text, such as a heading or a list, and functions whose first paragraph is over 200 characters |

Use `--rule NAME` to run only the named rules, and
`--severity NAME=off|info|warning|error` to override selection/severity; it also
adds a rule to the default ones, as in `--severity missing-docs=info`.
Findings are informational by default, which means that the tool cannot tell
whether they are problems. Last severity override wins.

`--accepted FILE` reads the findings that a project has judged and leaves as they are:

```toml
[[accepted]]
rule = "text-values"
why = "The game decides the words, and adds new ones."
reopen = "The program starts to decide the values itself." # optional
subjects = ["meter::Reading (kind)", "meter::Scan (state)"]
```

A subject has to be exactly that of the finding. The text report only counts accepted
findings, and an accepted one is no error, whatever its severity. The report also lists the
entries that match nothing, if the review covers them: their library was reviewed, or all of them, without
`--module` or `--file`, their rule was on, and `--internal` was set for the rules that need it. Entries of
`repeated-enums` need a review of all libraries.
An unknown rule or key, an empty reason and a repeated subject are errors.

`--check` fails if a finding is not accepted, or if the report lists an entry that matches
nothing. Continuous integration can use it, so that each new finding is fixed or judged, and
the file has no entries for code that is gone.

`untyped-json` reports each function that returns JSON, and each type with JSON in
a public field that some public function returns. The type has one finding,
however many functions return it, alone or inside other public types and aliases
of the crate. Selectors match the type, not those functions. It does not follow
types of other crates, and does not report a type that callers only pass in.

`text-values` goes by the name: `kind`, `mode`, `outcome`, `phase`, `state` or
`status`, alone or as the last word. It also reports a field of another name that
code compares with a literal, as in `job.priority == "high"` or in a `match`. A type
has one finding for all its fields. Only a literal that looks like an identifier counts,
and a field called `name` is never reported. A set of values that another system decides, and
may extend, is a good reason for text.

`closed-values` reports an enum with a derived `Deserialize` and only plain variants, none of
them marked `#[serde(other)]`. When another program adds a value, reading fails for the whole
record. That is right for values that the program itself defines and reads back. The rule leaves
out enums that implement `JsonSchema` or `ValueEnum`, because an unknown choice of a caller is
an error, and those with `#[serde(from)]` or `#[serde(try_from)]`, where another type decides.

`repeated-enums` compares all reviewed libraries, so it needs a review of the whole workspace
or several `-p`. Two enums match if none of their variants has data and one has all names of
the other, at least two, and at most twice as many. Each pair has one finding, at the enum with
the later path. A review of only the module or file of the other enum does not show the pair.
Two types can be right, for example in programs that are deployed separately, or if one is a
choice of fewer values. Otherwise they need code between them, and a value that is added to
one can be missing in the other.

`enum-traits` wants `Copy` and `Eq` on an enum whose variants have no data. An enum that
implements `Error` needs neither. Rustc's `missing_copy_implementations` finds missing `Copy`
too, but also on every struct that could have it, where it is a promise about later fields.

`unnamed-parts` reports a tuple with more than two parts, or with two of the same type or
two numbers, at any depth of an argument, a result, a public field or an alias, also in the
methods that a public trait declares. A type has one finding for all its fields. The rule
does not look at constants or at the bounds of generic parameters, and an alias of a number
is no number to it. A name for each part belongs in a struct. A tuple is fine for a key
whose order every user knows, for a point, or if each part has a type of its own and the
caller takes them apart at once.

`weak-errors` does not look into aliases such as `anyhow::Result`, or at error types
of other crates.

`unused-items` finds what the compiler does not, because it takes every public item for used.
It runs only for packages with `publish = false`, whose users are normally all in the
workspace. It looks for the name anywhere in the package and in those that depend on it,
also through others, except in imports, in declarations and after `impl`. So it misses an
unused item that shares its name with a used one, and reports one that is used only by a
macro, under another name (`use a::Item as Other`) or in another repository. An item that
only tests name says so in its subject, except in a package that others need only for
their tests. Tests are known by the path of their file, or by `#[cfg(test)]` directly
before their module. The rule leaves out traits and macros.

The default human-readable report groups findings by rule, marks disabled
rules as `off`, and ends with the status and the number of errors.
`--format json` writes a version 2 JSON report alone to stdout; compiler progress goes to
stderr. A complete report contains status (`complete` or `violations`),
toolchain, analyzed library package/target/feature coverage, scope, effective
policy, and deterministically ordered findings. Each finding has package,
rule, backend, severity, scope, item kind, sorted paths, workspace-relative file
and line (or null), subject and explanation, and these fields for a reader that
has to judge it:

- `declaration`: the source of the type or trait, or of the function without its
  body. Null for other items and for items that a macro wrote.
- `returned_by`: for a type with JSON in it, the functions that return it.
- `compared_in`: for `text-values`, the files of the package and its dependents that
  compare a field of that name with literals, tests aside. Like `callers`, it matches
  names: another type's field can have the same one.
- `callers`: for a design rule, the files of other packages in the workspace that
  use the item, or one of the functions in `returned_by`. Each has its package,
  file, lines, and whether its path is one of tests, examples or benchmarks.
- `accepted`: why the project leaves it as it is, with `why` and `reopen`, or null. Entries
  of the file that match nothing are in `unmatched`, next to `findings`.
- `items`: for a documentation rule, what lacks documentation. Each has a kind,
  a name below the subject (null for the subject itself), a file and a line.

The paths are not every route to an item:
there is one for each module and name that export it, through that module's
shortest path, and those below a selected module. The subject has the shortest
one. Compiler-internal item IDs are not
exported. A failed analysis emits status `failed` and an error description
rather than an empty report. Exit 0 means completed with no error-level
violations, 1 means completed with configured errors or a failed `--check`, and 2 means invalid
invocation or failed analysis. No LLM is required.

### Callers

`callers` comes from a search for names in the source, because rustdoc describes no
calls. The search covers the packages that depend on the reviewed one, there only
the files that name its library, and leaves out imports and comments. It looks for
`name`, for a call of `.name` if a method has a receiver, and for `Type::name` if it
has none.

So it is a list of places to read, not a proof:

- It can have another item with the same name, above all for a method with a common
  name such as `find`.
- It misses a use through an alias or a macro, and one in a file that gets the item
  from another module, as with `use super::*`.
- It does not cover the reviewed package itself, or other workspaces. An empty
  list does not show that an item is unused.

## Documentation inventory

`missing-docs` reports items without documentation text. `missing-examples`
reports crates, functions, methods, types, traits and macros without a Rust
example; fields, variants and other items do not need one. These two do not run by
default, because they report most items of most crates. Select them with `--rule`.

`missing-summaries` runs by default. It reports items that have documentation, but
not a short text at its start, which lists of items and editors show. That is often
a function with only an `# Errors` section. Clippy's
`too_long_first_doc_paragraph` measures the first paragraph of other items, but
neither methods nor the other parts of a type or trait, and does not report a
heading in its place.

A type or trait has one finding for each rule, which lists the fields, variants,
methods and other parts that lack something. Module and file selectors apply to
the parts, so a finding can list a method in a selected file while its type is in
another. The text report counts findings, not parts.

The inventory has crates, modules, types, fields, variants, functions, methods,
traits and their associated items, constants, statics, aliases and macros. It
leaves out reexports themselves, items of other crates, derived items, items
without a source span, and `#[doc(hidden)]` items. It also leaves out the members
of trait implementations, which inherit the documentation of the trait.

`--internal` adds a second compiler pass with private items. With `missing-docs`
selected, it reports missing documentation, not examples, of items that callers cannot
reach. `text-values` also reports private fields and the fields of private types, because
a type for the values helps the code of the crate as much as its callers. `closed-values`
and `repeated-enums` also have private enums. These findings have the scope `internal`, come after the
public ones, and have as their path the place where the item is written. All other
findings have the scope `public`. The other design rules never report internal items.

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
`switch-arguments` leaves the same functions to it.
The rule assumes Clippy's default limit, not a `max-fn-params-bools` setting.
Neither tool reports such a function when a macro generates it, or when an
`allow` attribute silences Clippy.
