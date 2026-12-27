//! What each event says about the cargo aboard.
use super::hold::{Origin, Stack};
use crate::construction::commodity_key;
use crate::fields::{credits, label};
use serde_json::Value;
use std::collections::BTreeMap;

/// Cargo that came aboard.
#[derive(Debug)]
pub(super) struct Added {
	pub(super) commodity: String,
	pub(super) name: Option<String>,
	pub(super) stack: Stack,
	/// `None` when the event doesn't say how many units.
	pub(super) units: Option<u64>,
	/// The credits paid, or where units without a price came from.
	pub(super) cost: Result<u64, Origin>,
}

/// Cargo that left the hold.
#[derive(Debug)]
pub(super) struct Taken {
	pub(super) commodity: String,
	/// It came from one of these.
	pub(super) stacks: &'static [Stack],
	pub(super) units: u64,
	/// What a sale says that the units cost on average.
	pub(super) average_price: Option<u64>,
}

#[derive(Debug)]
pub(super) enum Change {
	Add(Added),
	Take(Taken),
	/// The mission may have brought its cargo aboard. The journal doesn't say.
	MayAdd {
		commodity: String,
		name: Option<String>,
	},
	/// An unknown part of this commodity may have left the hold.
	MayTake(String),
	/// This mission moves its cargo through a depot.
	Depot(u64),
	/// The mission took this, unless a depot did before.
	HandIn(u64, Taken),
}

/// What one event changed, and whether all of it could be used.
#[derive(Debug)]
pub(super) struct Changes {
	pub(super) made: Vec<Change>,
	pub(super) whole: bool,
}

/// One commodity in a list of the hold.
#[derive(Debug)]
pub(super) struct Listed {
	pub(super) name: Option<String>,
	pub(super) units: u64,
}

/// What `Cargo` says about the hold of the ship.
#[derive(Debug)]
pub(super) enum Statement {
	Nothing,
	Count(u64),
	List {
		/// With limpets.
		units: u64,
		listed: BTreeMap<(String, Stack), Listed>,
	},
}

/// Without an event field that tells the two apart.
const NOT_MISSION: &[Stack] = &[Stack::Legal, Stack::Stolen];
const MISSION: &[Stack] = &[Stack::Mission];
/// The own cargo of the commander can serve a mission too.
const FOR_MISSION: &[Stack] = &[Stack::Legal, Stack::Mission];
/// Mission cargo becomes stolen when the mission ends without it.
const STOLEN: &[Stack] = &[Stack::Stolen, Stack::Mission];

/// Missions with a commodity that never put it aboard when they are accepted.
/// A wing mission gives it out at a depot.
const BRING_NOTHING: [&str; 7] = [
	"mission_altruism",
	"mission_collect",
	"mission_deliverywing",
	"mission_mining",
	"mission_piracy",
	"mission_rescue",
	"mission_salvage",
];

/// The changes of one event, and `None` for a kind that says nothing about
/// cargo. `Cargo` itself is a [`Statement`].
pub(super) fn changes(kind: &str, event: &Value) -> Option<Changes> {
	let made = match kind {
		"MarketBuy" => return Some(bought(event)),
		"MarketSell" => sold(event),
		"CollectCargo" => collected(event),
		"MiningRefined" => commodity(event, "Type").map(|commodity| {
			vec![Change::Add(Added {
				commodity,
				name: label(event, "Type_Localised"),
				stack: Stack::Legal,
				units: Some(1),
				cost: Err(Origin::Mined),
			})]
		}),
		"EjectCargo" => taken(event, "Type", "Count", unmarked(event)),
		"SearchAndRescue" => taken(event, "Name", "Count", NOT_MISSION),
		"PowerplayCollect" => added(event, "Type", Stack::Legal, Origin::Powerplay),
		"PowerplayDeliver" => taken(event, "Type", "Count", NOT_MISSION),
		"CargoTransfer" => transferred(event),
		"CargoDepot" => at_depot(event),
		"MissionAccepted" => Some(accepted(event)),
		"MissionCompleted" => completed(event),
		"ColonisationContribution" => each(&event["Contributions"], |row| {
			taken(row, "Name", "Amount", NOT_MISSION)
		}),
		"TechnologyBroker" if !event["Commodities"].is_null() => {
			each(&event["Commodities"], |row| {
				taken(row, "Name", "Count", NOT_MISSION)
			})
		}
		"EngineerContribution" if !event["Commodity"].is_null() => {
			taken(event, "Commodity", "Quantity", NOT_MISSION)
		}
		// The owner can also donate from the carrier's own hold.
		"CarrierDepositFuel" => Some(vec![Change::MayTake("tritium".to_owned())]),
		_ => return None,
	};
	let whole = made.is_some();
	Some(Changes {
		made: made
			.unwrap_or_default()
			.into_iter()
			.filter(is_cargo)
			.collect(),
		whole,
	})
}

