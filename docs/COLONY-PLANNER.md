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
reports know, with a guess which building each is. For a station in space without a
reported body, the start page takes the one that [fits its distance](design/STATION-HOSTS.md)
if there is exactly one, and calls it worked out. The player corrects or removes
them. No report says which port claimed the system, so the planner takes the first
standing one in orbit in the build order. As long as any port is known there, no
planned port is free or asks for the materials of a claim, even if the player leaves
the standing one out. A goal suggests only what is still missing.

## Who sees a plan, and where it is kept

With [accounts](ACCOUNTS.md), the server keeps plans in `edd_account.colony_plan`. Only the account that
made a plan can read or change it, administrators included (`Resource::ColonyPlans` in
`edd-accounts/src/permission.rs`). Plans go when the account is deleted.

Without accounts, the server can't tell people apart, so it keeps none. The browser keeps them in its local
storage under `eddington.colony-plans`, and the page says so. It does the same while the server is older than the page.

Once somebody signs in, plans that were made in that browser without an account are listed under
**Plans in this browser**. They stay there until the player presses **Move them to your account**. They don't
move by themselves, because several people can use one browser. Each plan leaves the browser only after
the account has it. If the account already has another version of one, it arrives as a second plan.

| | At most |
| --- | --- |
| Plans of one account, or of a browser | 100 |
| One plan | 128 KiB. One that is full in every way below still fits |
| Buildings | 200 |
| Bodies with something that the player entered | 250 |
| Building sites of a body, in orbit or on the surface | 50 |
| Points that the player already has, of each kind | 1,000 |
| A name | 80 characters, as JavaScript counts them |
| Notes | 4,000 characters |

A hundred plans are far more colonies than anybody builds at once. Even if all of them had their full size,
one account would only take up 13 MB, and the page can load all of them together.

`colony/plan.ts` says what a stored plan looks like, with format version 1. System addresses and station IDs are
decimal strings. `readPlan` in the page and `edd-accounts/src/colony_plans.rs` on the server both refuse
everything else. The server knows the shape and the limits, and the page also knows the buildings and goals. A plan that a newer page
made is named, and stays as it is. `clean` makes typed text fit before it gets that far.

## Two tabs or devices

Each change gives a plan a new revision, which the page makes up. The change names the revision that it is based
on. If something else is there, nothing changes, and the page shows what the two versions have different. The player
keeps both as two plans, or one of them. If the plan was deleted meanwhile, they put it back or let it go.

If the answer to a change is lost, the page finds its own revision there, and goes on from it.

A change shows at once. What isn't saved stays on the page with the reason, **Try again** and
**Undo my changes**, and typed text stays in its field. Changes to one plan are sent one after another. Text is sent
when the player stops typing or leaves the field. The page asks before it is closed while something isn't saved.

## Requests

All need a session of the account, and changes also need the dashboard's own
[origin](ACCOUNTS.md#what-a-request-needs). As with [bookmarks](BOOKMARKS.md#requests), a change names the `account` from
the list, and is refused if another tab has signed in as somebody else.

| Request | Does |
| --- | --- |
| `GET /v1/dashboard/colony-plans` | Lists all as `{kept, account, most, plans}`, each plan as `{revision, plan}`. `kept` is `browser` without accounts, and there is then no account and no list. |
| `PUT /v1/dashboard/colony-plans` with `{account, was, revision, plan}` | Keeps a plan in place of the revision `was`, or as a new one if that is null. The same request again changes nothing. |
| `POST /v1/dashboard/colony-plans/remove` with `{account, id, was}` | Removes a plan. One that is gone already is no error. |

| Refused with | Because |
| --- | --- |
| `400 invalid_request` | Something doesn't fit the format or the limits |
| `409 too_many_colony_plans` | There is no room for another plan |
| `409 changed_elsewhere` with `now` | Something else than `was` is there: `{revision, plan}`, or null if it was deleted |
| `409 other_account` | The session belongs to another account |
| `429` | The server is busy |

The key of the table is the account and the ID of the plan. So a request with the ID of somebody else's plan finds
nothing, and doesn't tell that there is one. PostgreSQL logs a whole row if a check of the table refuses
it, so the table has none for the content, and the API checks everything before it writes.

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
| `plan.ts` | What a stored plan looks like, and its limits |
| `compare.ts` | What two versions of a plan have different, in words |

The pages are in `apps/edd-ui/src/next/commander/colonies/`. `keep.ts` reads and writes plans, in the account or
the browser. `store.ts` has what isn't saved yet, for each account separately.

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
