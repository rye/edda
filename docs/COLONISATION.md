# Colonisation planning reference

Research checked 2026-11-07. This is an index of mechanics and a planning method,
not an exact production simulator. Read relevant sources before a consequential
build; a recently crawled page can still describe an older patch. The user-requested
durable [HIP 76875 plan](plans/HIP-76875.md) preserves decisions and objectives;
transient journal-derived observations remain in ignored `.eddington/plans/`.
The dashboard's [colony planner](COLONY-PLANNER.md) applies these mechanics as estimates.

## Separate the questions

Keep five objectives distinct: enabling a service, improving its stock, selecting
market economies, increasing commodity output, and reducing hauling time. A
facility can help one without solving the others. “Maximum market” is ambiguous:
ask whether it means output volume, available commodity types, economy strength,
population potential, or ship/module stock.

Frontier's May 2025 update establishes a tech-level floor of 35 for colonies with
a single T2/T3 port, enabling shipyard/outfitting; it explicitly distinguishes
service availability from stock, which still depends on technology level.
Therefore, an existing large headquarters may already have the services while
further tech investment is useful for purchasing choice. Fleet storage is a
different requirement from ships/modules for sale.
[Official Update 3.1](https://steamcommunity.com/games/elitedangerous/announcements/detail/508453412573022101),
[readable reproduction](https://steamdb.info/patchnotes/18357856/).

## Links and geography

Frontier's Update 3 describes supporting facilities feeding ports automatically.
Facilities on/around the same body create strong links; different bodies create
weak links. With multiple ports, tier and then construction order determine
priority. Ground facilities can feed a surface port which passes links to an
orbital port. Strong links receive environmental modifiers; weak links do not.
Do not model every settlement as strongly feeding every station in a system.
[Official notes on Steam](https://store.steampowered.com/news/posts/?appids=359320&enddate=1757582582).

Community research defines the local body as the immediately associated body:
a moon is separate from its parent planet. It reports typical support strengths
of 0.4 for T1 and 0.8 for T2, versus 0.05 for weak links. Strength percentages
are not normalized shares or guaranteed stock increases. Colony ports inherit
body economies; specialized ports have their own intrinsic economy. Rocky bodies
favor Refinery, gas giants High Tech/Industrial. Biological/geological features
can introduce additional economies. Do not equate a water atmosphere with a
Water World, or volcanism with a DSS geological-signal count.
[Mechan's community guide](https://svbkresearchinstitute.com/colonization).

Treat numeric link values, inheritance, port conversion and multi-port forwarding
as empirical mechanics. In particular, do not design an expensive stack of ports
around a reported forwarding bug. Check the current Architect link preview and
resulting Docked economy vector. Multiple ports on one body require more care
than one port with supporting facilities.

## Economies by body

Frontier's notes for Trailblazers Update 3 list which economies a colony port gets
from the body that it is on or orbits. They add up:

| Body | Economies |
| --- | --- |
| Black hole, neutron star, white dwarf | High Tech, Tourism |
| Brown dwarf or any other star | Military |
| Earth-like world | Agriculture, High Tech, Military, Tourism |
| Water world | Agriculture, Tourism |
| Ammonia world | High Tech, Tourism |
| Gas giant | High Tech, Industrial |
| High metal content world, metal-rich body | Extraction |
| Rocky ice world | Industrial, Refinery |
| Rocky body | Refinery |
| Icy body | Industrial |
| Has rings, or a belt around a star | Extraction |
| Has organics | Agriculture, Terraforming |
| Has geologicals | Extraction, Industrial |

[Official notes](https://forums.frontier.co.uk/threads/elite-dangerous-trailblazers-update-3-wednesday-april-30.636973/),
[readable copy](https://devtrackers.gg/elite-dangerous/p/46291709-elite-dangerous-trailblazers-update-3-wednesday-april-30).
How strong each one gets, and what buildings and links add, is player research. The search
for [systems to colonize](GALAXY-SEARCH.md#systems-to-colonize) uses this table.

## Economy mixture and construction supply

Frontier's August 22, 2025 change protects production of the top two economies
from linked consumption. Use two protected target economies as a robust design
goal. This does not mean every third economy disappears, or that every combination
consumes every commodity. Resolve the actual produced/consumed goods before
claiming either suppression or complete supply.
[Official Vanguards Patch 1](https://steamcommunity.com/games/elitedangerous/announcements/detail/508463559463666137),
[readable reproduction](https://steamdb.info/patchnotes/19682748/).

CMM is a concrete case: community production/consumption tables list Industrial,
High Tech and Military as consumers. Keep Refinery in the **top two at the
surface producer**, including after proposed links. Protection is per port,
not the system's displayed economy pair. A separate consumer market is not
automatically a drain on a shared system inventory; evaluate the producer's own
economy mix. Other-body supporting facilities still contribute weak links.
If Refinery falls to third or below, competing consumption can suppress CMM.
A protected Refinery/Industrial pair can coexist under the August rule.
[Community commodity and compatibility research](https://svbkresearchinstitute.com/colonization).

Community commodity restrictions make surface/orbital placement consequential:
CMM and Ceramic Composite require surface Refinery; Insulating Membrane requires
orbital Refinery. A Civilian surface port on a rocky body is a candidate CMM
market; a Refinery Hub reinforces its economy. Extraction is not a substitute
for Refinery. Agriculture supplies foods, while High Tech and Industrial cover
different manufactured requirements. Build a commodity checklist rather than
assume a High Tech system can supply every construction.
[Community restriction table](https://elite-dangerous.fandom.com/wiki/System_Colonisation#Commodities_Restricted_to_Surface_or_Orbital_Markets).

The November 2025 Dodec update explicitly added Emergency Power Cell production
to planet-based Industrial economies. Older advice that they are only available
near Akhenaten is incomplete. The same patch reweighted facility effects on
system statistics: raw chevrons from old tables cannot be added straight into
current final tech/development levels. It also restricted Refinery Contacts to
pure Refinery markets; a Refinery Contact is not the commodity market itself.
[Frontier's Dodec announcement](https://store.steampowered.com/news/posts/?appgroupname=Elite%3A+Dangerous&appids=359320&enddate=1763037221&feed=steam_community_announcements).

## Output, growth and agriculture

Frontier relates commodity output to the population associated with a facility,
not simply the system total, and describes growth over time. Compare a new
market with observations after growth, not just its first opening.
[Official population changes](https://store.steampowered.com/news/posts/?appgroupname=Elite%3A+Dangerous%3A+Commander+Deluxe+Edition&appids=359320%2C475180%2C441340&enddate=1758017037&feed=steam_community_announcements).

Community research reports agricultural advantages at suitable organic or
terraformable bodies, with icy/tidal-lock penalties to consider. Reserve a
distinct agricultural production location if this would otherwise displace a
critical protected economy. Population potential and landing access still matter.
A system can have several specialized markets; they need not all be combined
into one station. Stock observed today also reflects purchasing and BGS effects.
[Community link/body discussion](https://wiki.herzbube.ch/wiki/EDColonisation).

## Security and recreational combat

For a colony intended as a fleet home and local bounty-hunting base, consult
[bounty hunting and security](BOUNTY-HUNTING.md). Keep system policing, RES type
and faction conflict separate. An interest in combat does not automatically
require lowering security or replacing an economic build with Military support.
Use observed local sites to test whether extra infrastructure is useful.

## Facility candidates, points and evidence conflicts

The community planner data distinguishes Janus (High Tech Hub), Athena/Caelus
(Scientific Hub), Silenus (Refinery Hub), Medical Installation and Research
Installation. Its current rows give each hub a one-T2 cost and one-T3 reward;
Research needs a Research Bio settlement, Medical has no listed such prerequisite.
It lists stronger raw tech contribution for the tech/science hubs than Medical.
These are pre-weighting reference stats, not promised stock changes.
[Planner data](https://github.com/gaborauth/ed-colonisation-planner/blob/development/src/data/buildings.ts).

There is a material source conflict: older guides group small/medium settlements
as T1 point generators, but the current planner lists small/medium Research Bio
settlements as spending one T2 and earning one T3. Port-cost escalation formulas
also differ between references. Do not reuse an old point ledger blindly. Verify
the selected variant's live Architect preview, current balances, prerequisites
and reserved sites before recommending an executable sequence. Primary-port
exemptions must be handled separately. A planner is a model, not game authority.

## Planning procedure

1. Recover prior decisions from conversation history before asking the user to
   repeat them. Inspect Eddington's current evidence independently; old plans do not
   establish completed buildings, available points or present stock.
2. Record the ordered goals, current station identities/types, immediately
   associated bodies, completed/in-progress status, slots and point balances.
   Include rings, reserves, biological/geological evidence, tidal locking and
   terraformability when applicable. Unknown is not false.
3. Inspect headquarters services, economy vector and actual ship/module stock.
   If the service is already enabled, do not prescribe another service-unlock
   building without showing the additional benefit. For broadly stocked outfitting,
   evaluate system tech improvements separately from local market links.
4. For each candidate, record exact menu type/variant, body, prerequisites,
   points before/after, strong-link recipients, weak effects elsewhere, system
   stat effects, commodities gained, local supply gaps and scarce slots consumed.
   Show the predicted economy strengths and ranking at each target port against
   a dated observed baseline. A weak High Tech link does not by itself establish
   a High-Tech-primary market. Keep intrinsic body effects and link additions
   separate; label unobserved opening economies as estimates.
5. Reserve future construction-supply sites while advancing the first priority.
   Compare construction manifests to local observed stock; prefer builds with
   useful local inputs without assuming the build pays for itself immediately.
   `galaxy_markets` with `order: "distance"`, the needed tonnes as `min_quantity`
   and `min_pad`, `surface` and `include_carriers` in `station` finds the nearest
   supply of each commodity that the depot still needs.
   Keep fallback imports explicit. “All commodities available” and “enough tonnes
   replenished per day” are separate acceptance criteria.
6. Revisit a completed port, read its market and refresh `Market.json`. Compare
   against the predicted economy/stock and record discrepancies. Only then scale
   the pattern or add another market. Do not demolish a useful market to chase
   a theoretical maximum without a concrete benefit and user direction.

## Source index and refresh

The links above are intentionally selective summaries, not archived copies of
manuals. Use [Raven Colonial](https://ravencolonial.com/) for a proposed body/slot
layout and link preview; a user's plan still needs reconciliation with their game.
[Ian Doncaster's hybrid planner](https://cdb.sotl.org.uk/specialisation/hybrid)
is a linked research tool, not an Eddington feature; it could not be fetched in this
review. [Dubior's advanced guide](https://docs.google.com/document/d/1XI4z6Q9wFjBFk0mH3bdl33nw3df18pvUYXXGtVfSXbI/edit)
was located via its author's post but its body was inaccessible; it was not
treated as read or verified. Frontier's own site returned 403, so its Steam
announcements and reproductions supplied the accessible official notes.

For changed mechanics, record source date, patch, observation and confidence.
Newer in-game evidence can supersede an old numeric reference; retain the reason
for the correction. Avoid claims of an exact optimum without current slot,
economy, point and stock evidence.