/// Limpets are in the hold too. They are ammunition here, never a trade.
fn is_cargo(change: &Change) -> bool {
	let commodity = match change {
		Change::Add(added) => &added.commodity,
		Change::Take(taken) | Change::HandIn(_, taken) => &taken.commodity,
		Change::MayAdd { commodity, .. } | Change::MayTake(commodity) => commodity,
		Change::Depot(_) => return true,
	};
	!is_limpet(commodity)
}

fn is_limpet(commodity: &str) -> bool {
	commodity == "drones"
}

pub(super) fn commodity(event: &Value, key: &str) -> Option<String> {
	label(event, key)
		.map(|name| commodity_key(&name))
		.filter(|key| !key.is_empty())
}

pub(super) fn count(value: &Value) -> Option<u64> {
	credits(value).filter(|count| *count > 0)
}

/// Goes through a list. `None` when it is none, or one row can't be used.
fn each(rows: &Value, read: impl Fn(&Value) -> Option<Vec<Change>>) -> Option<Vec<Change>> {
	let rows: Option<Vec<_>> = rows.as_array()?.iter().map(read).collect();
	Some(rows?.into_iter().flatten().collect())
}

fn unmarked(event: &Value) -> &'static [Stack] {
	if event["MissionID"].is_null() {
		NOT_MISSION
	} else {
		MISSION
	}
}

fn taken(event: &Value, name: &str, units: &str, stacks: &'static [Stack]) -> Option<Vec<Change>> {
	Some(vec![Change::Take(Taken {
		commodity: commodity(event, name)?,
		stacks,
		units: count(&event[units])?,
		average_price: None,
	})])
}

fn added(event: &Value, name: &str, stack: Stack, origin: Origin) -> Option<Vec<Change>> {
	Some(vec![Change::Add(Added {
		commodity: commodity(event, name)?,
		name: label(event, &format!("{name}_Localised")),
		stack,
		units: Some(count(&event["Count"])?),
		cost: Err(origin),
	})])
}

/// Units without a usable price are aboard all the same.
fn bought(event: &Value) -> Changes {
	let paid = credits(&event["TotalCost"]);
	let units = count(&event["Count"]);
	let made: Vec<_> = commodity(event, "Type")
		.map(|commodity| {
			Change::Add(Added {
				commodity,
				name: label(event, "Type_Localised"),
				stack: Stack::Legal,
				units,
				cost: paid.ok_or(Origin::Unknown),
			})
		})
		.into_iter()
		.collect();
	Changes {
		whole: paid.is_some() && units.is_some() && !made.is_empty(),
		made: made.into_iter().filter(is_cargo).collect(),
	}
}

fn sold(event: &Value) -> Option<Vec<Change>> {
	let stolen = event["StolenGoods"].as_bool() == Some(true);
	Some(vec![Change::Take(Taken {
		commodity: commodity(event, "Type")?,
		stacks: if stolen { STOLEN } else { &[Stack::Legal] },
		units: count(&event["Count"])?,
		average_price: credits(&event["AvgPricePaid"]),
	})])
}

fn collected(event: &Value) -> Option<Vec<Change>> {
	let stack = match (&event["MissionID"], &event["Stolen"]) {
		(Value::Null, Value::Bool(true)) => Stack::Stolen,
		(Value::Null, Value::Bool(false) | Value::Null) => Stack::Legal,
		(Value::Null, _) => return None,
		_ => Stack::Mission,
	};
	Some(vec![Change::Add(Added {
		commodity: commodity(event, "Type")?,
		name: label(event, "Type_Localised"),
		stack,
		units: Some(1),
		cost: Err(Origin::Collected),
	})])
}

