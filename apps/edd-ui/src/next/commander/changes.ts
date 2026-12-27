/**
 * Which reads an event of the journal can change. docs/JOURNAL-EVENT-SUPPORT.md says which part of the server uses
 * which event, and a test compares the two. An event that is not here changes no read, or nobody knows that it does:
 * then the regular refresh shows it.
 */
import type { ReadName } from "./reads";

const arrivals = "CarrierJump FSDJump Location", starts = "Commander LoadGame", over = "ClearSavedGame NewCommander";
const onBoard = "Died Disembark DockSRV Embark JoinACrew LaunchSRV Liftoff Resurrect SRVDestroyed";

const causes: readonly (readonly [reads: readonly ReadName[], events: string])[] = [
	[["context"], arrivals],
	[["inventory"], "EngineerContribution EngineerCraft MaterialCollected MaterialDiscarded MaterialTrade Materials MissionCompleted ScientificResearch Synthesis TechnologyBroker"],
	[["opportunities"], `${arrivals} FSSBodySignals SAAScanComplete SAASignalsFound Scan`],
	[["bodyContext"], `${arrivals} ApproachBody FSSBodySignals LeaveBody Liftoff SAASignalsFound Scan StartJump SupercruiseExit Touchdown`],
	[["survey"], `${arrivals} ${over} FSSAllBodiesFound FSSDiscoveryScan NavBeaconScan SAAScanComplete Scan`],
	[["unsold"], `${arrivals} ${over} ${onBoard} FSSDiscoveryScan MultiSellExplorationData SAAScanComplete Scan ScanOrganic SellExplorationData SellOrganicData`],
	[["ships", "fittedModules", "storedModules"], `${arrivals} ${over} ${onBoard} Docked EngineerCraft FetchRemoteModule Loadout MassModuleStore ModuleBuy ModuleRetrieve ModuleSell ModuleSellRemote ModuleStore ModuleSwap
		SellShipOnRebuy SetUserShipName ShipRedeemed ShipyardBuy ShipyardNew ShipyardSell ShipyardSwap ShipyardTransfer StoredModules StoredShips Undocked`],
	[["openMissions"], `${over} CargoDepot MissionAbandoned MissionAccepted MissionCompleted MissionFailed MissionRedirected Missions`],
	[["endedMissions"], `${over} MissionAbandoned MissionCompleted MissionFailed Missions`],
	[["profile", "wealth"], `${starts} ${over} Statistics`],
	[["ranks"], `${over} Progress Promotion Rank Reputation`],
	[["factions"], `${arrivals} ${starts} ${over}`],
	[["engineers"], `${starts} ${over} EngineerProgress`],
	[["communityGoals"], `${over} CommunityGoal CommunityGoalDiscard CommunityGoalJoin CommunityGoalReward`],
	[["powerplay"], `${arrivals} ${over} Powerplay PowerplayDefect PowerplayJoin PowerplayLeave PowerplayMerits PowerplayRank`],
	[["routes", "routeCheck"], "NavRoute NavRouteClear"],
	// The game writes these two lists to files of their own, and the event at the same time.
	[["cargo"], "Cargo"], [["shipLocker"], "ShipLocker"],
];

const byEvent = new Map<string, Set<ReadName>>();
for (const [reads, events] of causes) for (const event of events.split(/\s+/)) {
	const known = byEvent.get(event) ?? new Set();
	reads.forEach(read => known.add(read));
	byEvent.set(event, known);
}
const nothing: ReadonlySet<ReadName> = new Set();
export const changedBy = (event: string): ReadonlySet<ReadName> => byEvent.get(event) ?? nothing;
export const knownEvents = [...byEvent.keys()];
