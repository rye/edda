# Colony planner

The Colonies section of the Commander page plans what to build in a system: which
buildings, at which bodies, in which order, what each costs in construction points
and materials, and what the ports will likely sell. It also shows the construction
sites from the commander's journal.

`/commander?tab=colonies&system=<address>` opens the plan for a system, or offers to
start one. **Plan this colony** on a result of the Colonization search leads there. It needs
no commander, only an answer about the system. `plan=<id>` opens one plan, and `view` is
`order`, `bodies`, `economies` or `shopping`. `add=<body number>` is the list of buildings for a body.

A plan starts with what stands in the system: stations and construction sites that
reports know, with a guess which building each is. The player corrects or removes
them. No report says which port claimed the system, so the planner takes the first
standing one in orbit in the build order. As long as any port is known there, no
planned port is free or asks for the materials of a claim, even if the player leaves
the standing one out. A goal suggests only what is still missing.

Plans are only kept until the page is closed or reloaded. The pages say so. They only
know `PlanStore` in `src/next/commander/colonies/store.ts`, and `colony/plan.ts` says
what a stored plan looks like: format version 1, at most 200 buildings and notes about
250 bodies, names of 80 and notes of 4,000 characters, with system addresses and station
IDs as decimal strings. A plan that is full in every way still fits in the 128 KiB that a
stored plan can have. `readPlan` refuses everything else, and `clean` makes typed text
fit before it gets that far. A text that couldn't be kept stays in its field with "Try
again".

## Where the parts are

The rules are in `apps/edd-ui/src/next/colony/`. They have no React and ask no server.

| File | What it knows |
| --- | --- |
| `buildings.ts` | Every building: tier, pads, points, prerequisite, economy, effects |
| `amounts.ts` | How much each kind of building asks for |
| `materials.ts` | What a site asks for, and which economies sell it |
| `bodies.ts` | What a body gives its ports, and what nobody reported about it |
| `links.ts` | Which building links to which port |
| `economy.ts` | How strong each economy of a port will be, with every reason |
| `goods.ts` | What a market will likely sell |
| `points.ts` | Which port is the first, what each step costs and gives, and the first that can't be paid |
| `standing.ts` | What is in the system already, and which building it likely is |
| `effects.ts` | Security, technology, wealth, standard of living and development |
| `check.ts` | Why something can't be built at a body, or not yet |
| `goals.ts` | The first buildings for steel, outfitting or food |
| `overview.ts` | All of this for one plan |
| `sources.ts` | The sources, and what is uncertain, as the pages show them |

## What is certain

Frontier published which links exist, which port takes them, what makes them stronger
or weaker, and which economies a body gives
([Trailblazers Update 3](https://store.steampowered.com/news/app/359320), April 2025).
No later patch note up to December 2026 changes that. How much each part counts was
measured by players. The pages therefore call every forecast an estimate.

Where sources disagree, the planner keeps the careful value. The pages say the same under
"How sure is this?", from `sources.ts`:

- **Price of large ports:** three sources count tier 2 and tier 3 ports together. From the
  sixth after the first port on, a tier 2 port then costs 12 points or, by one of them, 11.
  The planner uses 12. ED Colonisation Planner counts each tier for itself, so a second
  Coriolis would cost 5 points instead of 3.
- **Effects on the system:** Frontier revised the extra effect of the first port once. The
  planner uses the later numbers, 40% more (technology 20%), and 10 to 25% less for
  everything after it. It scales losses, too, as other planners do. Frontier doesn't say.
- **Agriculture:** Frontier's notes say that a tidally locked body weakens it. One
  measurement found no difference, but one for rocky ice bodies. The planner lets both
  weaken it. That water worlds help it was measured, too. Frontier's notes name them only
  for tourism.
- **Small and medium research settlements:** older lists let them give a tier 2 point.
  Newer ones, and the planner, let them cost one.
- **Single buildings:** sources differ by a few points about the Satellite, Tourist
  Installation, Space Bar and large tourist settlement, and one suspects that the
  Scientific Planetary Outpost opens without a commodity market. The list of buildings
  says so at each.
- **Reserves:** other planners assume pristine reserves if nobody reported them. This
  one leaves them out and asks the player.
- **Who sells it:** some goods depend on the government, such as combat stabilizers and
  battle weapons, and sources disagree about others, such as biowaste, computer components
  and water from extraction. The planner never calls these likely.

A system with a single tier 2 or 3 port counts as technology 35 at least, which usually
opens its shipyard and outfitting (Frontier's Update 3.1, May 2025). So the outfitting goal
starts with one Coriolis, and offers hubs for a better choice of modules and ships. With a
second large port the promise no longer holds, and the planner goes by the technology that
the buildings add up to.

What is built has been paid for. Its place in the build order changes neither the points
that are left nor whether a later step can be paid.

A body's unknown life, geological sites, tidal lock, volcanism, rings, terraforming or
landing are never taken for "no". The forecast names what is missing, and the player can
enter most of it. Life and geological sites only count where ships can land. How
many building sites a body has is only shown in the game, so the player enters that too.

A construction site that the player links to a step counts more than any table: its own
list of needs replaces the usual amounts, and its progress replaces the noted state. If
its construction failed, the step says so and counts as planned again.

## Amounts of materials

`amounts.ts` has the usual amounts, rounded to two digits. They come from one list that
several community tools share: DaftMav's spreadsheet, Raven Colonial, BGS-Tally and ED
Colonisation Planner. That they agree is therefore no proof. Real sites differ by a few
percent, so the pages say "about" until the player docks at the site.

## Sources and licenses

| Source | Read as of | License | Used for |
| --- | --- | --- | --- |
| Frontier's patch notes | 2026-12-17 | Not stated; cited | Links, boosts, economies of bodies |
| [Raven Colonial](https://github.com/njthomson/RavenColonialWeb) | 2026-12-23 | GPL-3.0 | Strength of links and boosts, points, effects |
| [ED Colonisation Planner](https://github.com/gaborauth/ed-colonisation-planner) | 2026-08-31 | GPL-3.0 | Second opinion, readings from the game |
| [DaftMav's Colonization Construction](https://forums.frontier.co.uk/threads/v3-of-the-colonization-construction-spreadsheet-is-now-available.635762/), version 3.4 | 2026-08-31 | Not stated; cited | Amounts of materials, points, effects, who sells what |
| [EDColonisation wiki](https://wiki.herzbube.ch/wiki/EDColonisation) | 2026-10-12 | CC BY-SA 4.0 | Check on who sells what |
| [Mechan's guide](https://docs.google.com/document/d/1toXyDQglwVACFKx8umXhP8QcMSAUYPcP6k3STIV2-hE) | Game version 4.2.2 | Not stated; cited | Check on strengths and prices |

No code or data file of these projects is in this repository.

## When the game changes

Read the new patch notes, change the table or rule, and add the note to `sources.ts`.
`test/colony-rules.test.ts` has Frontier's three link examples and readings from the
game that players published. A new reading belongs there first.
