# Reviewing Rust documentation for people

Review one crate or coherent module at a time. Start with items a downstream
Rust caller can reach, including reexports, then review internal authored items,
fields, variants, and helpers. A complete review means examining every authored
item in scope; not all items need a long description or a standalone example.

## Review checklist

- **Orient a new caller.** At crate and module level, explain the problem,
  important concepts, entry points, sequence of calls, and what the API does not
  own. Describe interactions with other crates and link definitions; add a
  diagram when the relationships are otherwise difficult to understand. Assume
  domain familiarity when appropriate, but not familiarity with this codebase.
- **Explain each item.** Describe its purpose and meaningful arguments,
  fields, variants, return values, units, constraints, and invariants. Include
  ownership or borrowing, lifecycle, and observable failure, panic,
  cancellation, or partial-result behavior where relevant. Do not present
  internal implementation decisions as external guarantees. Private
  descriptions may be short, but should explain why an item exists rather than
  translate its source code line by line.
- **Show how to use the API.** Prefer concise inline Rustdoc examples on the
  crate or relevant public item, including a normal call and meaningful
  errors. A longer example or diagram is worthwhile when the interaction cannot
  be explained simply. Examples should compile and use synthetic data; do not
  expose credentials, query a live database, or start a server. Use temporary
  files for examples that need files. A future generic abstraction such as a
  command channel should explain its own command, receiver, request/reply, and
  lifecycle contracts without game-specific knowledge; document only the API
  that exists.
- **Compare promises with the implementation.** Read definitions, focused tests
  and callers to check the proposed description. Ask whether someone unfamiliar
  with the implementation could use the API correctly without inspecting its
  source. Avoid repeating signatures and do not invent assurances that tests
  or types do not support.
- **Keep qualitative findings distinct from coverage.** Deterministic missing
  documentation or missing-example findings are useful leads, not proof that
  prose is correct or readable. Review for human comprehension and explain
  which gaps warrant changes; preserve the scope and record what remains for
  a future crate-by-crate pass.

## Writing for a caller

Write for somebody who knows Rust and Elite Dangerous, has never seen this project,
and may read English as a second language. The crate `edd-journal-protocol` is an
example.

- **Say what the name does not.** `/// The batch ID.` on `batch_id` is worse than
  nothing, because it hides that something is missing. Say who chooses the value, when,
  and what it is used for.
- **Answer the questions that a type can't.** For a number: its unit, what is counted,
  and its range. For a time: whose clock it is from. For a text: its form, and the
  known values if there are few. For an `Option`: what `None` means, and whether it
  means "no" or "not known". For a flag: what is true when it is false. For a limit:
  what happens at it. For a list: its order, and whether it can be empty.
- **Explain relations once.** Put the concepts, the sequence of calls and the terms
  into the module or crate documentation, and link there. Explain a term before you use
  it. Use one word for one thing.
- **Say what can go wrong.** When does it return an error or `None`? What is true
  afterwards? What does it deliberately not check?
- **Keep to facts that hold.** Read the code on both sides of an interface before you
  describe it. Words like *always*, *never* and *only* need proof. Name the exceptions.
  Values that a game update can extend are "for example", not a complete list.
- **Write plainly.** Use short sentences, common words, and the active voice. The first
  sentence stands alone in lists: make it a complete thought of at most two lines. Don't
  tell the history of the code, or repeat the signature.

A short sentence is enough where nothing is unclear. If you can only write a filler,
ask whether the item should be public at all.

The compiler's lint `missing_docs` is on for the whole workspace, so a public item without
documentation fails the check. It can't tell a filler from an explanation. That is what
the review below is for. A test file needs one line that says what it covers.

Some comments are also shown to people who never open the documentation. Comments on the
arguments of a command are its `--help`. Comments on types that an assistant's tools use
become the descriptions of those tools.

## Independent review

Whoever wrote the text can't see what is missing from it. So two reviewers who did
not write it look at it, each with a different source:

1. **The reader** sees only the rendered documentation, never the code. They explain
   in their own words how the crate works and how to use it, and list what they had to
   guess, what they had to read twice, and what contradicts something else.
2. **The checker** compares each factual sentence with the code, its callers and its
   tests, and compares the reader's account too. They report what is wrong,
   overstated, or surprising and not mentioned.

Change the text until the reader's account is right and the open questions that matter are
answered. Print what the reader gets with:

```sh
cargo doc -p edd-journal-protocol --no-deps
scripts/rustdoc_text.py target/doc/edd_journal_protocol
```

## Verification for a scoped documentation pass

Run the following for each crate that you changed (here `edd-reader-client`):

```sh
cargo test -p edd-reader-client --doc
cargo doc -p edd-reader-client --no-deps --document-private-items
git diff --check
```

Check intra-doc and relative documentation links. Inspect the generated public
and private pages to see that the concepts, calling sequence, and error
contracts are discoverable. Record the reviewed scope and verification limits.
Do not run server-starting tests without separate authorization; see the
[repository verification guidance](AGENT-CONTEXT.md#verification).
