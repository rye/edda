---
name: edd-readability
description: Find the functions in the Rust code that are hardest to read and rewrite them for a human reader without changing what they do. Use when asked to make code more readable, less ugly, simpler or shorter, to split long functions, or to look at complexity. For the public API of a crate, use edd-api-review instead.
---

# Make a function pleasant to read

The aim is code that somebody can open, follow and change without fear. The numbers of the
tool are only where to look first. Never rewrite to lower one.

## 1. Choose

Run the [tool](../../../edd-readability/README.md) on the workspace or on a path:

```sh
cargo run -p edd-readability -- edd-commander/src --limit 10
```

Open the functions and judge for yourself. Prefer one that people change often
(`git log --oneline -- <file>`) or where a mistake is expensive. Leave a function that is
long because its subject is, such as a table, a list of settings, or steps that read well
from top to bottom. Say that you left it, and why.

## 2. Understand

Read the whole function, its callers and its tests. Write down what must stay the same: the
results, the errors and which one comes first, the order of effects, locks, transactions,
what happens on cancellation, and the texts that callers or tests compare. If a behavior
looks wrong, note it for the user. Fix it separately or not at all.

If no test covers a behavior that the rewrite touches, add the test first.

## 3. Rewrite

- **Look at where variables are used.** If some belong to only one part, that part is a
  function. The tool names such parts. Take one only if you can name its purpose; the best
  name is often in a comment above it.
- **Give data a type.** Several values that travel together, a tuple with more than two
  parts, or a row that is read field by field belong in a struct. Several flags that depend
  on each other belong in an enum.
- **Name conditions.** Split a large condition into checks with an error of their own, as
  long as the order of errors stays. Compare values, not JSON texts, where a type exists.
- **Show SQL as SQL:** one readable text in one place, not fragments.
- Give a name the length of its life. A single letter is fine in a closure of one line.
- Let the function read as a list of its steps. Handle the exceptions first and leave.
- Remove a comment that a name now says. Keep each one that says why.

Don't add a trait, a generic or a layer for one user, and don't split what then can only be
understood together. If the reader has to jump more than before, put it back.

## 4. Check

- Compare old and new branch by branch, not only by the tests.
- Run `cargo fmt --all`, Clippy and the tests of the crate. See
  [verification](../../../docs/RUST-VERIFICATION.md).
- Read the result from the top once more, as somebody who does not know the old one. Is it
  clearly better? If not, throw it away.
- Ask an independent reader for a difference in behavior, with the old and the new code.

One function, or a few that belong together, make one pull request. Say what is easier now
and how you know that the behavior is the same.
