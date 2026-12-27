# Journal event coverage

The [event table](#event-table) says what Eddington does with each journal event
kind. The collector keeps every record in the archive, whatever its status.
After that, "recognized" and "modeled" are different claims:

- **Recognized** concerns only the Raw, Manufactured and Encoded inventory. The
  parser knows whether the kind changes those counts. An unrecognized kind
  marks the inventory incomplete.
- **Modeled** means that state rebuilt from the archive uses the event.

[Parser versions](#parser-versions) covers recognition. A kind that is not in the
table is unknown to every parser version and marks the inventory incomplete.

## Event table

| Status | Meaning |
| --- | --- |
| modeled | At least one reader below uses the event. A note names a useful question that its facts could still answer. |
| raw only | Kept in the archive and deliberately not modeled, for the reason given. |
| unsupported | Holds useful facts that no reader uses. The note is the question a model would answer, with any open issue that covers at least part of it. |

**Read by** names private state that is rebuilt from the archive:

| Reader | State | Served by | Parser |
| --- | --- | --- | --- |
| location | Last confirmed system and position | `GET /v1/commander/context` | any |
| materials | Raw, Manufactured and Encoded counts | `GET /v1/commander/inventory` | selected version; 5 recognizes the most kinds |
| exploration | Landable bodies with biology that the commander has not mapped | `GET /v1/commander/opportunities` | any |
| body context | Current body, last scanned body and signals in the current system | `GET /v1/commander/body-context` | any |
| construction | Construction depot requirements and the docked depot | `GET /v1/commander/construction` | any |
| body scans | Which bodies have a `Scan` | `GET /v1/commander/body-scans` | any |
| system survey | Bodies found and mapped in the current system, and whether its survey is complete ([rules](SYSTEM-SURVEY.md)) | `GET /v1/commander/system-survey` | any |
| routes | When routes were plotted and cleared; `NavRoute.json` has the waypoints | `GET /v1/commander/routes` | any |
| unsold data | Scans and samples that are unsold, sold or lost ([rules](UNSOLD-DATA.md)) | `GET /v1/commander/unsold-data` | any |
| owned ships | Ships, their places and modules, and stored modules ([rules](OWNED-SHIPS.md)) | `GET /v1/commander/ships` | any |
| missions | Open missions with what they need, and recently ended ones ([rules](MISSIONS.md)) | `GET /v1/commander/missions` | any |
| vouchers | Bounty vouchers and combat bonds that are not redeemed, by faction, and what deaths may have cost ([rules](VOUCHERS.md)) | `GET /v1/commander/vouchers` | any |
| crime debts | Fines and bounties that the commander owes, by faction and power, with their crimes ([rules](CRIME-DEBTS.md)) | `GET /v1/commander/crime-debts` | any |
| trades | Market purchases and sales with the profit that the game states, and what the cargo aboard cost ([rules](TRADES.md)) | `GET /v1/commander/trades` | any |
| profile | Commander name, credits, loan and game mode at the last game start, and lifetime totals; credits and wealth at each earlier one ([rules](COMMANDER-PROFILE.md)) | `GET /v1/commander/profile`, `GET /v1/commander/wealth` | any |
| ranks | Ranks, progress toward each next rank, and reputation with each superpower ([rules](RANKS.md)) | `GET /v1/commander/ranks` | any |
| faction reputation | Reputation with each minor faction as of the last arrival in a system with it ([rules](RANKS.md#minor-factions)) | `GET /v1/commander/factions` | any |
| engineers | Progress and grade with each engineer the game named ([rules](ENGINEERS.md)) | `GET /v1/commander/engineers` | any |
| community goals | Joined community goals with place, contribution, tier and bonus, and ended ones with the reward paid ([rules](COMMUNITY-GOALS.md)) | `GET /v1/commander/community-goals` | any |
| powerplay | The pledged power, rank, merits and time pledged, and recent merit gains by time and system ([rules](POWERPLAY.md)) | `GET /v1/commander/powerplay` | any |
| technology brokers | The kind of broker (Guardian or Human) and what was unlocked, at stations where the commander unlocked something ([rules](GALAXY-SEARCH.md#guardian-and-human-technology-brokers)) | `POST /v1/galaxy/search/stations` and the `station` filter of other galaxy searches | any |
| analyzed organics | Genera the commander analyzed on each body, sold or not ([rules](GALAXY-SEARCH.md#bodies-the-commander-has-finished)) | `hide_completed` of `POST /v1/galaxy/search/bodies` | any |

**Live use** is the announcement policy behind the [event client](EVENT-CLIENT.md)
and the dashboard voice. It starts empty at each connection and keeps no history.
`alerts` feeds exploration alerts for the current system. `load size` sets or forgets the cargo capacity
used to count construction loads. `narrated` means that the kind has its own
sentence; a client can subscribe to any other kind and hear a generic one. None
of these makes an event modeled.

**EDDN** names the public schemas from which the galaxy store projects the same
event when any player uploads it. Eddington does not copy private journal events
into the galaxy store. `commodity/3`, `outfitting/2`, `outfitting/3` and
`shipyard/2` are also projected; they correspond to `Market.json`,
`Outfitting.json` and `Shipyard.json`, not to journal events.

**Parser** is the first version that recognizes the kind. `none` means that
every version counts it as unknown.

The table is generated from
[`event_support.rs`](../edd-commander-state/src/event_support.rs) and the
EDDN projector's own list. Tests compare both with the readers' behavior. After
changing either, rewrite the table:

```sh
EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib event_support
```

<!-- event table start -->
| Event | Status | Read by | Live use | EDDN | Parser | Reason or open question |
| --- | --- | --- | --- | --- | --- | --- |
| `AfmuRepairs` | raw only | | | | 3 | Momentary repair; Loadout reports the current module health. |
| `ApproachBody` | modeled | body context | | | 1 | |
| `ApproachSettlement` | raw only | | | `approachsettlement/1` | 3 | Public settlement facts; the galaxy store takes them from EDDN. |
| `AsteroidCracked` | unsupported | | | | 3 | What did I mine, where, and at what rate? [#203](https://github.com/rye/edda/issues/203) |
| `Backpack` | raw only | | | | 3 | The collector captures the contents from Backpack.json. |
| `BookTaxi` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `Bounty` | modeled | vouchers | narrated | | 3 | |
| `BuyAmmo` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `BuyDrones` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `BuyExplorationData` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `BuyMicroResources` | raw only | | | | 5 | On-foot gear; no read covers on-foot play. |
| `CapShipBond` | modeled | vouchers | | | none | |
| `Cargo` | modeled | trades | | | 3 | |
| `CargoDepot` | modeled | missions, trades | | | 3 | |
| `CargoTransfer` | modeled | trades | | | none | |
| `CarrierDepositFuel` | modeled | trades | | | none | |
| `CarrierJump` | modeled | location, exploration, body context, construction, system survey, expeditions, unsold data, owned ships, vouchers, trades, faction reputation, powerplay | alerts | `journal/1` | 1 | |
| `CarrierJumpCancelled` | unsupported | | | | 4 | Is a fleet carrier jump pending, and to where? |
| `CarrierJumpRequest` | unsupported | | | | 4 | Is a fleet carrier jump pending, and to where? |
| `ClearImpound` | raw only | | | | 4 | Releases an impounded ship; StoredShips lists the result. |
| `ClearSavedGame` | modeled | profile, system survey, expeditions, unsold data, owned ships, missions, vouchers, crime debts, trades, ranks, faction reputation, engineers, community goals, powerplay, technology brokers, analyzed organics | | | none | |
| `CodexEntry` | unsupported | | | `codexentry/1` | 3 | Which codex entries have I logged, and where? |
| `CollectCargo` | modeled | trades | | | 3 | |
| `ColonisationBeaconDeployed` | raw only | | | | 3 | Carries no fields that identify the site. |
| `ColonisationConstructionDepot` | modeled | construction | narrated | | 3 | |
| `ColonisationContribution` | modeled | construction, trades | narrated | | 3 | Not read yet: How much have I delivered to each depot? |
| `ColonisationSystemClaim` | unsupported | | | | 3 | Which systems have I claimed for colonization? |
| `Commander` | modeled | profile, vouchers, crime debts, trades, faction reputation, engineers | | | 1 | |
| `CommitCrime` | modeled | crime debts | narrated | | 3 | |
| `CommunityGoal` | modeled | community goals | | | 3 | |
| `CommunityGoalDiscard` | modeled | community goals | | | 3 | |
| `CommunityGoalJoin` | modeled | community goals | | | 3 | |
| `CommunityGoalReward` | modeled | community goals | | | 3 | |
| `CompleteConstruction` | raw only | | | | 3 | Carries no fields; the depot report says when a site is complete. |
| `Continued` | raw only | | | | 4 | Marks the next file of the same session. |
| `CrewAssign` | raw only | | | | 3 | NPC crew; no read depends on it. |
| `CrewFire` | raw only | | | | 4 | NPC crew; no read depends on it. |
| `CrewHire` | raw only | | | | 4 | NPC crew; no read depends on it. |
| `CrimeBountyPayoff` | modeled | crime debts | narrated | | 5 | |
| `CrimeConfirm` | modeled | crime debts | | | none | |
| `CrimeVictim` | raw only | | | | 3 | Crime by somebody else; the commander owes nothing. |
| `DataScanned` | raw only | | | | 3 | Type of a scanned data link, without its contents. |
| `Died` | modeled | unsold data, owned ships, vouchers, crime debts, trades | | | 3 | |
| `Disembark` | modeled | expeditions, unsold data, owned ships, vouchers, trades | alerts, narrated | | 3 | Not read yet: Which bodies have I walked on? |
| `DockFighter` | raw only | | | | 3 | Vehicle change; Status.json reports the current vehicle. |
| `DockSRV` | modeled | unsold data, owned ships, vouchers, trades | narrated | | 3 | |
| `Docked` | modeled | construction, owned ships, trades | narrated | `journal/1` | 3 | |
| `DockingCancelled` | raw only | | | | 4 | Momentary clearance; Docked records an arrival. |
| `DockingDenied` | raw only | | | `dockingdenied/1` | 3 | Momentary refusal; a later request can succeed. |
| `DockingGranted` | raw only | | | `dockinggranted/1` | 3 | Momentary clearance; Docked records an arrival. |
| `DockingRequested` | raw only | | | | 3 | Momentary clearance; Docked records an arrival. |
| `DockingTimeout` | raw only | | | | 4 | Momentary clearance; Docked records an arrival. |
| `EjectCargo` | modeled | trades | | | 3 | |
| `Embark` | modeled | unsold data, owned ships, vouchers, trades | narrated | | 3 | |
| `EngineerContribution` | modeled | materials, trades | | | 5 | Not read yet: What did I give each engineer to unlock them? |
| `EngineerCraft` | modeled | materials, owned ships | | | 3 | Not read yet: What did the engineering on each module take? |
| `EngineerProgress` | modeled | engineers | | | 3 | |
| `EscapeInterdiction` | raw only | | | | 3 | Momentary ship or combat state. |
| `FCMaterials` | raw only | | | `fcmaterials_capi/1`, `fcmaterials_journal/1` | none | Announces FCMaterials.json, which holds the offers of a carrier's bartender. |
| `FSDJump` | modeled | location, exploration, body context, construction, system survey, expeditions, unsold data, owned ships, vouchers, trades, faction reputation, powerplay | alerts, narrated | `journal/1` | 1 | Not read yet: How far along the plotted route am I, and will the fuel last? [#202](https://github.com/rye/edda/issues/202) |
| `FSDTarget` | unsupported | | | | 1 | How far along the plotted route am I, and will the fuel last? [#202](https://github.com/rye/edda/issues/202) |
| `FSSAllBodiesFound` | modeled | system survey, expeditions | alerts, narrated | `fssallbodiesfound/1` | 3 | |
| `FSSBodySignals` | modeled | exploration, body context | alerts, narrated | `fssbodysignals/1` | 1 | |
| `FSSDiscoveryScan` | modeled | system survey, expeditions, unsold data | narrated | `fssdiscoveryscan/1` | 3 | |
| `FSSSignalDiscovered` | unsupported | | | `fsssignaldiscovered/1` | 3 | Which stations, sites and signal sources have I seen in this system? |
| `FactionKillBond` | modeled | vouchers | | | 3 | |
| `FetchRemoteModule` | modeled | owned ships | | | 3 | |
| `FighterDestroyed` | raw only | | | | 3 | Vehicle change; Status.json reports the current vehicle. |
| `FighterRebuilt` | raw only | | | | 3 | Vehicle change; Status.json reports the current vehicle. |
| `Fileheader` | raw only | | | | 1 | Game version and language of the journal file. |
| `Friends` | raw only | | | | 3 | Social activity involving other players. |
| `FuelScoop` | unsupported | | | | 3 | How far along the plotted route am I, and will the fuel last? [#202](https://github.com/rye/edda/issues/202) |
| `GameModeChange` | raw only | | | | 3 | Session setting. |
| `HeatDamage` | raw only | | | | 3 | Momentary ship or combat state. |
| `HeatWarning` | raw only | | | | 3 | Momentary ship or combat state. |
| `HullDamage` | raw only | | | | 3 | Momentary ship or combat state. |
| `Interdicted` | raw only | | | | 4 | Momentary ship or combat state. |
| `Interdiction` | raw only | | | | 3 | Momentary ship or combat state. |
| `JetConeBoost` | raw only | | | | 3 | FSDJump records whether the jump used a boost. |
| `JoinACrew` | modeled | unsold data, owned ships, vouchers, trades | | | none | |
| `JoinedSquadron` | raw only | | | | 3 | Social activity involving other players. |
| `LaunchDrone` | raw only | | | | 3 | Limpet launch; Cargo.json has the remaining count. |
| `LaunchFighter` | raw only | | | | 3 | Vehicle change; Status.json reports the current vehicle. |
| `LaunchSRV` | modeled | unsold data, owned ships, vouchers, trades | narrated | | 3 | |
| `LeaveBody` | modeled | body context | | | 1 | |
| `Liftoff` | modeled | body context, unsold data, owned ships, vouchers, trades | | | 1 | |
| `LoadGame` | modeled | profile, expeditions, vouchers, crime debts, trades, faction reputation, engineers | | | 1 | |
| `Loadout` | modeled | owned ships | load size | | 3 | |
| `Location` | modeled | location, exploration, body context, construction, system survey, expeditions, unsold data, owned ships, vouchers, trades, faction reputation, powerplay | alerts | `journal/1` | 1 | |
| `Market` | raw only | | | | 3 | Announces Market.json, which holds the prices. |
| `MarketBuy` | modeled | trades | | | 3 | |
| `MarketSell` | modeled | trades | | | 3 | |
| `MassModuleStore` | modeled | owned ships | load size | | 4 | |
| `MaterialCollected` | modeled | materials | narrated | | 1 | |
| `MaterialDiscarded` | modeled | materials | | | 1 | |
| `MaterialDiscovered` | raw only | | | | 3 | First sighting of a material; MaterialCollected has the counts. |
| `MaterialTrade` | modeled | materials | narrated | | 1 | |
| `Materials` | modeled | materials | | | 1 | |
| `MiningRefined` | modeled | trades | | | 3 | Not read yet: What did I mine, where, and at what rate? [#203](https://github.com/rye/edda/issues/203) |
| `MissionAbandoned` | modeled | missions | | | 3 | |
| `MissionAccepted` | modeled | missions, trades | | | 3 | |
| `MissionCompleted` | modeled | materials, missions, trades | | | 3 | Not read yet: Which permits, commodities and faction effects did this mission give? |
| `MissionFailed` | modeled | missions | | | 3 | |
| `MissionRedirected` | modeled | missions | | | 3 | |
| `Missions` | modeled | missions | | | 3 | |
| `ModuleBuy` | modeled | owned ships | load size | | 3 | |
| `ModuleInfo` | raw only | | | | 3 | Announces ModulesInfo.json, which holds the modules. |
| `ModuleRetrieve` | modeled | owned ships | load size | | 3 | |
| `ModuleSell` | modeled | owned ships | load size | | 3 | |
| `ModuleSellRemote` | modeled | owned ships | | | 4 | |
| `ModuleStore` | modeled | owned ships | load size | | 3 | |
| `ModuleSwap` | modeled | owned ships | load size | | 3 | |
| `MultiSellExplorationData` | modeled | unsold data | | | 3 | |
| `Music` | raw only | | | | 3 | Soundtrack cue. |
| `NavBeaconScan` | modeled | system survey, expeditions | | `navbeaconscan/1` | 3 | |
| `NavRoute` | modeled | routes | | `navroute/1` | 3 | |
| `NavRouteClear` | modeled | routes | | | 3 | |
| `NewCommander` | modeled | profile, system survey, expeditions, unsold data, owned ships, missions, vouchers, crime debts, trades, ranks, faction reputation, engineers, community goals, powerplay, technology brokers, analyzed organics | | | none | |
| `NpcCrewPaidWage` | raw only | | | | 3 | NPC crew; no read depends on it. |
| `Outfitting` | raw only | | | | 3 | Announces Outfitting.json, which holds the stock. |
| `Passengers` | raw only | | | | 3 | Passengers aboard at startup; MissionAccepted has the count. |
| `PayBounties` | modeled | crime debts | | | 3 | |
| `PayFines` | modeled | crime debts | | | 3 | |
| `Powerplay` | modeled | powerplay | | | 3 | |
| `PowerplayCollect` | modeled | trades | | | 3 | Not read yet: Which Powerplay goods did I collect and deliver, and where? |
| `PowerplayDefect` | modeled | powerplay | | | none | |
| `PowerplayDeliver` | modeled | trades | | | 3 | Not read yet: Which Powerplay goods did I collect and deliver, and where? |
| `PowerplayJoin` | modeled | powerplay | | | none | |
| `PowerplayLeave` | modeled | powerplay | | | none | |
| `PowerplayMerits` | modeled | powerplay | | | 3 | |
| `PowerplayRank` | modeled | powerplay | | | 3 | |
| `Progress` | modeled | ranks | | | 3 | |
| `Promotion` | modeled | ranks | | | 3 | |
| `ProspectedAsteroid` | unsupported | | | | 3 | What did I mine, where, and at what rate? [#203](https://github.com/rye/edda/issues/203) |
| `Rank` | modeled | ranks | | | 3 | |
| `RebootRepair` | raw only | | | | 3 | Momentary repair; Loadout reports the current module health. |
| `ReceiveText` | raw only | | | | 3 | Private messages and NPC chatter. |
| `RedeemVoucher` | modeled | vouchers | | | 3 | |
| `RefuelAll` | unsupported | | | | 3 | How far along the plotted route am I, and will the fuel last? [#202](https://github.com/rye/edda/issues/202) |
| `RefuelPartial` | unsupported | | | | 4 | How far along the plotted route am I, and will the fuel last? [#202](https://github.com/rye/edda/issues/202) |
| `Repair` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `RepairAll` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `RepairDrone` | raw only | | | | 4 | Momentary ship or combat state. |
| `Reputation` | modeled | ranks | | | 3 | |
| `ReservoirReplenished` | unsupported | | | | 3 | How far along the plotted route am I, and will the fuel last? [#202](https://github.com/rye/edda/issues/202) |
| `RestockVehicle` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `Resurrect` | modeled | unsold data, owned ships, vouchers, crime debts, trades | | | 3 | |
| `SAAScanComplete` | modeled | exploration, system survey, expeditions, unsold data | alerts, narrated | | 1 | |
| `SAASignalsFound` | modeled | exploration, body context | alerts, narrated | `journal/1` | 1 | Not read yet: Which genera on this body are still unsampled? [#205](https://github.com/rye/edda/issues/205) |
| `SRVDestroyed` | modeled | unsold data, owned ships, vouchers, trades | | | 4 | |
| `Scan` | modeled | exploration, body context, body scans, system survey, expeditions, unsold data | alerts, narrated | `journal/1` | 1 | Not read yet: Which of my chosen scan targets are done? [#200](https://github.com/rye/edda/issues/200) |
| `ScanBaryCentre` | raw only | | | `scanbarycentre/1` | 3 | Orbit of a barycenter; body reads have no use for it. |
| `ScanOrganic` | modeled | expeditions, unsold data, analyzed organics | alerts, narrated | `scanorganic/1` | 3 | Not read yet: How many samples of each species on this body are done? [#205](https://github.com/rye/edda/issues/205) |
| `Scanned` | raw only | | | | 3 | Momentary ship or combat state. |
| `ScientificResearch` | modeled | materials | | | 5 | Not read yet: Which community goals have I joined, and what reward have I reached? |
| `Screenshot` | raw only | | | | 4 | Local image file name. |
| `SearchAndRescue` | modeled | trades | | | 3 | |
| `SellDrones` | raw only | | | | 3 | Service cost; only a full credit ledger would need it. |
| `SellExplorationData` | modeled | unsold data | | | 4 | |
| `SellOrganicData` | modeled | unsold data | | | 4 | |
| `SellShipOnRebuy` | modeled | owned ships | | | 4 | |
| `SendText` | raw only | | | | 3 | Private messages. |
| `SetUserShipName` | modeled | owned ships | | | 3 | |
| `ShieldState` | raw only | | | | 3 | Momentary ship or combat state. |
| `ShipLocker` | raw only | | | | 3 | The collector captures the contents from ShipLocker.json. |
| `ShipRedeemed` | modeled | owned ships | | | 3 | |
| `ShipTargeted` | raw only | | | | 3 | Momentary target lock; often repeats for one ship. |
| `Shipyard` | raw only | | | | 3 | Announces Shipyard.json, which holds the stock. |
| `ShipyardBuy` | modeled | owned ships | | | 4 | |
| `ShipyardNew` | modeled | owned ships | load size | | 4 | |
| `ShipyardRedeem` | raw only | | | | 3 | ShipRedeemed follows with the new ship. |
| `ShipyardSell` | modeled | owned ships | | | 3 | |
| `ShipyardSwap` | modeled | owned ships | load size | | 3 | |
| `ShipyardTransfer` | modeled | owned ships | | | 3 | |
| `Shutdown` | modeled | construction, expeditions | | | 1 | |
| `SquadronCreated` | raw only | | | | 3 | Social activity involving other players. |
| `SquadronStartup` | raw only | | | | 3 | Social activity involving other players. |
| `StartJump` | modeled | body context, construction | | | 1 | |
| `Statistics` | modeled | profile | | | 3 | Not read yet: What are my lifetime crew, theft, suit and on-foot kill totals, and what did I spend on fuel and repairs? |
| `StoredModules` | modeled | owned ships | | | 3 | |
| `StoredShips` | modeled | owned ships | | | 3 | |
| `SuitLoadout` | raw only | | | | 3 | On-foot gear; no read covers on-foot play. |
| `SupercruiseDestinationDrop` | raw only | | | | 3 | Arrival label; SupercruiseExit and Docked record the place. |
| `SupercruiseEntry` | raw only | | | | 3 | Flight phase; jumps and SupercruiseExit record the place. |
| `SupercruiseExit` | modeled | body context | | | 1 | |
| `Synthesis` | modeled | materials | | | 3 | |
| `TechnologyBroker` | modeled | materials, technology brokers, trades | | | 5 | |
| `Touchdown` | modeled | body context | alerts, narrated | | 1 | |
| `USSDrop` | raw only | | | | 3 | Arrival label of a short-lived signal source. |
| `UnderAttack` | raw only | | | | 3 | Momentary ship or combat state. |
| `Undocked` | modeled | construction, owned ships | | | 3 | |
| `VehicleSwitch` | raw only | | | | 3 | Vehicle change; Status.json reports the current vehicle. |
| `WingAdd` | raw only | | | | 4 | Social activity involving other players. |
| `WingInvite` | raw only | | | | 4 | Social activity involving other players. |
| `WingJoin` | raw only | | | | 4 | Social activity involving other players. |
| `WingLeave` | raw only | | | | 4 | Social activity involving other players. |
<!-- event table end -->

## Parser versions

Parser **3** expands the filesystem journal replay's handling of engineering
materials, parser **4** recognizes more kinds, and parser **5** applies material
spending at engineers, research goals and technology brokers. Parsers 1 and 2 retain their
prior semantics, including conservative invalidation on events that those
versions do not recognize.

### Added interpretation

- `EngineerCraft.Ingredients` and `Synthesis.Materials` subtract the journal's
  exact material counts. Their array format is documented in Frontier's
  [Player Journal manual](https://hosting.zaonce.net/community/journal/v10/Journal_Manual_v10.pdf).
- `MissionCompleted.MaterialsReward` adds recorded rewards. An absent reward list
  means no material reward; a present malformed list invalidates completeness.
- 131 additional exact event kinds are recognized as neutral to the ship's
  Raw, Manufactured and Encoded inventory. These include signal observations,
  music, targeting, communications, cargo/market transactions, ship/module state,
  fuel, docking, ranks, and Odyssey locker/backpack snapshots. Recognition does
  not imply separate models for those event families or tracking their contents.
  The reviewed list is in
  [`neutral.rs`](../edd-commander-state/src/materials/neutral.rs).

Costs generally omit material categories. The reducer resolves a name only when
it belongs to exactly one category already observed in inventory. Explicit
categories must be valid. Names are case insensitive; localized names are never
used to infer identity. Unresolved or ambiguous identities, duplicate entries,
and malformed quantities invalidate completeness without partially applying the
malformed transaction. Underflow/overflow leaves the affected count unchanged
and marks its category incomplete. Deltas never establish completeness without
a snapshot. Category evidence records the transaction kind, sequence and clocks;
neutral events do not refresh inventory evidence.

Unknown event kinds still increment `unknown_events` and invalidate all three
material categories. This list is deliberately exact; future kinds are not
silently treated as harmless.

Parser 4 also recognizes 24 routine kinds as material-neutral, including
`SellExplorationData`, `SellOrganicData`, `Screenshot`, `RefuelPartial`,
`ClearImpound`, docking timeouts and cancellations, interdictions, ship and
remote-module purchases and sales, crew hiring, wing changes, carrier jump
requests and journal continuation. Their documented fields in the
[EDCD journal documentation](https://elite-journal.readthedocs.io/en/latest/)
name no engineering material. Parser 3 keeps treating them as unsupported, so
existing generations replay unchanged.

Parsers 3 and 4 treat `TechnologyBroker`, `EngineerContribution`,
`ScientificResearch`, `BuyMicroResources` and `CrimeBountyPayoff` as unknown,
so each one marks all three material categories incomplete until the next
`Materials` snapshot. Parser 5 recognizes all five. Its field layouts follow the
[station services](https://elite-journal.readthedocs.io/en/latest/Station%20Services.html)
and [Odyssey](https://elite-journal.readthedocs.io/en/latest/New%20in%20Odyssey.html#buymicroresources)
pages of the EDCD journal documentation:

- `EngineerContribution` with `Type` `Materials` subtracts `Quantity` of the
  named `Material`. The event carries no category, so the name must belong to
  exactly one category already observed in inventory, as for other costs.
  Contributions of the documented types `Commodity`, `Credits`, `Bond` and
  `Bounty` change no material. Any other or missing `Type` marks the inventory
  incomplete.
- `ScientificResearch` subtracts `Count` of the material in `Name` and
  `Category`.
- `TechnologyBroker` subtracts each entry of `Materials`. A missing `Materials`
  list marks the inventory incomplete. `Commodities` are cargo and change no
  material, even when a name matches one. Independently of the inventory
  parser version, the technology brokers index reads the broker kind, market
  and unlocked items from the same event.
- `BuyMicroResources` is neutral when every item, in the single-item form or in
  the `MicroResources` list, has one of the Odyssey categories `Item`,
  `Component`, `Data` or `Consumable`. The documentation also lists Raw,
  Manufactured and Encoded among its categories. A purchase with one of those, a
  missing category or an empty list marks the inventory incomplete instead of
  guessing what it added.
- `CrimeBountyPayoff` is neutral. It arrived with game update 4.5 and is not in
  the EDCD documentation yet. Its observed fields, `WasGlobalPayoff`,
  `MaxTierPaidOff` and a `Jurisdictions` list of `Type`, `Name`, `FactionID`,
  `CrimeTier`, `Bounty` and `Fine` ([bounty hunting](BOUNTY-HUNTING.md)), name
  no material.

The same validation as parser 3 applies: a malformed or negative amount, an
unresolved or ambiguous name, or an invalid category marks all three categories
incomplete and applies no part of the event. Category evidence names the
event as `EngineerContribution`, `ScientificResearch` or `TechnologyBroker`.
Parsers 1 through 4 keep their meaning; pinned replay hashes check that.

## Run it

The replay harness selects parser 4 by default. Use a new output directory:

```sh
cargo build --offline -p eddington
python3 scripts/replay-journals.py \
  --journal-dir .eddington/journals --bin-dir /absolute/cargo/target/debug \
  --run-dir .eddington/results/new-expanded-history-run
```

Pass `--parser-version 5` to apply material spending at engineers, research
goals and technology brokers. Whether parser 5 becomes the default is still
open. Pass `--parser-version 1`, `2`, or `3` to compare historical behavior. The harness
reports the selected version, unsupported count, warnings, per-disposition counts
and category completeness, alongside transport/restart acceptance.

For a filesystem API, explicitly pass `--journal-parser-version 4` or `5`.
Omitting the flag retains parser 1. Each open rebuilds derived state from immutable raw history;
keep the flag in the launch configuration to select the same interpretation after
restart. Processing diagnostics record the actual selected version.

SQL authorities continue using their declared parser. To select parser 3, 4 or
5, use the explicit [SQL parser upgrade workflow](COMMANDER-PARSER-UPGRADE.md),
which installs migrations 35, 55 and 86 and rebuilds an inactive generation
before activation. The
filesystem flag conflicts with `--commander-sql-config`. Neither installing a new
binary nor running an isolated replay upgrades an existing authority.

## Verification

Synthetic regression tests cover costs, rewards, category evidence, neutral
classification, unknown events, malformed/unresolved/ambiguous transactions,
range failures, checkpoint round-trips, parser 1/2 compatibility, and exact replay
after restart/duplicate delivery. No private journal payloads are committed.

### Local-history acceptance — 2026-10-31

The same 36 copied journals / 33,369 complete records that previously produced
28,647 unsupported records under parser 1 passed under parser 3:

| Result | Parser 1 baseline | Parser 3 |
| --- | ---: | ---: |
| Unsupported records | 28,647 | 0 |
| Final complete categories | 0 of 3 | 3 of 3 |
| Warnings | `UNSUPPORTED_JOURNAL_EVENTS` | None |

Parser 3 applied 215 consumption events (209 engineering and six synthesis).
All ten completed missions in this history had no material reward list; reward
handling is verified with synthetic fixtures. Inventory-neutral recognition is
not a claim of full semantic models; the [event table](#event-table) says which
kinds have one. This history contains no `Interdicted`, `DockingCancelled`,
`SellOrganicData` or `CrimeBountyPayoff`. Parser 3 does not recognize any of
the four, and parser 4 recognizes all but the last.

The actual collector/API replay passed exact archived bytes/order/offsets,
contiguous receipt/processing watermarks, final location, unchanged sources,
restart context/inventory equivalence and collector restart without reupload.
Elapsed time was 213.558 seconds under concurrent verification; this is not a
controlled throughput benchmark. Completeness means the reducer has a snapshot
and no detected gaps in the interpreted history, not independent game-server
confirmation.

Private evidence: `.eddington/results/journal-expanded-v3-2026-10-31/report.json` and
`disposition-summary.json`. The updated harness also passed a five-record
synthetic history including a future unknown event, which correctly invalidated
completeness. The fast verification lane passed architecture checks, strict
Clippy and **230 ordinary tests** (199 explicit acceptance tests remain ignored
in that lane). Log: `.eddington/results/verification-expanded-v3-fast-2026-10-31.log`.

## Independent snapshot reconciliation

The [read-only inventory audit](JOURNAL-INVENTORY-AUDIT.md) now compares calculated
counts against later `Materials` snapshots. The copied history yielded 117
matching categories, nine discrepancies across five session-start snapshots, and
three initial categories without a prior basis for comparison. This is stronger
evidence than event recognition alone, and exposes remaining discrepancies without
rewriting checkpoints or changing parser3 semantics.
