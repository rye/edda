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

## Verification for a scoped documentation pass

Run the following for the reviewed package (here, the initial
`edd-reader-client` pilot):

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
