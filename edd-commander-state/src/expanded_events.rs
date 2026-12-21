//! Parser v3, v4 and v5. Recognition here concerns the Raw/Manufactured/Encoded
//! inventory contract; it does not claim full state models for these events.
use crate::reducer::{canonical_category, timestamp};
use crate::{
	EXPANDED_PARSER_VERSION, InventoryEventKind, MATERIAL_NEUTRAL_PARSER_VERSION,
	MATERIAL_SPEND_PARSER_VERSION, Projection, StoredRecord,
};
use serde_json::{Map, Value};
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
			EXPANDED_PARSER_VERSION
				| MATERIAL_NEUTRAL_PARSER_VERSION
				| MATERIAL_SPEND_PARSER_VERSION
		) {
			return None;
		}
		if self.parser_version == MATERIAL_SPEND_PARSER_VERSION
			&& let Some(disposition) = self.apply_spend_event(event, v, stored)
		{
			return Some(disposition);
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
				|| (self.parser_version >= MATERIAL_NEUTRAL_PARSER_VERSION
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
		Some(self.apply_material_list(items, kind, add, v, stored))
	}

	/// Parser v5 only. Each kind's fields follow the EDCD journal documentation;
	/// commodities, credits, bonds and bounties never change a material count.
	fn apply_spend_event(
		&mut self,
		event: &str,
		v: &Value,
		stored: &StoredRecord,
	) -> Option<&'static str> {
		match event {
			// One material per event: `Material` and `Quantity`, without a
			// category. The other documented types name no material; an
			// unknown type is not assumed to be neutral.
			"EngineerContribution" => {
				let kind = v.get("Type").and_then(Value::as_str);
				if kind.is_some_and(|kind| {
					NON_MATERIAL_CONTRIBUTIONS
						.iter()
						.any(|known| known.eq_ignore_ascii_case(kind))
				}) {
					return Some("ignored_known_event");
				}
				if !kind.is_some_and(|kind| kind.eq_ignore_ascii_case("Materials")) {
					self.invalidate_inventory("INVALID_MATERIAL_TRANSACTION");
					return Some("invalid_inventory_transaction");
				}
				let item = single_item(v, "Material", "Quantity");
				Some(self.apply_material_list(
					&[item],
					InventoryEventKind::EngineerContribution,
					false,
					v,
					stored,
				))
			}
			// One material per event: `Name`, `Category` and `Count`.
			"ScientificResearch" => {
				let item = single_item(v, "Name", "Count");
				Some(self.apply_material_list(
					&[item],
					InventoryEventKind::ScientificResearch,
					false,
					v,
					stored,
				))
			}
			// `Materials` lists what the unlock took; `Commodities` is cargo.
			"TechnologyBroker" => {
				let Some(items) = v.get("Materials").and_then(Value::as_array) else {
					self.invalidate_inventory("INVALID_MATERIAL_TRANSACTION");
					return Some("invalid_inventory_transaction");
				};
				Some(self.apply_material_list(
					items,
					InventoryEventKind::TechnologyBroker,
					false,
					v,
					stored,
				))
			}
			// The documented categories include Raw, Manufactured and Encoded
			// besides the Odyssey ones, so only a purchase whose every item has
			// an Odyssey category is neutral.
			"BuyMicroResources" => {
				let items = match v.get("MicroResources") {
					Some(list) => list.as_array().map(Vec::as_slice),
					None => Some(std::slice::from_ref(v)),
				};
				let neutral = items.is_some_and(|items| {
					!items.is_empty()
						&& items.iter().all(|item| {
							item.get("Category")
								.and_then(Value::as_str)
								.is_some_and(|category| {
									MICRORESOURCE_CATEGORIES
										.iter()
										.any(|known| known.eq_ignore_ascii_case(category))
								})
						})
				});
				if neutral {
					Some("ignored_known_event")
				} else {
					self.invalidate_inventory("UNRESOLVED_MICRORESOURCE_CATEGORY");
					Some("invalid_inventory_transaction")
				}
			}
			_ if V5_ADDITIONAL_MATERIAL_NEUTRAL_EVENTS
				.binary_search(&event)
				.is_ok() =>
			{
				Some("ignored_known_event")
			}
			_ => None,
		}
	}

	/// Validates the whole list before applying any part of it.
	fn apply_material_list(
		&mut self,
		items: &[Value],
		kind: InventoryEventKind,
		add: bool,
		v: &Value,
		stored: &StoredRecord,
	) -> &'static str {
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
				return "invalid_inventory_transaction";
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
		if add {
			"inventory_reward"
		} else {
			"inventory_consumption"
		}
	}
}

/// Rebuilds one `{Name, Category, Count}` item from an event that reports a
/// single material in top-level fields. Absent fields stay absent, so the
/// shared validation rejects them.
fn single_item(v: &Value, name: &str, count: &str) -> Value {
	let mut item = Map::new();
	for (from, to) in [(name, "Name"), ("Category", "Category"), (count, "Count")] {
		if let Some(value) = v.get(from) {
			item.insert(to.into(), value.clone());
		}
	}
	Value::Object(item)
}

/// `EngineerContribution` types that the EDCD documentation lists besides
/// `Materials`.
const NON_MATERIAL_CONTRIBUTIONS: &[&str] = &["Bond", "Bounty", "Commodity", "Credits"];

/// Odyssey microresource categories that `BuyMicroResources` documents
/// besides Raw, Manufactured and Encoded.
const MICRORESOURCE_CATEGORIES: &[&str] = &["Component", "Consumable", "Data", "Item"];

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

/// Parser v5 additions beside the events that `apply_spend_event` reads.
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
