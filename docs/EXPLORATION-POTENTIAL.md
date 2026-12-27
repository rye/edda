# Exploration potential on the galaxy map

**Color by → Exploration potential** in the [galaxy explorer](../apps/edd-ui/README.md#galaxy-explorer)
shows the stars whose place is known and of which nobody has shared a scan. In 2D and 3D and at every
zoom, it leads to places where a first discovery is still possible.

It is a chance and not a promise: others may have been there without sharing it.

An advanced part, [Estimate unlisted systems](#estimate-unlisted-systems), guesses where systems are missing
from the catalog altogether.

## What counts as a star without a scan

A system with a position counts if all of these are true:

- Nobody reported how many bodies it has, so no honk is on file (`body_count` is null).
- The catalog has no star or planet of it. Anything that names one counts as a scan, even without details.
- Nobody is known to live there (`population` is null or 0). A populated system is no discovery, even if no scan is on file.

A barycenter, or a body of which only signals are known, is no scan. Except for the population, this is the same as
`reported_total` null and `cataloged` 0 under [gaps in the catalog](GALAXY-SEARCH.md#gaps-in-the-catalog).
The state `no_total` there is wider, because it includes systems with known bodies and no total.

The light, the totals and the list use the same rule. Three kinds are in the number, and the list tells them apart:

- **Known only from a plotted route.** The system was a waypoint of somebody's route, and nothing else names it
  (`route_only` in the search).
- **No dated visit.** Something else names it too, for example a carrier, but no report has a time at which
  anybody was there.
- **Visited.** Somebody was there and shared no scan.

The map is as old as its tiles. The list asks the catalog again by the same rule, and leaves out what has a scan by now.

A build with `--unscanned-check totals` skips the second condition. The light then also has systems whose bodies
were scanned before anybody reported a total. The list leaves them out, and the panel says so.

## Read the map

- **Brightness** is the number of stars without a scan, per square light-year of the view.
- **Color** is their share of the known stars there, from dark blue for few to yellow for all.
- **Up close**, a large yellow point has no scan, and a small dark one was scanned.

So a crowded region where nearly all stars are scanned stays dark, and so does a busy route. In 3D the light
fills the measured heights, and the height range works as in the other readings.

A map whose tiles are from before [format 3](design/GALAXY-EXPLORER.md#tile-format-3) knows only the stars without a
dated visit. The panel says that the map was not updated for this yet.

## Use the list

The panel lists the ten nearest stars without a scan, with distance, star class, and what is known of a visit. The list begins at your last confirmed position, or in the middle of the view if that is unknown.
Press a spot on the map to look there, or choose under **Near**.

In a crowd where all are scanned, the nearest one can be far away. If the list is short, the panel says how far it
looked, and **Look farther** goes on. It says that there are none only if the map has no more. If a part of the map
could not be read, it says that instead.

The panel looks again when the view has been still for 0.7 seconds, and not while it is folded.

On the map, each star of the list has its number and four yellow corners around it, once the view is close enough to
tell them apart. The marks stay while the panel is folded. The stops of a trip have orange diamonds, its trail is a
teal line, and bookmarks are small ribbons. Each of them can be hidden without the others.

The bookmark button beside a name [keeps the star](BOOKMARKS.md). **Fly there** selects the star on the map. **Plan expedition to these** gives the list to the
[planner](EXPEDITION-PLANNER.md) as targets.

## Near the commander

**Commander → Exploration** has a card, **Unscanned nearby**, with up to five pockets within 250 light-years of the
last confirmed position. Each has the number of stars without a scan within 20 light-years of a system to fly to, and
**Show on the map** opens the map there with this layer on.

The best pocket has the most stars for its distance: at 100 light-years it needs twice as many as one right here. Pockets
do not share stars. The count is from the map. The system to fly to and the two next to it are checked with the catalog.
Those that somebody has scanned since no longer count, and the card then looks for the best pockets again.

The card reads at most 24 map tiles with single systems, and the few above them, which the browser keeps. It names up to
15 stars with one request, and with at most three more if some of them have a scan by now. It repeats that
when the commander is somewhere else, or after ten minutes when the page opens again. After a jump, the last pockets stay
until the new ones are there. In a crowd, such as the one around Sol, it looks less far than 250 light-years, and says how far.
There is no card while the position is unknown or the map has no single systems.

## The API behind it

Places come from the map's tiles. `POST /v1/galaxy/search/read-systems` gives their names, star
classes, first bodies and newer facts: for 25 addresses at first, and for up to 100 more at a time if so many have
a scan by now that fewer than ten are left. It ends at 225, and **Look farther** goes on. If the first request fails,
the list stays, without names.

## Estimate unlisted systems

**Estimate unlisted systems** at the end of the panel draws cubes over the map that show where the records probably
have the most systems missing. The browser remembers the choice. It combines
[estimates of missing systems](BOXEL-ESTIMATES.md) with
[gaps in the numbers of known names](BOXEL-GAPS.md).

It says where to look. It does not prove that a system exists, does not
say where in a cube it would be, and is not a survey of the galaxy. Some numbers were never in use, so a gap is
weaker evidence than a star with a known place.

### Read the colors of the cubes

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
light below the cubes is still that of the stars without a scan.

### Which space is counted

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

### Read the numbers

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

### Check a candidate in the game

1. Choose a cube in the list or on the map. With the keyboard, Enter on the map opens the
   one at its center.
2. Press **Find names** and copy one. Names come only from gaps. A cube without a gap can
   still have an estimate, but there is no name to try.
3. Search for the name in the galaxy map of the game, and follow
   [the steps for a candidate](BOXEL-GAPS.md#check-a-candidate-in-the-game).

The bounds of the cube are a search volume, not a position. The system can be anywhere in it,
and some numbers are not in use. A measured position exists only once somebody reports the system.

### Plan a trip through an area

**Plan expedition** orders the systems of the area that are known and incomplete into a trip.
Cubes and names are not part of it until somebody reports the system.
[Plan an expedition](EXPEDITION-PLANNER.md) explains the choice and its limits.

### Ask the API for estimates

The dashboard uses two routes that need the reader credential. Both only read.
`POST /v1/galaxy/search/boxel-estimates` takes the bounds and one size class:

```json
{"bounds": {"low_ly": [15, -25, 15], "high_ly": [175, 55, 175]}, "size_class": "d"}
```

[Estimates of missing systems](BOXEL-ESTIMATES.md) has the limits and the fields of the answer.
Names come from [`boxel-gaps`](BOXEL-GAPS.md). The dashboard asks for names only when somebody
presses the button, and for estimates only while they are switched on and the map has been still
for 0.3 seconds. If the view changes, it cancels the request for the last one.

With an API that does not have the route, the panel says that the search is not available. The
map and its other layers go on as before.

### Limits of the estimates

- How close the estimates are in the real galaxy is not known. They were tested with
  made-up regions, and only for class `d`. See [the backtest](BOXEL-ESTIMATES.md#backtest).
- Among cubes without any report, the order is no better than one by reported neighbors.
- A cube of one height says nothing about the whole column in a 2D view.
