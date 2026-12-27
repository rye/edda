# Plan a Grand Tour

A Grand Tour answers one question: I have two hours, what should I do? You choose an aim and the time that you have.
Eddington looks for what is worth doing nearby, puts the best of it into that time, and plots the jumps in between. Then an
[expedition](EXPEDITION-PROGRESS.md) follows it.

## Use it

1. Press **Fly to → Grand Tour** in the toolbar of the galaxy map, or **Plan a Grand Tour** in the **Expedition** panel.
   `/explorer?trip=plan` opens it too.
2. Choose the aim, the time and the jump range, and press **Plan my tour**. It can take 20 seconds, and you can cancel.
3. Look at the stops. Each has what to do there, why, about how long it takes, and the jumps to it. A pump marks a star that gives fuel.
4. **Drop** takes a stop out, and **Earlier** and **Later** move it. Each plans the rest again, from the same start. **Pin** keeps a
   stop in the next plans until you unpin it. If a plan can't have it, it is listed apart.
5. **Start this tour** begins an expedition. If one is active, the tour becomes its next leg.

To change your mind on the way, press **Change aim → Plan a Grand Tour**. The new plan begins where you are, with the time
that is left of what you planned. With less than 10 minutes left, you say how long you want to go on.

## The aims

| Aim | Looks for | Ends |
| --- | --- | --- |
| **Payday** | Planets that are worth a scan and a map | Where you can sell the data, or in a system that you name |
| **First Light** | Systems with gaps in the public records, and planets that a report called untouched | At the last stop, where you can sell, or in a system that you name |
| **Scenic Route** | The way to a system, with sights that are worth a detour | In that system |

- **Payday** keeps a tenth of the time free for what goes wrong. If no place to sell fits into the time, it says so and plans without one.
  It asks for the pad that your ship needs. If the ship isn't known, it shows the pads of the place, and you check them.
- **First Light** finds chances. That nobody reported a place doesn't mean that nobody was there. Best are systems without any scan on
  file, then those that lack a number of bodies or some of them. Near Sol there are none without a scan. So with enough time the tour
  leads some hundred light-years out, to where samples in six directions have the most of them.
- **Scenic Route** plots the straight way first. The stops may add as many jumps to it as you allow, 10 if you say nothing. If that way
  can't be plotted in time, it says so, and nobody knows how many they add.

The sights are black holes, Wolf-Rayet and neutron stars, white dwarfs, Earth-like, ammonia and water worlds, planets that circle each other
closely, rings above ground that you can land on, rings that reach far out, and planets with many kinds of life. Rare ones count for
more. Another one of the same kind counts for less, and so does another one on the same part of the way. Credits are shown and decide nothing.

What you have scanned, mapped or walked on is never offered again, sold or not. That comes from your own journal, so what it lacks
can still turn up.

## The time

Each number is a range. It comes from your own journal once that has ten samples of a kind: the middle one is the likely time, and
the middle half of them is the range. Before that it is a guess, and **How the time is worked out** says which one it is.

| Number | From |
| --- | --- |
| A jump | One arrival to the next, with nothing but a discovery scan in between |
| Each body to find | The discovery scan until all bodies were found |
| Flying to a planet and mapping it | How many times as long as usual it took you |
| Landing | The map of a planet to the first step on it |

The newest 200 samples of a kind count. A long pause is no sample. Refueling, repairs, fights and breaks are not in the plan.

## What the plan can't know

- **Credits are estimates** for a scan and a map of a planet that others did before you. Bonuses and biology are not in them. Biological
  signals are shown if somebody counted them.
- **Reports are partial and of different ages.** Each task says when somebody last reported it.
- **Range.** The form fills in what your ship jumps with a full tank and no cargo, worked out from its last loadout. It is a little
  less than the real one. With cargo, enter less.
- **Routes** go through reported systems only, with the [rules and limits of the plotter](ROUTES.md). There are three answers for a leg:
  a route, none with this range, or a search that stopped early. After the last one the plan goes on with an estimate and says so.
- It is a good tour, not proof of the best one. If the time was up before every route was worked out, it says that it is the best so far.

## How it plans

