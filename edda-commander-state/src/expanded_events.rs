//! Parser v3 and v4. Recognition here concerns the Raw/Manufactured/Encoded
//! inventory contract; it does not claim full state models for these events.
use crate::reducer::{canonical_category, timestamp};
use crate::{
	EXPANDED_PARSER_VERSION, InventoryEventKind, MATERIAL_NEUTRAL_PARSER_VERSION, Projection,
	StoredRecord,
};
use serde_json::Value;
use std::collections::BTreeSet;

impl Projection {
	pub(crate) fn apply_expanded_event(
		&mut self,
		event: &str,
		v: &Value,
		stored: &StoredRecord,
	) -> Option<&'static str> {
		if !matches!(
			self.parser_version,
			EXPANDED_PARSER_VERSION | MATERIAL_NEUTRAL_PARSER_VERSION
		) {
			return None;
		}
		let (field, kind, add) = match event {
			"EngineerCraft" => ("Ingredients", InventoryEventKind::EngineerCraft, false),
			"Synthesis" => ("Materials", InventoryEventKind::Synthesis, false),
			"MissionCompleted" => (
				"MaterialsReward",
				InventoryEventKind::MissionCompleted,
				true,
			),
			_ if MATERIAL_NEUTRAL_EVENTS.binary_search(&event).is_ok()
				|| (self.parser_version == MATERIAL_NEUTRAL_PARSER_VERSION
					&& V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS
						.binary_search(&event)
						.is_ok()) =>
			{
				return Some("ignored_known_event");
			}
			_ => return None,
		};
		// Rewards are optional; consumption lists must be present. No recipe
		// lookup, localized-name matching, or assumption about reward amounts.
		if add && v.get(field).is_none() {
			return Some("mission_completed");
		}
		let Some(items) = v.get(field).and_then(Value::as_array) else {
			self.invalidate_inventory("INVALID_MATERIAL_TRANSACTION");
			return Some("invalid_inventory_transaction");
		};
		let mut changes = Vec::new();
		let mut seen = BTreeSet::new();
		for item in items {
			let parsed = (|| {
				let name = item.get("Name")?.as_str()?;
				if name.is_empty() || name.len() > 256 {
					return None;
				}
				let name = name.to_ascii_lowercase();
				let count = item.get("Count")?.as_u64()?;
				let category = if let Some(category) = item.get("Category") {
					canonical_category(category.as_str()?)?
				} else {
					// Consumption events omit Category. Use only unambiguous
					// membership already observed in snapshots/deltas. Missing
					// or ambiguous identity remains unknown, never guessed.
					let mut categories =
						["Raw", "Manufactured", "Encoded"]
							.into_iter()
							.filter(|category| {
								self.material_inventory
									.get(*category)
									.is_some_and(|counts| counts.contains_key(&name))
							});
					let category = categories.next()?;
					if categories.next().is_some() {
						return None;
					}
					category
				};
				if !seen.insert((category, name.clone())) {
					return None;
				}
				Some((category, name, count))
			})();
			let Some(change) = parsed else {
				// Validate the entire transaction before applying any part.
				self.invalidate_inventory("UNRESOLVED_MATERIAL_TRANSACTION");
				return Some("invalid_inventory_transaction");
			};
			changes.push(change);
		}
		for (category, name, count) in changes {
			self.delta(category, &name, count, add);
			self.inventory_event(category, kind, v, stored);
		}
		if !items.is_empty() {
			self.inventory_observed_at = timestamp(v);
		}
		Some(if add {
			"inventory_reward"
		} else {
			"inventory_consumption"
		})
	}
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
/// Microresource trades stay unsupported: `BuyMicroResources` documents Raw,
/// Manufactured and Encoded categories.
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

#[cfg(test)]
mod tests {
	use super::{MATERIAL_NEUTRAL_EVENTS, V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS};

	#[test]
	fn neutral_tables_are_strictly_sorted_and_disjoint() {
		for table in [
			MATERIAL_NEUTRAL_EVENTS,
			V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS,
		] {
			assert!(table.windows(2).all(|pair| pair[0] < pair[1]));
		}
		assert!(
			V4_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS
				.iter()
				.all(|event| MATERIAL_NEUTRAL_EVENTS.binary_search(event).is_err())
		);
	}
}
