# Plan an expedition

**Plan expedition** orders the known survey targets of an area into a trip that finds
much for few jumps. The [exploration potential](EXPLORATION-POTENTIAL.md) of the galaxy explorer has two ways to it:

- **Plan expedition to these** below the list takes the listed stars without a scan as targets. It also looks
  for fuel and other targets in the box around them.
- **Plan expedition** under **Region**, once **Estimate unlisted systems** is on, takes the area of the estimates.

The result is a list of places to plot in the game. It is not a flight plan: nothing in it
says that a leg can be flown, or that it is safe.

## Plan a trip

1. Choose **Color by → Exploration potential**. Look for stars near a spot, or move the map or draw a box for the estimates.
2. Press one of the two buttons. The area is then fixed, and the map can move.
3. Choose where you start: your last confirmed position, or the system selected on the map.
4. Enter the jump range of the ship, fully laden. There is no usual value for it.
5. Press **Plan**. To try other rules, open **Start and ship** again.

**Show the trip** fits it into the map. On a phone it also folds the panel, and hides the others until
you unfold it.

Copy the stops one by one, or all at once, and plot each leg in the galaxy map of the game.
**Start this expedition** [follows the trip](EXPEDITION-PROGRESS.md) in your journal and compares what you find with the public records. If an expedition is active, the plan becomes its next leg instead.
The dashboard remembers the rules in this browser, but not the start.

## What is a target

Only a system with a reported position. The planner reads the
[gaps in the catalog](GALAXY-SEARCH.md#gaps-in-the-catalog) for the area, and the planets that
a scan reported as unmapped or without a footfall. Each search returns the 100 systems nearest
to the point of the area that is closest to the start. If there are more, or a search fails, the panel
says how far it came.

| A system has | Points |
| --- | --- |
| A body that is in the reported total and in no other record | 1 each |
| No record of how many bodies there are | 4 |
| A known body without a class or a full scan | 0.5 each |
| A planet reported as unmapped | 0.25 each |
| A landable body without a reported footfall | 0.25 each |

Points are preferences, not probabilities. Nobody has measured how often such a gap turns
out to be a discovery. Someone may have been there without a report.

## How the order is chosen

The planner looks for the trip with the most points after one point is taken off for each jump. So a
stop is only added if it earns more than its detour. The first stop is exempt, so that a poor
area still gives an answer.

Equal trips are decided by fewer jumps, then the shorter distance, then fewer stops, and then the lower
addresses. The same records and rules always give the same trip.

It keeps the best 48 partial trips after each stop, and then tries to put in the targets
that it left out. That finds the best trip in small areas. In large ones there can be a better one.
The calculation has a fixed budget of steps. If that runs out, the panel says so.

| A target is skipped because | Meaning |
| --- | --- |
| Too far | Even alone, it takes more jumps than allowed |
| No known fuel in time | Even alone, the tank ends first |
| No known way back | It can be reached, but not left for the start |
| Not worth the detour | It earns no more points than it takes jumps |
| Out of jumps, out of stops | Better targets use them up |
| No fuel with the other stops | It would fit alone, but not in this trip |
| Not tried | The calculation stopped before it |

## Jumps and fuel

- **Jumps are lower bounds.** They are the distance in a straight line divided by the range. A leg
  over one jump is marked **Way not checked**, because it needs systems in between and the planner
  does not look for them. The map draws it as a broken line. The search for a [route](ROUTES.md)
  does, but the planner doesn't use it yet.
- **The tank** starts full. Every jump counts as one of full range. The number of jumps per tank
  is yours to set. Four is only a guess.
- **Stars that give fuel** are those of class O, B, A, F, G, K and M, with their giants and
  supergiants. This list is from players and not from a document by Frontier. A star of an unknown
  class never counts.

| Fuel | What counts |
| --- | --- |
| Known stars only | A stop whose star gives fuel. The planner adds stops for fuel only, where needed. |
| Assume fuel on the way | Also something along a leg of several jumps. Such a leg is marked. |
| No fuel scoop | Nothing. The trip has to fit into one tank. |

If **Return to the start** is on and no target allows it, the planner gives the best trip that
ends elsewhere, and says that there is no known way back.

Neutron boosts, heat, dangerous stars, permits, damage and repairs are not looked at.

## Areas without a confirmed system

**Unverified areas** lists the cubes with the highest estimates. They are never in the trip or in
its points. A cube has no position to fly to, not even its middle, so the panel gives the nearest and the
farthest that a system in it could be.

**Names to try** suggests names for a cube. To make one a target:

1. Copy the name and search for it in the galaxy map of the game.
2. If the system is there, plot a route to it with the collector running. The route has its real position.
3. Press **Ask the catalog**. It asks for the exact addresses, not the names.
4. Press **Add to the targets** for one that is there now, and plan again.

## Where the code is

Everything runs in the browser, in `apps/edd-ui/src/next/explorer/expedition/`. `planner.ts` and `leads.ts`
have no part of the page in them. The reads are the dashboard's `galaxy/systems` and `galaxy/read-systems`
searches, one at a time and only after **Plan** or **Ask the catalog**.
`test/expedition-fixtures.ts` has a made-up region with competing trips.
