# Find where to help or hinder somebody

Name the powers, minor factions and superpowers that you support or oppose. The search lists
systems where something is at stake for them now, the most urgent first. In the dashboard it is
**Search → Politics**, for agents it is `galaxy_opportunities`, and in the API it is
`POST /v1/galaxy/search/opportunities`. It keeps nothing: the names are only in the request.
The dashboard can keep [a list of them](STANCES.md) for each commander, and starts the form with it.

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

A name counts more than a superpower. So you can support the Empire and oppose one of its
factions, and if two factions of the Empire are at war, you get the side of the one that you named.
A superpower stands for all minor factions with its allegiance, and only in conflicts and where
control is at stake. The same name on both sides is refused.

In the dashboard one field takes all three, and shows beside each name what it was taken for. If a
minor faction has exactly the name of a power, that is the power. To mean the faction, put the name
in `factions` with the API or an agent. Zachary Hudson is no longer a power in the game, so the
dashboard doesn't suggest the name, and says so if you type it.

## What it finds

| `kind` | For those you support | Against those you oppose |
| --- | --- | --- |
| `hold_system` | A power's system is below its level, or drops this week if it loses points up to twice as fast as until now | – |
| `raise_system` | A power's system is close to the next level, or gets close this week at the pace so far | – |
| `acquire_system` | The system is reported as unoccupied or contested, and a supported power reaches it | Also names an opposed power that is ahead there |
| `undermine_system` | – | A power's system is close to dropping, gets close this week at the pace so far, or is a little below its level |
| `conflict` | A war, civil war or election, pending or active | The same, for the other side |
| `control` | The faction that has the system is only just ahead of the strongest other one | The same, for its rival |
| `retreat` | The game reports that a faction is about to leave | The same: keep it low |
| `expansion` | A faction is close to expanding, and has not begun | The same: pull it down, also above the threshold. Not if it is the only faction there |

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
  1,000,000 control points wide (*measured*) [[1]][[7]]. Another guide says about 333,333 for each
  [[9]]. The search uses the first ones: only with them do the reports give whole hundreds of points for
  the start of a week. Below the bottom of its level at the end of the week a system
  drops one level, and above the top it rises one.
- 120,000 control points win a system that nobody controls (*measured*) [[1]][[3]]. Two powers with
  enough of that are in conflict, which opens Powerplay conflict zones. The sources differ on how
  much: 36,000 points (30%) [[1]] or 35,000 (29%) [[3]]. The search uses 36,000.
- Some systems take no part in Powerplay, such as Shinrarta Dezhra. No power can win them, so the
  search only offers systems whose report has a Powerplay state.
- A power reaches systems within 20 light-years of its Fortified systems and 30 of its
  Strongholds [[3]].
- Control also decays each week, but decay alone never drops a level [[4]]. A system loses a share of
  the points that it has above a quarter of its level: 2/24 if Exploited, 4.1/24 if Fortified and
  5/24 if a Stronghold (*measured* in the reports of about a thousand systems, where it fits all).
  The game counts them as undermining, all at once when the week starts. So `undermining` has them
  too, but the pace of the week leaves them out. A headquarters can't be undermined or reinforced
  [[2]]. The search needs no list of them: they are Strongholds far above the bottom of their level,
  so they are never close to dropping, and nothing is above a Stronghold.
- An Exploited system depends on a Fortified system or Stronghold in reach, and can be lost without
  one [[2]]. The search doesn't look for that.
- Merits only count for the power that a player is pledged to. To hinder a power, undermine it for
  your own.
- "Close" means within 10,000 control points, at every level. That is a judgment. A control point is
  about four merits [[1]][[9]], so it is work for one player or a few. Of the Exploited systems 99 in
  100 are undermined by less than that in a week.
- Reinforcement less undermining of this week, carried on to its end, is the pace. It makes a change
  of level closer or less close, so a system with 60,000 points to go is shown if others are on the
  way to do 50,000 of them. A system to hold that is still above the bottom of its level is only shown
  if it loses points, and drops at twice that pace or less. The first day of a week counts as a whole
  one.
- Some actions have limits. Exploration data has to be from more than 20 light-years away [[1]]. What you
  deliver or sell to win a system has to be from one that the power reaches it from [[3]]. In a
  Stronghold cheap goods and donations don't count while a Stronghold Carrier is there [[4]]. The
  search can't see that.

**Minor factions**

- Two factions get into a conflict when their influence meets and both have enough: 7.5% for most
  conflicts and 7% for a civil war (*measured*) [[8]]. The search uses 7% for all. A conflict takes a
  day to start and then four to seven days. The first to win four days wins [[5]].
- Conflict zones decide a day of a war or civil war, and combat bonds only break a tie (*measured*).
  Election missions without combat decide a day of an election [[5]].
- Below 2.5% a faction starts to retreat: one day pending, six active. It leaves if it is still
  below on the last day (*measured*) [[6]]. Players describe that for factions that are not native
  to the system [[8]], and the search can't tell which are. Most factions with so little influence
  stay. So the search only shows a retreat that the game reported as pending or active.
- From 75% a faction starts to expand. That then can't be stopped, and costs it 15% influence
  at the end (*measured*) [[6]].
- The search shows control as at stake while the faction that has it leads by at most 5 points, and
  an expansion from 65%. Those are judgments, to leave time to act. Expanding is a state of the whole
  faction, so once its newest report within the radius shows it, no system is listed for it. A faction
  can also overtake another one without a conflict [[8]]. Where one is already ahead of the faction in
  control nothing is shown, because more influence for it would lead away from a conflict.

[1]: https://heatmap.sotl.org.uk/powers/refcard
[2]: https://edfieldmanual.com/wiki/Powerplay
[3]: https://wiknow.pages.dev/pp/acquisition
[4]: https://wiknow.pages.dev/pp/undermining
[5]: https://wiknow.pages.dev/bgs/conflicts
[6]: https://wiknow.pages.dev/bgs/expansion-retreat
[7]: https://github.com/dseelinger/d47/issues/2844
[8]: https://dpss.space/bgs
[9]: https://wiknow.pages.dev/pp/reinforcement

The pages about factions say that they follow *The Complete BGS Guide 2025 v3.0* by
Cmdr Purrfect. The search uses the rules, not the text.

## How it reads

It walks outward through the inhabited systems, compares the powers, and then the minor factions of
the systems that it came to, the nearest first. It keeps those that a supported power holds in
memory, to tell what it reaches, also from outside the radius. Named minor factions that are in at
most 2,000 systems are looked up by those instead, unless a superpower is asked for too.

If the time is up, `search_complete` is false. `powers_radius_ly` and `factions_radius_ly` say how far
each part got, or are `null` if nobody asked for it, and `searched_radius_ly` is the smaller one. No
row is from farther away than its part got. So when there is no time for the factions, the rows about
powers are still there. The answer depends on the time, so it can't
[go on](GALAXY-SEARCH.md#continue-a-partial-search) or run in the background.

With 150,000 made-up inhabited systems in a cube 600 light-years wide, all of them in memory:

| Search | 100 ly (3,000 systems) | 200 ly (23,000) | 500 ly (150,000) |
| --- | --- | --- | --- |
| One power, and one against | 0.03 s | 0.1 s | 0.4 s |
| A superpower | 0.07 s | 0.4 s | 2.5 s |
| A faction in 3,000 systems | 0.03 s | 0.1 s | 0.4 s |
| Two powers, two superpowers and three factions, on both sides | 0.08 s | 0.5 s | 2.7 s |

Reading from a disk takes longer. The rules are in `edd-galaxy-search/src/opportunity/rules.rs`.
