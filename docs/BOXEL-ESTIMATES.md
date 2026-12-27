# Estimates of missing systems

The records have only the systems that somebody reported. For a boxel, which is a
cube of one size class, [`boxel_estimate`](../edd-galaxy-search/src/boxel_estimate.rs)
estimates how many more there are. It also works where nothing is known, because
it goes by the neighbors.

An estimate says where to look. It names no system, it is not stored, and it does
not belong in any count of known systems.

## Ask for estimates

In Rust, `boxel_estimate::estimate_missing(db, request, time)` answers for every
boxel of one size class that has space in a box. The request as JSON:

```json
{"bounds": {"low_ly": [15, -25, 15], "high_ly": [175, 55, 175]}, "size_class": "d"}
```

The same from a shell, with a read-only login in `DATABASE_URL`:

```sh
cargo run -p edd-galaxy-search --example boxel_estimates -- d 15 -25 15 175 55 175
```

The API answers the same JSON at `POST /v1/galaxy/search/boxel-estimates`, with the
[reader credential and limits of the other searches](GALAXY-SEARCH.md) and the default
time. The dashboard shows the answers as
[Estimate unlisted systems](EXPLORATION-POTENTIAL.md#estimate-unlisted-systems) on the galaxy map. There is no MCP
tool for it.

| Limit | Value |
| --- | --- |
| Boxels in one answer | 512 |
| Map columns of 32 × 32 light-years to read, neighbors included | 16,384. That is one boxel of class `h` at a time. |
| Time | What the caller gives, `DEFAULT_TIME` is 4 seconds |
| Statements | One for the time, and one that reads the map index |

A larger request is refused. Split it, and use `first_address` to leave out boxels
that two parts have in common: a boxel is always estimated as a whole, also if the
box cuts through it.

On a laptop with 3 million made-up systems in 1,120 × 640 × 1,120 light-years, all
in memory, 512 boxels of class `d` took 0.9 seconds and one took 0.7 or less. Reads
from disk take longer.

## Read an answer

Each boxel has `known_systems`, `highest_number` and `numbered_gaps`, which are
facts, and a `state`:

| `state` | Meaning | `known_systems` |
| --- | --- | --- |
| `estimated` | `additional` is the estimate. If it is near zero, the region is thin or completely reported. | A number, often 0 |
| `insufficient` | The records were read and do not say enough. `reason` is `unknown_reporting`, `few_neighbors` or `unbounded`. This is not a low estimate. | A number |
| `unavailable` | The records were not read in the time. Nothing is known here. A partial read is never used, because it would look like a thin region. | `null` |

- `additional` is everything that is not known: `numbered_gaps` and
  `beyond_numbers`, the systems with a number above the highest known one.
- `expected` is a mean. `low` and `high` are the 10% and 90% quantiles.
- `confidence` is `low` with fewer than 10 completely reported neighbors, with
  fewer than 50 numbers to judge the reporting by, or with a known number that is
  far above what the neighbors suggest. Show such boxels, but mark them. Do not
  rank them with the supported ones.
- `evidence` has the numbers behind it: neighbors, how many have reports, how many
  completely reported ones they are worth, the reported share, and systems per
  boxel around here.
- `read_at`, `newest_report_at` and `model` say which records and which version of
  the calculation an answer is from. The same version gives the same numbers for
  the same records. The tables change all the time, so keep `read_at` with an
  answer. It is not the generation of the map tiles.

## Count each system once

- **Classes.** A system has one address, and that has one class and one cube.
  Boxels of different classes share space but no system. So `expected` can be added
  over boxels and classes. `low` and `high` cannot.
- **Gaps.** `additional` already has the numbered gaps. Next to a list of missing
  numbers from elsewhere, add only `beyond_numbers`.
- **Projections.** Bounds are three-dimensional. An estimate for a hole in a flat
  map is the sum over boxels at every height, not one boxel times the thickness of
  the disk.

## How it works

1. **How much is reported.** The game numbers the systems of a boxel from zero. If
   number 9 is known, and so are three of the nine numbers below it, a third is
   reported. The highest number itself does not count. The boxel, those of the two
   classes below in the same cube and the one above it are taken together, and
   pulled a little toward the share of the whole neighborhood. This accounts for
   routes: next to one, little is known and the share says so.
2. **How dense the neighborhood is.** Known systems of the neighbors, divided by
   the shares. Neighbors are the cubes up to 3 along x and z and 1 along y. Classes
   `f` to `h` have none along y, and `g` and `h` fewer along x and z, so all of
   them are at a similar height and distance from the center of the galaxy. A
   neighbor counts if boxels of other classes have a report there or right beside
   it. Its own class does not decide, because leaving out neighbors
   without systems would make thin regions look dense.
3. **The boxel itself.** Its number of systems gets a negative binomial
   distribution with that density, as wide as the neighbors differ. Its own numbers
   and the reported share cut that down. Without any report in its place, nothing
   does: no reports are no evidence of no systems.

There is no estimate with less than 12 numbers to judge the reporting by, if one
sequence has more than half of them, or with neighbors worth less than three
completely reported ones.

That the numbering starts at zero and has no holes is what the records and players
suggest. The game does not document it. The estimate from the highest number is the
[German tank problem](https://en.wikipedia.org/wiki/German_tank_problem).

## Backtest

```sh
cargo test -p edd-galaxy-search --lib boxel_estimate::backtest -- --nocapture
```

The [backtest](../edd-galaxy-search/src/boxel_estimate/backtest.rs) makes up regions
of 1,280 × 640 × 1,280 light-years, dense on one side and thin on the other, with
more variation between boxels than chance gives. Reports are uneven: a different
share in each cube of 320 light-years, almost everything along three routes, and
nothing in 30 balls. Then it takes away whole cubes of 160 light-years, a corridor,
and the upper half of the numbers of some boxels. No neighbor inside a cube or
corridor that was taken away has reports either. The table is about class `d` with
seeds that were not used to choose the constants. It compares the estimate with

- the **baseline**: as many systems as the neighbors have reports on average, and
- **highest numbers**: the same with the highest number in place of the reports.

Error is the mean absolute difference from the true number of missing systems.
Yield is the share of all missing systems in the tenth of the boxels that rank
highest. All three are scored on the boxels with an estimate.

| Boxels | Missing on average | Error: baseline | Highest numbers | Model | Yield: baseline | Highest numbers | Model | Truth in the interval |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| All, 7,433 | 2.89 | 2.54 | 1.25 | 1.25 | 23% | 30% | 31% | 90% |
| Cubes taken away, 659 | 4.31 | 3.19 | 2.34 | 2.00 | 24% | 25% | 24% | 90% |
| – dense half, 376 | 6.84 | 4.97 | 3.50 | 2.88 | 16% | 16% | 16% | 86% |
| – thin half, 283 | 0.95 | 0.84 | 0.79 | 0.84 | 30% | 31% | 33% | 96% |
| Corridor taken away, 82 | 2.61 | 2.07 | 1.34 | 1.46 | 29% | 46% | 48% | 85% |
| Upper numbers taken away, 559 | 3.44 | 2.87 | 2.10 | 2.20 | 19% | 25% | 28% | 70% |
| Near a route, 308 | 3.61 | 3.34 | 1.05 | 1.03 | 12% | 26% | 28% | 89% |

What this shows:

- Against the baseline the error is a quarter to a half lower in every group but
  the thin half, where it is the same. The ranking of all boxels is better, but
  among cubes without any report it is not.
- Highest numbers alone do almost as well. The model adds a smaller bias in empty
  cubes (−0.7 against −1.9 systems), an interval, and a way to abstain.
- 759 more boxels have no estimate. They miss 0.24 systems on average, so
  abstaining does not mean that nothing is there.
- If only low numbers are known, the model guesses too few, and the interval has
  the truth in it 70% of the time instead of 80%.
- A mix of stars, tested as the number of smaller systems in a boxel against its
  neighbors, made the error slightly worse (1.31). It is not used. Distance to
  landmarks was not tested, because the records have no list of them.

### Limits of the test

- **Real systems that are not reported are not known.** Taking reported systems away
  and finding them again measures how well a method guesses *reports*. In the same
  test the baseline wins by that measure, with an error of 1.15 against 2.19,
  although it is farther from the truth. So a test with real records can find a
  mistake but cannot show how many systems are missing. That takes a boxel that
  somebody searched to the end.
- The made-up galaxy has the same rules of numbering that the model assumes. How
  much better than the baseline it is in the real galaxy is not known.
- Only class `d` was tested against the truth. For other classes, tests only
  check that there is an answer.

### Limits of the estimates

- Reports that prefer some classes, or low numbers, bias the share. A made-up
  preference of 1.6 times per class left the error at 1.28.
- Neighbors are taken to be like the boxel. At the edge of a cluster, a spiral arm
  or a thin layer they are not.
- Systems whose recorded position is outside their boxel can be left out.