1. With a destination it plots the way there without any stop.
2. It searches the [bodies](GALAXY-SEARCH.md) and systems around the start, or along the way. More time or more extra jumps reach farther:
   up to 480 light-years, and up to 900 for systems without a scan. It estimates each task, and drops what the commander did.
3. It makes a first plan with jumps in a straight line, and keeps up to 63 places that are in good plans, or 32 if they are far apart.
4. It counts the real jumps between those, and plans with them. A plan takes the stop that brings the most for its cost, again and again, then
   tries other orders and swaps. The work has a fixed limit.
5. It plots the legs. If one takes longer than it looked, it plans again, up to four times. A tour that ends anywhere loses its last stops
   if they don't fit.

A tour has 60 stops at most, and its end. When it has as many and much of the time is left, rich stops replace poor ones, and the plan says
that it is full. The search has 14 seconds, and the request 20. One tour is planned at a time, on a database connection of its own that no
other search waits for. When the client goes away, the search ends and the connection is closed.

A system without any scan is left out if somebody typed its name. The game names a star by its sector, such as `Synthuea AB-C d1-2`, and
nearly every star that lacks a scan has such a name. The others are locked, renamed, or not in the game at all.

## The API

`POST /v1/galaxy/search/grand-tour`, and the MCP tool `galaxy_grand_tour`. The dashboard has the same under
`/v1/dashboard/search/galaxy/`.

```json
{"aim": "payday", "minutes": 120, "rules": {"jump_range_ly": 42.5, "scoopable_every": 4}}
```

| Field | Meaning |
| --- | --- |
| `aim` | `payday`, `first_light` or `scenic_route` |
| `minutes` | 10 to 1440. Optional for `scenic_route` |
| `rules` | Those of a [route](ROUTES.md#ask). `jump_range_ly` is needed |
| `from_system`, `to_system` | Names or addresses. Without a start, the last confirmed place of the commander. `scenic_route` needs `to_system` |
| `extra_jumps` | For `scenic_route`, 0 to 200, 10 if left out |
| `look_for` | `credits`, `new_bodies`, `footfalls`, `firsts`, which is both of these, or `sights`. A `payday` is for credits, and only a `scenic_route` for sights |
| `sell` | Whether to end where the data can be sold. If left out, a `payday` does. Not with `to_system` |
| `min_pad`, `max_arrival_ls` | For the place to sell, and for everything. 10,000 light-seconds if left out |
| `stops` | Up to 60 of an earlier plan, in the order to keep. With `pinned` a stop has to be in the tour. Others can come between them |
| `dropped` | Up to 60 addresses to leave out |

| In the answer | Meaning |
| --- | --- |
| `stops` | Each with its `role` (`visit`, `sell`, `destination`), `tasks`, `jumps`, `route`, and the time for `travel` and `stay`. `route` is null if the jumps are an estimate |
| `tasks` | `what` is `map`, `land`, `see` or `find`: all bodies of the system. `find` has the `state` `unscanned`, `no_total` or `missing_bodies`, and `see` has the `sight` |
| `direct_jumps` | The jumps without any stop. Null without a destination, or if that way could not be plotted |
| `end` | `anywhere`, `sells`, `nowhere_to_sell` or `destination` |
| `time`, `budget_seconds`, `reserve_seconds` | In seconds. A time has `low`, `likely` and `high` |
| `worth` | What all of it could bring |
| `pace` | Each number with its `samples`, and `is_own` if it is from the journal |
| `is_plotted` | Whether every leg has a route |
| `is_best_so_far` | A route or the planner was cut short, so another plan can be better |
| `is_search_cut_short` | Not everything around was looked at |
| `is_full` | The tour has as many stops as it can, and much of the time is left |
| `is_history_known` | False if the journal could not be read. With a `from_system` there is a plan all the same, at the usual pace |
| `is_out_of_range` | No route was found with this range to the destination, to a pinned stop, or to anything that there is to do |
| `is_over` | The pinned stops, or the way to the destination, take more than was asked for |

The errors are those of the [other searches](GALAXY-SEARCH.md#errors), and `grand_tour_busy` with 503 while another tour is planned.
An answer can't be continued. Nothing of a plan is stored until it starts an expedition.
