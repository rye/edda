# Readability

Run `cargo run -p edd-readability` in the root of the workspace to list the functions that
are probably the hardest to read. For each, it also names parts that could be functions of
their own. Name files or directories to read only those.

It says where to look first, and nothing more. There is no limit that a function must keep,
and continuous integration does not fail for a high number. Some functions have to be long.
A rewrite that only lowers a number can make the code worse.

| Option | Effect |
|---|---|
| `--limit N` | Shows N functions instead of 20 |
| `--tests` | Also reads tests |
| `--format json` | Writes all numbers and parts as JSON |
| `--unformatted` | Lists the lines that `rustfmt` left alone, and fails if there are any |

It only reads the source text and needs no build of it, so it takes a second or two.

## What it measures

| Signal | Meaning | In the order |
|---|---|---|
| Variables | How many names the function gives, without its parameters | Yes |
| At once | The most variables and parameters that are still needed at one place | Yes |
| Cognitive complexity | Branches, more for nested ones; a `match` counts like one `if` | Yes |
| Widest condition | The most `&&` and `\|\|` in one condition | Yes |
| Not formatted | Lines that `rustfmt` left alone | Yes |
| Lines | Lines with code, without comments | No |
| Cyclomatic complexity | The ways through the function; each arm of a `match` is one | No |
| Early errors | How many `?` there are | Only in JSON |

`ensure!` counts as a branch. In macros that are not made of expressions, such as
`select!`, it goes by the words and signs, so the numbers there are rough.

Lines and cyclomatic complexity are only shown. A long table or list of settings has much
of both and is easy to read.

## Parts that could be functions

A part is a row of neighboring statements with variables that nothing outside of it uses.
As a function of its own, it takes them out of the way of the reader. The report lists what
it would need (its arguments), what it would give back (its result), and what only it uses.
This is what it said about a function that was split later:

```text
edd-runtime/src/backup.rs:618 backup
    329 lines, 69 variables with up to 26 at once, cognitive complexity 29, cyclomatic 38, widest condition 1
    lines 749 to 765 could be a function: it needs options, snapshot, commander, needs_index and gives raw_records, mirror; only it uses unmirrored, commander, count, mirror
```

A part has at least 10 lines and 3 variables of its own, at most 6 that it needs and 2 that
it gives, and at most half of the function. It never contains a `return`, or a `break` out
of a loop around it.

This is a suggestion from the names alone. It does not know types, so it can't tell that a
part changes something through a method, as in `list.push(...)`. The borrow checker can object
too. Whether the part has a purpose with a name is for the reader to decide. If it has
none, leave it. A function without such parts may simply be long because its subject is.

## How well the order fits

Two readers rated 50 functions from 1 to 10 without knowing any numbers, and a third rated
45 others after the order was fixed. The table has the rank correlation with their ratings,
where 1 is the same order and 0 is none. The readers were language models. The functions were
not drawn evenly: hard ones are more frequent than in the code.

| | First 50 | Other 45 |
|---|---|---|
| The order of this tool | 0.80 | 0.90 |
| Variables | 0.81 | 0.82 |
| Lines | 0.77 | 0.88 |
| Cyclomatic complexity | 0.60 | 0.84 |
| Cognitive complexity | 0.53 | 0.81 |

So the number of variables says as much as the length, and both say more than the branches
do. It misses what has no number: a name that means two things, a query that is put together
from fragments, or conditions that test the same flag again and again.

## Code that rustfmt skipped

`rustfmt` gives up on a whole statement, without a word, if a part of it can't fit on a
line. That is mostly a long string. It also leaves most macro bodies alone. `cargo fmt
--check` passes for both. `--unformatted` finds them by a comma or `=` without a space, and
by spaces instead of tabs. It ignores `json!`, where a compact style is common.

To fix such a place, split the string with `\` at the end of a line, which does not change
its value, and format again. In a `select!`, move the work of a branch to a function.
