//! Event kinds that are known to leave material counts alone, by the parser
//! version that first knew them.
use crate::{MATERIAL_NEUTRAL_PARSER_VERSION, MATERIAL_SPEND_PARSER_VERSION};

/// Whether this parser version knows that the kind changes no materials.
/// Knowing that much says nothing about whether anything else reads the event.
pub(super) fn is_neutral(kind: &str, parser_version: u32) -> bool {
	let contains = |table: &[&str]| table.binary_search(&kind).is_ok();
	contains(MATERIAL_NEUTRAL_EVENTS)
		|| (parser_version >= MATERIAL_NEUTRAL_PARSER_VERSION
			&& contains(V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS))
		|| (parser_version >= MATERIAL_SPEND_PARSER_VERSION
			&& contains(V5_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS))
}

/// Exact reviewed kinds only. Cargo commodities, Odyssey locker/backpack items,
/// credit transactions and observations are distinct from engineering materials.
/// Unknown/future kinds still take the conservative unsupported-event path.
const MATERIAL_NEUTRAL_EVENTS: &[&str] = &[
	"AfmuRepairs",
	"ApproachSettlement",
	"AsteroidCracked",
	"Backpack",
	"BookTaxi",
	"Bounty",
	"BuyAmmo",
	"BuyDrones",
	"BuyExplorationData",
	"Cargo",
	"CargoDepot",
	"CodexEntry",
	"CollectCargo",
	"ColonisationBeaconDeployed",
	"ColonisationConstructionDepot",
	"ColonisationContribution",
	"ColonisationSystemClaim",
	"CommitCrime",
	"CommunityGoal",
	"CommunityGoalDiscard",
	"CommunityGoalJoin",
	"CommunityGoalReward",
	"CompleteConstruction",
	"CrewAssign",
	"CrimeVictim",
	"DataScanned",
	"Died",
	"Disembark",
	"DockFighter",
	"DockSRV",
	"Docked",
	"DockingDenied",
	"DockingGranted",
	"DockingRequested",
	"EjectCargo",
	"Embark",
	"EngineerProgress",
	"EscapeInterdiction",
	"FSSAllBodiesFound",
	"FSSDiscoveryScan",
	"FSSSignalDiscovered",
	"FactionKillBond",
	"FetchRemoteModule",
	"FighterDestroyed",
	"FighterRebuilt",
	"Friends",
	"FuelScoop",
	"GameModeChange",
	"HeatDamage",
	"HeatWarning",
	"HullDamage",
	"Interdiction",
	"JetConeBoost",
	"JoinedSquadron",
	"LaunchDrone",
	"LaunchFighter",
	"LaunchSRV",
	"Loadout",
	"Market",
	"MarketBuy",
	"MarketSell",
	"MaterialDiscovered",
	"MiningRefined",
	"MissionAbandoned",
	"MissionAccepted",
	"MissionFailed",
	"MissionRedirected",
	"Missions",
	"ModuleBuy",
	"ModuleInfo",
	"ModuleRetrieve",
	"ModuleSell",
	"ModuleStore",
	"ModuleSwap",
	"MultiSellExplorationData",
	"Music",
	"NavBeaconScan",
	"NavRoute",
	"NavRouteClear",
	"NpcCrewPaidWage",
	"Outfitting",
	"Passengers",
	"PayBounties",
	"PayFines",
	"Powerplay",
	"PowerplayCollect",
	"PowerplayDeliver",
	"PowerplayMerits",
	"PowerplayRank",
	"Progress",
	"Promotion",
	"ProspectedAsteroid",
	"Rank",
	"RebootRepair",
	"ReceiveText",
	"RedeemVoucher",
	"RefuelAll",
	"Repair",
	"RepairAll",
	"Reputation",
	"ReservoirReplenished",
	"RestockVehicle",
	"Resurrect",
	"ScanBaryCentre",
	"ScanOrganic",
	"Scanned",
	"SearchAndRescue",
	"SellDrones",
	"SendText",
	"SetUserShipName",
	"ShieldState",
	"ShipLocker",
	"ShipRedeemed",
	"ShipTargeted",
	"Shipyard",
	"ShipyardRedeem",
	"ShipyardSell",
	"ShipyardSwap",
	"ShipyardTransfer",
	"SquadronCreated",
	"SquadronStartup",
	"Statistics",
	"StoredModules",
	"StoredShips",
	"SuitLoadout",
	"SupercruiseDestinationDrop",
	"SupercruiseEntry",
	"USSDrop",
	"UnderAttack",
	"Undocked",
	"VehicleSwitch",
];

/// Parser v4 additions. The v3 table above stays fixed so existing generations
/// replay unchanged. Each kind's documented fields name no engineering material.
/// `BuyMicroResources` stays unsupported here, because it documents Raw,
/// Manufactured and Encoded categories; parser v5 reads its categories.
const V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS: &[&str] = &[
	"CarrierJumpCancelled",
	"CarrierJumpRequest",
	"ClearImpound",
	"Continued",
	"CrewFire",
	"CrewHire",
	"DockingCancelled",
	"DockingTimeout",
	"Interdicted",
	"MassModuleStore",
	"ModuleSellRemote",
	"RefuelPartial",
	"RepairDrone",
	"SRVDestroyed",
	"Screenshot",
	"SellExplorationData",
	"SellOrganicData",
	"SellShipOnRebuy",
	"ShipyardBuy",
	"ShipyardNew",
	"WingAdd",
	"WingInvite",
	"WingJoin",
	"WingLeave",
];

/// Parser v5 additions beside the events that `Materials::apply_spending` reads.
/// `CrimeBountyPayoff` appeared with game update 4.5 and is not in the EDCD
/// documentation yet. Its observed fields (`WasGlobalPayoff`,
/// `MaxTierPaidOff` and `Jurisdictions` with `Type`, `Name`, `FactionID`,
/// `CrimeTier`, `Bounty` and `Fine`) name no engineering material.
const V5_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS: &[&str] = &["CrimeBountyPayoff"];

#[cfg(test)]
mod tests {
	use super::{
		MATERIAL_NEUTRAL_EVENTS, V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS,
		V5_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS,
	};

	#[test]
	fn neutral_tables_are_strictly_sorted_and_disjoint() {
		let tables = [
			MATERIAL_NEUTRAL_EVENTS,
			V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS,
			V5_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS,
		];
		for table in tables {
			assert!(table.windows(2).all(|pair| pair[0] < pair[1]));
		}
		for (index, table) in tables.iter().enumerate() {
			for other in &tables[index + 1..] {
				assert!(
					table
						.iter()
						.all(|event| other.binary_search(event).is_err())
				);
			}
		}
	}
}
