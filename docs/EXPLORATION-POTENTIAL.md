# Exploration potential on the galaxy map

**Color by → Exploration potential** in the [galaxy explorer](../apps/edd-ui/README.md#galaxy-explorer)
shows where the records probably have the most systems missing. It combines
[estimates of missing systems](BOXEL-ESTIMATES.md) with
[gaps in the numbers of known names](BOXEL-GAPS.md).

The layer says where to look. It does not prove that a system exists, does not
say where in a cube it would be, and is not a survey of the galaxy.

## Read the colors

The measure is the expected number of additional systems in one cube of one size
class. “Additional” means missing from this catalog. Players may have visited
these systems without contributing to the catalog.

| Mark | Meaning |
| --- | --- |
| Yellow | High: 10 or more |
| Orange | At least 2 and fewer than 10 |
| Purple | Low: under 2. The cube is thin, or most of it is reported. |
| Colored outline without a fill | The same bands, but the estimate has little evidence |
| Gray with a diagonal line | No estimate, because the records do not say enough. The cube can have many missing systems or none. |
| Gray broken outline | The records were not read. Nothing is known. |

The bands do not move with the view, so a color means the same number everywhere
for one size class. Compare colors only between cubes of the same class: a cube of
class `e` has eight times the space of one of class `d`.

Report age, the "Not seen in" threshold and the number of known systems do not set
the color. A busy region with complete records is purple, and so is a thin one. The
points and haze below the cubes are the known systems, as in the realistic reading.

## Which space is counted

The panel names the bounds along X, Y and Z. They are always whole cubes, so they
reach a little past the edge of the view or of the drawn box.

- **One height.** The map shows one layer of cubes, at the height of the view's
  target, in 2D and in 3D. Nothing above or below is counted or guessed. **Lower** and
  **Higher** move by one cube.
- **One size class.** The layer takes class `d`, with cubes of 80 light-years, and
  `e` for views that are too large for `d`. Another one can be chosen. Other classes
  share the same space but none of the same systems, so what they miss is not in the number.
- **At most 512 cubes**, and fewer if their neighbors make too much to read. If the view
  or box has more, the cubes around its middle are used, and the panel says so.

## Read the panel

| Line | Meaning |
| --- | --- |
| Known systems | Reported systems of this class in all cubes that were read |
| Estimated additional systems | The sum of the expected numbers of the cubes with an estimate |
| Of these, gaps in the numbers | Numbers below the highest known one that nobody reported |
| Of these, above the highest numbers | The rest of the estimate |
| Gaps in cubes without an estimate | Gaps that are not in the sum, because their cubes have no estimate |
| Cubes with an estimate, Too little evidence, Not read | How much of the area the sum is about |

The gaps are a part of the estimate. Do not add them, or the names from **Find names**,
to it.

Each cube in the list shows the model's 10th and 90th percentiles. The real
coverage of this interval is unknown. In one simulation where the higher numbers
were hidden, only 70% of the true counts fell inside the range. The ranges of
several cubes cannot be added, so the sum has none. Supported estimates come before
those with little evidence, however high these are.

"Records read" and "newest report" are about the estimates. The map tiles are a separate
copy of the records with a time of their own, which the panel also gives.

## Check a candidate in the game

1. Choose a cube in the list or on the map. With the keyboard, Enter on the map opens the
   one at its center.
2. Press **Find names** and copy one. Names come only from gaps. A cube without a gap can
   still have an estimate, but there is no name to try.
3. Search for the name in the galaxy map of the game, and follow
   [the steps for a candidate](BOXEL-GAPS.md#check-a-candidate-in-the-game).

The bounds of the cube are a search volume, not a position. The system can be anywhere in it,
and some numbers are not in use. A measured position exists only once somebody reports the system.

## Plan a trip

**Plan expedition** orders the systems of the area that are known and incomplete into a trip.
Cubes and names are not part of it until somebody reports the system.
[Plan an expedition](EXPEDITION-PLANNER.md) explains the choice and its limits.

## Ask the API

The dashboard uses two routes that need the reader credential. Both only read.
`POST /v1/galaxy/search/boxel-estimates` takes the bounds and one size class:

```json
{"bounds": {"low_ly": [15, -25, 15], "high_ly": [175, 55, 175]}, "size_class": "d"}
```

[Estimates of missing systems](BOXEL-ESTIMATES.md) has the limits and the fields of the answer.
Names come from [`boxel-gaps`](BOXEL-GAPS.md). The dashboard asks for names only when somebody
presses the button, and for estimates only while the layer is chosen and the map has been still
for 0.3 seconds. If the view changes, it cancels the request for the last one.

With an API that does not have the route, the panel says that the search is not available. The
map and its other layers go on as before.

## Limits

- How close the estimates are in the real galaxy is not known. They were tested with
  made-up regions, and only for class `d`. See [the backtest](BOXEL-ESTIMATES.md#backtest).
- Among cubes without any report, the order is no better than one by reported neighbors.
- A cube of one height says nothing about the whole column in a 2D view.
