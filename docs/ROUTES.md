# Plot a route

`POST /v1/galaxy/search/route` and the MCP tool `galaxy_route` look for a way from one
system to another with few jumps. The dashboard has the same route under
`/v1/dashboard/search/galaxy/`.

The route goes only through systems that somebody reported. If there is none, that says
nothing about the galaxy: a system on the way may be missing in the records.

This is not the route that the commander has plotted in the game. That one is in
[`get_current_route`](COMPANION-FILES.md#plotted-route-history).

## Ask

```json
{"from_system": "Sol", "to_system": "Achenar",
	"rules": {"jump_range_ly": 42.5, "scoopable_every": 4}}
```

`from_system` and `to_system` take a name or an address. Without `from_system` the route
starts in the last confirmed system of the commander.

| In `rules` | Meaning |
| --- | --- |
| `jump_range_ly` | The farthest that the ship jumps, 1 to 500. Needed |
| `first_jump_range_ly` | The range of the first jump, if it differs. If it is shorter, the route can come back to the start and jump farther from there |
| `scoopable_every` | Stop at a star that gives fuel at least once in so many jumps, 1 to 100. Without it fuel doesn't matter |
| `avoid_remnants` | No stop at neutron stars and white dwarfs, except at the start and the end, and for a boost |
| `neutron_boost` | Jump four times as far from neutron stars |
| `white_dwarf_boost` | Jump one and a half times as far from white dwarfs |

**Range.** A ship jumps less far with more fuel and cargo. Eddington has no fuel model,
because that needs the mass, the drive and its engineering. Give the range with a full tank
and the cargo aboard, and every jump of the route is possible.

**Fuel.** Every jump counts the same. The tank is full at the start, and the end may be the
last stop that it reaches. Stars of class O, B, A, F, G, K and M give fuel, with their giants
and supergiants, as in the [expedition planner](EXPEDITION-PLANNER.md#jumps-and-fuel). A star of an
unknown class never counts.

**Boosts** are only used if the request turns them on. They damage the drive, and white
dwarfs are dangerous. With `avoid_remnants` a route stops at such a star only if it needs the
boost for the next jump.

## The answer

| Field | Meaning |
| --- | --- |
| `status` | See below |
| `stops` | From the start to the end: `address`, `name`, `position_ly`, `star_class`, `scoopable`, `jump_ly`, `boost`, `updated_at` |
| `jumps`, `distance_ly` | Of the whole route |
| `straight_line_ly`, `fewest_possible_jumps` | The distance, and the jumps that it takes at least. Nothing is known about systems for this |
| `is_fewest` | `true` if no route through reported systems has fewer jumps. `false` if there may be one |
| `jumps_since_fuel` | At the end of the route. Null without `scoopable_every` |
| `cut_off` | `start` or `end`: every reported system that can be reached from this end was looked at, so a wider search doesn't help. Systems can be missing in the records there, but the range, the fuel rule or avoided stars can be the cause as well |
| `nearest_reached` | Without a route: the `system` nearest to the end that the ship can get to, the `jumps` to it, and `left_ly` from there |
| `searched` | `corridor_ly`, `systems` and `crowded_cells`, as explained [below](#how-it-searches) |
| `start_context` | How the start was found |

Null means unknown. A stop without `updated_at` is usually known only from plotted routes.
Such systems exist, so they are stops like any other. `scoopable` is null if nobody
reported the class of the star.

| `status` | Meaning |
| --- | --- |
| `found` | There is a route |
| `not_found_in_corridor` | None goes through the systems that were read. These are all that are reported within `corridor_ly` of the straight line, unless `crowded_cells` is above 0 |
| `out_of_time` | The time was up first. `nearest_reached` is from what was read until then |
| `read_limit` | There were too many systems or map cells to read first |

## Rust caller contract

The search crate returns a `Route` outcome with four variants matching these
statuses. A found route carries an `Itinerary`, whose read-only stops include
both endpoints and whose jump count and total distance describe those stops.
A same-system itinerary has one stop and zero jumps; distinct systems at the
same position still require one jump. The three unsuccessful variants carry
search coverage and any nearest-reached or cut-off evidence, not an itinerary.
An invalid request or database failure is a separate error.

The HTTP and MCP responses retain the flat JSON fields above: unsuccessful
outcomes serialize with empty `stops`, null `jumps`, `distance_ly` and
`jumps_since_fuel`, and false `is_fewest`.

## Limits

- The two systems can be 5,000 light-years apart, if the straight line takes no more than 300
  jumps. For more, choose a system on the way and plot the route in parts. Long trips from
  neutron star to neutron star need that too.
- **Permits are not in the records**, so a route can go through a system that needs one.
- Heat, damage, repairs and the exact use of fuel are not looked at. Check the route in the
  galaxy map of the game before you go.
- The errors are those of the [other searches](GALAXY-SEARCH.md#errors). An answer can't be
  [continued](GALAXY-SEARCH.md#continue-a-partial-search), and [people without an
  account](PUBLIC-SEARCH.md) can't ask for a route.

## How it searches

1. It reads the map cells within 12 light-years of the straight line, with the index of the
   map. A cell is 32 light-years wide. Of a crowded cell it reads any 96 systems, or 256 with
   boosts, and more if the jumps are short.
2. It goes jump by jump: what one jump reaches, then what a second one reaches from there.
   So the first route that gets to the end has the fewest jumps through what was read. Of
   those with as few it takes the shortest. With `scoopable_every` a slightly shorter one is
   possible. Two systems at the same position are one jump apart, like any others: the game
   has them as two places, and nothing says that it refuses such a jump.
3. Without a route it reads more of the crowded cells, four times as many systems each time.
   When it has them all, or there is no room for more, it reads a wider corridor. The widest
   is as wide as the straight line is long or four jumps go, and 1,000 light-years at most.
4. With a route it goes on in the same way only if the route has more than 5% more jumps than
   the straight line needs, or if boosts are on, and stops when that doesn't help.

A route holds about 300,000 systems and 80,000 cells at most, and has the time of any other
search. `crowded_cells` counts the cells of the corridor of which only a part was read. A
route can go through the rest of them.

`is_fewest` is certain in two cases: the route has as many jumps as the straight line needs,
or everything was read that a shorter route could go through.

The first statement reads 64 cells, and later ones more if that was quick. So a slow disk
costs one small statement when the time is up, not everything.

Measured in made-up regions on a laptop, with the pages in memory and a range of 50
light-years unless the table says otherwise:

| Systems in a cell | Length, ly | Time, ms | Jumps, and at least | Systems read |
| ---: | ---: | ---: | --- | ---: |
| 230, as near Sol | 1,000 | 86 | 21, 20 | 42,817 |
| 230 | 5,000 | 205 | 103, 100 | 60,672 |
| 230, with neutron boosts | 5,000 | 176 | 27, 26 | 152,645 |
| 230, with a range of 20 | 2,000 | 397 | 106, 100 | 229,649 |
| 230, with a range of 6 | 200 | 30 | 52, 34 | 23,688 |
| 30 | 5,000 | 106 | 104, 100 | 57,102 |
| 1, as at the rim | 5,000 | 106 | 127, 100 | 33,994 |

With pages that come from the disk it takes longer, and nobody has measured how much on a
whole galaxy. Nearly every system is on another page. An index that also has the position and
star class would need a tenth of the pages, but about 10 GB for the whole galaxy. To measure
again:

```sh
cargo test --release -p edd-galaxy-search --test routes -- --ignored --nocapture manual_
```

## From Rust

`edd_galaxy_search` has three functions. All take `RouteRules` and a time.

| Function | Answer |
| --- | --- |
| `plot_route` | One `Route` between two `Place`s |
| `plot_legs` | A `Route` for each leg through 2 to 64 places in their order, up to the first that is not found. The tank goes on from leg to leg, and the legs share what was read. Each leg can hold as much as a single route, and has a fair share of the time to make its route better |
| `count_jumps` | A `JumpTable`: `jumps[from][to]` between each two of 2 to 64 places |

The numbers of `count_jumps` are of routes that exist. There can be shorter ones, because it
reads only 48 systems of a crowded cell first, and more only if numbers are missing or far
above what the straight line needs. Every pair begins with a full tank.

It is meant for stops that are near each other. Of stops that are far apart it reads what is
between the nearest pairs first, up to 50,000 systems, and counts. Then it reads up to 120,000
systems and counts again. If a limit ends that, the missing numbers are null, and `status` is
`out_of_time` or `read_limit`.

Measured in the regions above, the slowest of them:

| 64 stops within | `count_jumps`, s | `plot_legs`, s |
| ---: | ---: | ---: |
| 300 light-years | 0.6 | 0.3 |
| 1,000 light-years | 2.3 | 0.6 |
| 3,200 light-years | 3.6, with a quarter of the numbers missing | 3.3 |