fn transferred(event: &Value) -> Option<Vec<Change>> {
	each(&event["Transfers"], |row| {
		match row["Direction"].as_str()?.to_ascii_lowercase().as_str() {
			"toship" => {
				let stack = if row["MissionID"].is_null() {
					Stack::Legal
				} else {
					Stack::Mission
				};
				added(row, "Type", stack, Origin::Transferred)
			}
			"tosrv" | "tocarrier" => taken(row, "Type", "Count", unmarked(row)),
			_ => None,
		}
	})
}

fn at_depot(event: &Value) -> Option<Vec<Change>> {
	let mut made = vec![Change::Depot(event["MissionID"].as_u64()?)];
	match event["UpdateType"].as_str()? {
		"Collect" => made.extend(added(event, "CargoType", Stack::Mission, Origin::Mission)?),
		"Deliver" => made.extend(taken(event, "CargoType", "Count", FOR_MISSION)?),
		// Another member of the wing moved cargo.
		_ => {}
	}
	Some(made)
}

fn accepted(event: &Value) -> Vec<Change> {
	let name = event["Name"].as_str().unwrap_or_default();
	let name = name.to_ascii_lowercase();
	if BRING_NOTHING.iter().any(|kind| name.starts_with(kind)) {
		return Vec::new();
	}
	commodity(event, "Commodity")
		.map(|commodity| Change::MayAdd {
			commodity,
			name: label(event, "Commodity_Localised"),
		})
		.into_iter()
		.collect()
}

fn completed(event: &Value) -> Option<Vec<Change>> {
	let mut made = Vec::new();
	if !event["Commodity"].is_null() {
		made.push(Change::HandIn(
			event["MissionID"].as_u64()?,
			Taken {
				commodity: commodity(event, "Commodity")?,
				stacks: FOR_MISSION,
				units: count(&event["Count"])?,
				average_price: None,
			},
		));
	}
	if !event["CommodityReward"].is_null() {
		made.extend(each(&event["CommodityReward"], |row| {
			added(row, "Name", Stack::Legal, Origin::Mission)
		})?);
	}
	Some(made)
}

/// `None` when the statement can't be used.
pub(super) fn statement(event: &Value) -> Option<Statement> {
	match event["Vessel"].as_str() {
		Some("Ship") => {}
		Some(_) => return Some(Statement::Nothing),
		None if event["Vessel"].is_null() => {}
		None => return None,
	}
	let stated = match &event["Count"] {
		Value::Null => None,
		units => Some(credits(units)?),
	};
	let rows = match &event["Inventory"] {
		Value::Null => return Some(stated.map_or(Statement::Nothing, Statement::Count)),
		rows => rows.as_array()?,
	};
	let mut listed: BTreeMap<(String, Stack), Listed> = BTreeMap::new();
	let mut sum = 0_u64;
	for row in rows {
		let commodity = commodity(row, "Name")?;
		let units = count(&row["Count"])?;
		sum = sum.checked_add(units)?;
		if is_limpet(&commodity) {
			continue;
		}
		let stolen = match &row["Stolen"] {
			Value::Null | Value::Bool(false) => 0,
			Value::Bool(true) => units,
			stolen => credits(stolen).filter(|stolen| *stolen <= units)?,
		};
		let parts = if row["MissionID"].is_null() {
			[(Stack::Legal, units - stolen), (Stack::Stolen, stolen)]
		} else {
			[(Stack::Mission, units), (Stack::Stolen, 0)]
		};
		for (stack, units) in parts.into_iter().filter(|(_, units)| *units > 0) {
			let entry = listed
				.entry((commodity.clone(), stack))
				.or_insert_with(|| Listed {
					name: label(row, "Name_Localised"),
					units: 0,
				});
			entry.units = entry.units.checked_add(units)?;
		}
	}
	if stated.is_some_and(|stated| stated != sum) {
		return None;
	}
	Some(Statement::List { units: sum, listed })
}
