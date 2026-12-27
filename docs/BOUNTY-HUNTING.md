# Bounty hunting and colony security

Research checked 2026-11-07. Use this when balancing colony security with casual
local PvE. It complements [colonisation planning](COLONISATION.md); it is not a
ship-build guide or an exact NPC-spawn model.

HIP 76875's user specifically wants **frequent police-assisted bounty kills**:
engaging WANTED ships already fighting law enforcement. Sustained fight density
and low waiting time matter; unsupported combat is not the objective.

The user accepts practical, probabilistic advice based on corroborated community
experience. A formula or controlled trial is not required. **High security,
substantial population and a High RES are the working target combination**,
with RNG expected. Security has stronger support than population; distinguish
confidence without refusing to use population as a positive preference. Station
proximity remains chiefly a convenience preference. Avoid guaranteed thresholds.

## Law & Disorder (4.5.0.0) caveat

Checked 2026-12-11. Frontier released the Law & Disorder update, 4.5.0.0, on
2026-12-09 ([update page](https://www.elitedangerous.com/news/updates/4-5-0-0)).
It reworks crime and law enforcement. Research on this page dates from
2026-11-07, before the release. Re-check any claim below that depends on police
response, anarchy jurisdiction or how bounties are claimed and paid.

Frontier's page says crimes must now be detected and confirmed before they reach
a commander's record. Secondary summaries of the patch notes report the following.
None of it has been verified in game or against Frontier's full notes:

- Crimes first create an **Unconfirmed Bounty** (UCB). Other ships may attack a
  commander with a UCB without scanning first. Crimes are graded in tiers, and
  higher tiers escalate to combat when scanned.
- Inhabited Anarchy systems become **Criminal** systems with Low, Medium or High
  Criminal security states, and "Enforcers" instead of police. "Un-Policed" is a
  separate state. Use the current displayed security, not the pre-update label.
- Notoriety now belongs to the ship, not the commander. Interstellar Factors
  and the Kill Warrant Scanner were removed. A **Record Cleaner** contact in some
  criminal systems clears notoriety and the highest-tier bounties.

Sources: the [SteamDB patch notes listing](https://steamdb.info/patchnotes/27235210/)
and the [joinkult.gg patch summary](https://joinkult.gg/games/elite-dangerous/patches).
Treat them as leads, not as an authoritative ruleset.

### Journal changes seen in 4.5.0.0

Journals written by game build r337337 confirm three changes:

- A new `CrimeBountyPayoff` event records fines or bounties paid off. It has
  `WasGlobalPayoff`, `MaxTierPaidOff`, and a `Jurisdictions` list, where each
  entry has `Type`, `Name`, `FactionID`, `CrimeTier`, `Bounty` and `Fine`.
- `ShipTargeted` at full scan no longer includes `Bounty`. It reports
  `GlobalBounty`, `GlobalFine`, `LocalUnconfirmedFactionBounty` and
  `LocalUnconfirmedFactionFine` instead. A pirate can carry an unconfirmed local
  bounty in addition to its global bounty.
- `FSDJump` can report `Un-policed` system security with government `None`.

The earned `Bounty` voucher event is unchanged. `CommitCrime` has a new shape, and
`CrimeConfirm` is new. [Crime debts](CRIME-DEBTS.md) describes both and what is
read from them.

The working recommendation stays the same: a High RES in a lawful High-security
system. Re-confirm that police still assist there before relying on it. Eddington
stores journals from 4.5 verbatim. New crime or notoriety event kinds are kept
as raw history, and the material-inventory reducer counts them as unsupported
until they are reviewed. See [journal event coverage](JOURNAL-EVENT-SUPPORT.md).

## System security and RES type are separate

Resource Extraction Sites are ring locations with miners, pirates and, depending
on site type and jurisdiction, system-authority ships. Low, standard and High
RES normally have police in lawful systems. A **Hazardous RES has no normal
security response**. “High RES” describes the encounter category, not a requirement
for high system security. Higher security does not turn a HazRES into a policed
site. The absence of police does not make a lawful HazRES an Anarchy jurisdiction:
confirm local WANTED status before attacking.
[Community RES reference](https://elite-dangerous.fandom.com/wiki/Resource_Extraction_Site).

Security level influences authority presence/response outside those exceptions.
Lower-security systems generally provide less police support. This does not
establish the number of active police in a particular RES instance. HazRES is
appropriate for an unsupported-combat preference, not police-assisted kills.
Do not promise exact pirate spawn counts,
bounty values or the creation of a particular RES from a security score.
[Bounty-hunting guide](https://www.keengamer.com/articles/guides/10-elite-dangerous-horizons-tips-for-bounty-hunting/).

## Match the venue to the desired session

For a relaxed outing, begin with a lawful Low/standard RES or try High RES with
authority assistance, choosing individual targets within the ship's capability.
For combat without police assistance, use a confirmed HazRES and select targets
carefully, particularly wings. Encounters vary by instance; the label is not a
guarantee that every target will fit a particular difficulty or payout.

Conflict Zones are a different activity tied to faction conflict and pay combat
bonds rather than ordinary bounty vouchers. A colony does not need a war merely
to offer ring bounty hunting. Nearby repair/rearm/refuel and a convenient home
base make occasional combat easier without requiring a dedicated new station.
[PvE venue guide](https://edblackbox.com/guides/systems/combat-venues/pve-combat-venues.html).

## Planning and evidence checks

- Record observed RES labels and timestamps separately from known ring properties.
  Rings or mining hotspots alone do not prove a particular RES exists.
- A journal `FSSSignalDiscovered` RES record may only identify the system and
  label. Do not assign it to a ring, infer coordinates or count repeated labels
  as distinct sites without supporting evidence. Locate it in the current in-game
  Navigation panel near candidate rings.
- Confirm the current system security/government instead of equating a building's
  security chevrons with the displayed security category. Treat exact colony
  score-to-security thresholds and spawn effects as unverified unless measured.
- Evaluate Military/Security construction for its actual security, points,
  prerequisites and market-link side effects. Do not claim it creates a HazRES,
  a combat zone, a bounty mission board or a guaranteed stream of pirates.
- Preserve the main economy goals. A combat side activity does not automatically
  justify occupying a scarce headquarters support slot with Military influence.
- If mission payouts are desired later, inspect actual mission targets: missions
  accepted locally may require kills elsewhere. Do not promise useful local
  massacre missions from rings or a Military economy alone.

For a combined hauling/fleet/PvE home, the initial recommendation is to retain
useful security and use existing RES variety. Judge the actual local experience
before commissioning combat-specific infrastructure. Record a security-category
target only if the user chooses one; an interest in bounty hunting alone does
not select Low security or Anarchy.

## Research on sustained police-assisted activity

Research extended 2026-11-07. The search found community guides and reports, but
**no controlled current study or official formula isolating population, station
distance, security and RES police persistence**. This is a search limitation,
not proof that no such research exists.

Start by testing a **High-intensity RES in a lawful, High-security system**.
These are two separate labels. The community PvE wiki recommends High RES for
police-assisted kills but gives no guaranteed patrol count.
[PvE Combat Wiki](https://sites.google.com/view/ed-pve-combat/location-catalogue/resource-extraction-sites).

- **System security:** a BGS research-community guide describes stronger and
  more numerous crime responders at High security. That supports the starting
  filter, not a steady-state RES patrol-count or replacement-rate formula.
  Do not transfer supercruise response claims directly into RES density predictions.
  [BGS guide, 2024 edition](https://sinc.science/guides/sinc/).
- **Instance variability:** the RES wiki reports poor spawns even in High RES/
  High-security combinations, degradation over time, fresh instance rolls and
  contacts far from the marker. This supports repeated samples; it does not
  establish why a particular police patrol left.
  [RES spawn variables](https://elite-dangerous.fandom.com/wiki/Resource_Extraction_Site#Ship_spawn_variables).
- **Practical corroboration:** PTN reports variable pirate activity and recommends
  trying a fresh instance. Its AFK results are not police-assisted measurements
  and should not be quoted as this user's expected kill rate.
  [PTN guide](https://pilotstradenetwork.com/afk-laser-disco/).
- **Population:** a 2018 community guide asserts more population means more RES
  ships, without a controlled comparison or police-specific curve. Use this as
  a lower-confidence positive heuristic, not a formula or population threshold.
  An independent player report favors high-population, High-security systems too;
  distinguish independent observations from copied claims.
  [Historical guide](https://steamcommunity.com/sharedfiles/filedetails/?id=1438827170).
  [Player experience](https://www.reddit.com/r/EliteDangerous/comments/rxmxds).
- **Station distance:** helpful for repair/rearm and total trip time; this search
  did not establish a causal relationship with RES police density. A new station
  near a ring cannot be promised to generate more patrols.
- **Other potential confounders:** faction state, jurisdiction, other commanders,
  session age, sensor coverage and position relative to the marker. Distinguish
  unseen contacts from confirmed departures. No exact player-count multiplier,
  sensor radius threshold or police departure timer was established here.

The user has observed police kill several targets and then leave. Preserve this
without inventing a despawn timer. Visible police count alone is also insufficient
when they are idle or targets are scarce. Existing advice does not establish an
exact recipe, but supports favoring useful security and population growth
alongside economy and fleet goals. Describe the combat benefit as likely rather
than promised; prefer builds that serve several objectives.

## Optional local comparison

The user does not want formal sampling to block practical advice. This is an
optional comparison if ordinary play leaves a decision unclear, not a prerequisite
for recommendations or work already performed:

1. Locate the actual High RES in HIP 76875. Record body/ring, security, controlling
   faction/state, mode and other commanders. Keep ship, sensors, cargo and position
   comparable; avoid active mission pursuers as a confounder.
2. Observe three fresh sessions of about 15 minutes. Separate initial waiting
   from sustained activity. Another commander may keep an instance alive, so do
   not assume every re-entry recreates it. Reset only outside active combat.
3. Record first-police delay, approximate police/target counts, new police-engaged
   WANTED targets, credited assisted kills, idle minutes and police return/departure.
   Note observation coverage; absence from sensors is not confirmed despawning.
4. Repeat at another local High RES if available. If all are poor, use a familiar
   busy High RES elsewhere as a benchmark under comparable conditions.
5. Judge **credited assisted kills per active minute, idle time and total trip
   time**, retaining variation between sessions. Do not select solely by maximum
   police count or maximum enemy difficulty.

Journal bounty events can help track credited-bounty cadence. Eddington does not
provide a complete nearby-NPC census, engagement map or police arrival/departure
log; those observations need the player or separately authorized recording.
Bounty counts are not total spawns or all kills by police. Use normal play,
remembered experience and past journals to refine recommendations; do not require
a dedicated experiment before making a reasonable choice.

## Personal history as evidence

A bounded November 7 review of the 36 copied journals found 180 distinct bounty
events in 18 inferred systems. Historical Location/FSDJump context supplies
population/security at the time. Detailed results remain ignored at
`.eddington/results/bounty-history-2026-11-07.json`.

Use this history to recover familiar benchmark systems without asking the user
to reconstruct every trip. It does not establish police assistance, RES type,
user enjoyment or total hunting effort. Descriptive clusters group same-system
bounty records separated by no more than 20 minutes; they are not proven instances.
First-to-last bounty spans do not yield unbiased kills-per-hour estimates. Avoid
treating unequal clusters as a controlled security/population comparison.
