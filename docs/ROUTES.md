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
| `first_jump_range_ly` | The range of the first jump, if it differs |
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
| `cut_off` | `start` or `end`: every reported system that can be reached from this end was looked at, so a wider search doesn't help |
| `nearest_reached` | Without a route: the `system` nearest to the end that the ship can get to, the `jumps` to it, and `left_ly` from there |
| `searched` | `corridor_ly`, `systems` and `crowded_cells`, as explained [below](#how-it-searches) |
| `start_context` | How the start was found |

Null means unknown. A stop without `updated_at` is usually known only from plotted routes.
Such systems exist, so they are stops like any other. `scoopable` is null if nobody
reported the class of the star.

| `status` | Meaning |
| --- | --- |
| `found` | There is a route |
| `not_found_in_corridor` | None goes through the reported systems within `corridor_ly` of the straight line |
| `out_of_time` | The time was up first |
| `read_limit` | There were too many systems to read first |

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
   map. A cell is 32 light-years wide.
2. It goes jump by jump: what one jump reaches, then what a second one reaches from there.
   So the first route that gets to the end has the fewest jumps through what was read. Of
   those with as few it takes the shortest. With `scoopable_every` a slightly shorter one is
   possible.
3. Without a route it reads a wider corridor and tries again. The widest is as wide as the
   straight line is long or four jumps go, and 1,000 light-years at most.
4. With a route it goes on only if the route has more than 5% more jumps than the straight
   line needs, or if boosts are on, and stops when a wider corridor doesn't help.

In a crowded cell it reads any 96 systems, or 256 with boosts. `crowded_cells` counts those
cells. One request reads about 300,000 systems and looks at 80,000 cells at most, and has the
time of any other search.

`is_fewest` is certain in two cases: the route has as many jumps as the straight line needs,
or everything was read that a shorter route could go through.

Measured in made-up regions on a laptop, with the pages in memory and a range of 50
light-years. Under load it took about twice as long:

| Systems in a cell | Length, ly | Time, ms | Jumps, and at least | Systems read |
| ---: | ---: | ---: | --- | ---: |
| 230, as near Sol | 1,000 | 59 | 21, 20 | 38,784 |
| 230 | 5,000 | 121 | 103, 100 | 60,672 |
| 230, with neutron boosts | 5,000 | 163 | 28, 26 | 145,038 |
| 30 | 5,000 | 81 | 104, 100 | 57,347 |
| 1, as at the rim | 5,000 | 90 | 128, 100 | 33,673 |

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
| `plot_legs` | A `Route` for each leg through 2 to 64 places in their order, up to the first that is not found. The tank goes on from leg to leg, and the legs share what was read |
| `count_jumps` | A `JumpTable`: `jumps[from][to]` between each two of 2 to 64 places |

The numbers of `count_jumps` are of routes that exist. There can be shorter ones, because it
reads only 48 systems of a cell and stops as soon as it has a number for each pair. Every pair
begins with a full tank. It is meant for stops that are near each other.

Measured in the regions above, the slowest of them on a busy laptop:

| 64 stops within | `count_jumps`, s | `plot_legs`, s |
| ---: | ---: | ---: |
| 300 light-years | 0.7 | 0.7 |
| 1,000 light-years | 3.4 | 1.6 |
