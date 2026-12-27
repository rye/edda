# Find where to help or hinder somebody

Name the powers, minor factions and superpowers that you support or oppose. The search lists
systems where something is at stake for them now, the most urgent first. In the dashboard it is
**Search → Politics**, for agents it is `galaxy_opportunities`, and in the API it is
`POST /v1/galaxy/search/opportunities`. It keeps nothing: the names are only in the request.

```json
{"near_system": "Sol", "radius_ly": 100, "filter": {
	"support": {"powers": ["aisling_duval"], "factions": ["Example Guild"]},
	"oppose": {"superpowers": ["federation"]}}}
```

| Filter | Meaning |
| --- | --- |
| `support`, `oppose` | Each takes `powers`, `factions` (names of minor factions) and `superpowers` (`alliance`, `empire`, `federation`). At least one name in all, at most 40. |
| `kinds` | Only these [kinds](#what-it-finds). All, if left out. |
| `include_outdated` | Also what was [last reported before a change](#how-old-a-report-is). `true`, if left out. |

A name counts more than a superpower, so you can support the Empire and oppose one of its
factions. A superpower stands for all minor factions with its allegiance, and only in conflicts
and where control is at stake. The same name on both sides is refused.

## What it finds

| `kind` | For those you support | Against those you oppose |
| --- | --- | --- |
| `hold_system` | A power's system is below its level, or was undermined more than reinforced this week and is close to dropping | – |
| `raise_system` | A power's system is close to the next level | – |
| `acquire_system` | No power controls the system and a supported one reaches it | Also names an opposed power that is ahead there |
| `undermine_system` | – | A power's system is below its level or close to dropping |
| `conflict` | A war, civil war or election, pending or active | The same, for the other side |
| `control` | The two strongest factions are nearly equal, and one of them has the system | The same, for its rival |
| `retreat` | A faction is about to leave | The same: keep it low |
| `expansion` | A faction is close to expanding | The same: pull it down, also above the threshold |

Each row has:

- `helps` and `hinders`: who gains and who loses.
- `why`: the numbers behind it. In a conflict or a contest for control, `work_for` is the faction to
  take the side of. `change_in_a_week` is how its influence moved, in percentage points.
- `certainty`: `reported` if the game itself said so, `likely` if it follows from reported
  numbers, `possible` if it is only close, unconfirmed or outdated.
- `actions`: what counts there in general. It doesn't say what is on offer today.
- `reported_at` and `outdated`.
- `score`: how urgent it is from 0 to 100, less a point for every 10 light-years, at most 20.
  The scores are a judgment, not a rule of the game. Outdated rows come after all others.

`looked_at` counts the inhabited systems that were compared, those that were `outdated`, and those
`without_report`. Nothing is known about the last ones, so they are never a "no".

## How old a report is

Powerplay counts what players did once a week, on Thursday at 07:00 UTC. Minor factions change
once a day, at a time that varies. A report about powers from before the last Thursday change, or
one about factions that is more than 24 hours old, is `outdated`: what it says may be settled by now.
Conflicts and retreats are dropped after eight days, because by then they are over.

Only EDDN reports conflicts. If a newer report from another source no longer confirms one, it is
`possible`.

## The rules behind it

Frontier publishes few numbers. Those marked *measured* are from players, and can change with any
update of the game.

**Powerplay**

- A controlled system is Exploited, Fortified or a Stronghold. The levels are 350,000, 650,000 and
  1,000,000 control points wide (*measured*) [[1]][[7]]. Below the bottom of its level at the end of the
  week a system drops one level, and above the top it rises one.
- 120,000 control points win a system that nobody controls. Two powers with 30% of that
  or more are in conflict, which opens Powerplay conflict zones (*measured*) [[1]][[3]].
- A power reaches systems within 20 light-years of its Fortified systems and 30 of its
  Strongholds [[3]].
- Control also decays each week, but decay alone never drops a level [[4]]. A headquarters can't be
  undermined or reinforced [[2]]. The search doesn't know which systems those are.
- An Exploited system depends on a Fortified system or Stronghold in reach, and can be lost without
  one [[2]]. The search doesn't look for that.
- Merits only count for the power that a player is pledged to. To hinder a power, undermine it for
  your own.
- "Close" means within 120,000 control points, as many as it takes to win a system. That is a
  judgment.

**Minor factions**

- Two factions get into a conflict when their influence meets and both have 7% or more
  (*measured*) [[8]]. It takes a day to start and then four to seven days. The first to win four
  days wins [[5]].
- Conflict zones decide a day of a war or civil war, and combat bonds only break a tie (*measured*).
  Election missions without combat decide a day of an election [[5]].
- Below 2.5% a faction starts to retreat: one day pending, six active. It leaves if it is still
  below on the last day (*measured*) [[6]]. Players describe that for factions that are not native
  to the system [[8]], and the search can't tell which are.
- From 75% a faction starts to expand. That then can't be stopped, and costs it 15% influence
  at the end (*measured*) [[6]].
- The search shows control as at stake from a difference of 5 points, a retreat from 3.5% and an
  expansion from 65%. Those are judgments, to leave time to act.

[1]: https://heatmap.sotl.org.uk/powers/refcard
[2]: https://edfieldmanual.com/wiki/Powerplay
[3]: https://wiknow.pages.dev/pp/acquisition
[4]: https://wiknow.pages.dev/pp/undermining
[5]: https://wiknow.pages.dev/bgs/conflicts
[6]: https://wiknow.pages.dev/bgs/expansion-retreat
[7]: https://github.com/dseelinger/d47/issues/2844
[8]: https://dpss.space/bgs

The pages about factions say that they follow *The Complete BGS Guide 2025 v3.0* by
Cmdr Purrfect. The search uses the rules, not the text.

## How it reads

The systems of named minor factions are found by faction, wherever they are within the radius. For
powers and superpowers it walks outward through the inhabited systems. It keeps those that a
supported power holds in memory, to tell what it reaches, also from outside the radius.

If the time is up, `search_complete` is false and `searched_radius_ly` says how far it got. No
row is from farther away than that. The answer depends on the time, so
it can't [go on](GALAXY-SEARCH.md#continue-a-partial-search) or run in the background.

With 150,000 made-up inhabited systems in a cube 600 light-years wide, on a busy computer and
without compiler optimizations:

| Search | 100 ly (3,000 systems) | 200 ly (23,000 systems) |
| --- | --- | --- |
| One power, and one against | 0.2–0.3 s | 1.5–2.1 s |
| A superpower | 0.5–1.0 s | 2.3–2.4 s |
| A faction in 3,000 systems | 0.03–0.08 s | 0.1 s |
| Two powers, two superpowers and three factions, on both sides | 0.6–0.8 s | 3.3–3.4 s |

A radius of 500 light-years ran out of time for powers and superpowers, and took 0.5 seconds for the
faction. The rules are in `edd-galaxy-search/src/opportunity/rules.rs`.
