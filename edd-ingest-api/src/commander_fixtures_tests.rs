//! The dashboard's commander fixtures: what the reads answer for three synthetic
//! journals. The dashboard's type check then compares its types with real answers.
use crate::plotted_routes;
use crate::read_models::{Position, PrivateState};
use crate::tests::rec;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use edd_commander_state::{Commander, Journal};
use edd_domain::query::{
	FactionReputationQuery, MissionsQuery, MissionsView, OwnedShipsQuery, OwnedShipsView,
	UnsoldDataQuery, WealthQuery,
};
use edd_journal_archive::StoredRecord;
use edd_journal_protocol::route_history::{RouteBaselines, RouteSnapshotHistory};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::fmt::Write as _;

const FILE: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../apps/edd-ui/test/commander-fixtures.ts"
);
const HEAD: &str = "\
// Written by `EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib commander_fixtures`
// from the synthetic journals in edd-ingest-api/src/commander_fixtures_tests.rs.
import type { CommanderReads } from \"../src/next/commander-api\";
";

/// The start of the synthetic session. Each event is one minute later.
fn start() -> DateTime<Utc> {
	"2026-01-02T08:00:00Z".parse().unwrap()
}

/// The clock of every read.
fn now() -> DateTime<Utc> {
	"2026-01-02T12:00:00Z".parse().unwrap()
}

/// `null` stands for a line that is not JSON.
fn journal(events: Vec<Value>) -> Journal {
	let mut journal = Journal::new(edd_commander_state::MATERIAL_SPEND_PARSER_VERSION);
	for (mut event, sequence) in events.into_iter().zip(1_u32..) {
		let at = start() + TimeDelta::minutes(sequence.into());
		let line = if event.is_null() {
			"{\"event\":".to_owned()
		} else {
			event["timestamp"] = json!(at.to_rfc3339_opts(SecondsFormat::Secs, true));
			event.to_string()
		};
		journal
			.read(&StoredRecord {
				record: rec(sequence.into(), &line),
				received_at_unix: (at.timestamp() + 5).try_into().unwrap(),
			})
			.unwrap();
	}
	journal
}

fn ships(commander: &Commander, view: OwnedShipsView, position: Position) -> Value {
	let query = OwnedShipsQuery {
		view,
		limit: Some(OwnedShipsQuery::MAX_ROWS),
		..Default::default()
	};
	crate::owned_ships::view(commander.ships(), &query, position).unwrap()
}

fn missions(commander: &Commander, view: MissionsView, position: Position) -> Value {
	let query = MissionsQuery {
		view,
		..Default::default()
	};
	crate::missions::view(commander.missions(), &query, now(), position).unwrap()
}

/// The files that the game keeps beside the journal.
#[derive(Default)]
struct Holds {
	cargo: Option<Value>,
	locker: Option<Value>,
	routes: RouteSnapshotHistory,
	baselines: RouteBaselines,
}

/// Every read of the page, by its name in `commanderPaths`.
fn reads(journal: &Journal, holds: &Holds) -> Map<String, Value> {
	let commander = journal.commander();
	let through = journal.processed_through();
	let at = Position::at(through, through, false);
	let state = PrivateState {
		progress: journal.progress(),
		situation: commander.situation(),
		received_through: through,
		transport_gap: false,
		now: now().timestamp().try_into().unwrap(),
		freshness: None,
	};
	let unsold =
		crate::unsold_data::view(commander.unsold_data(), &UnsoldDataQuery::default(), at).unwrap();
	let wealth = WealthQuery {
		limit: Some(WealthQuery::MAX_ROWS),
		..Default::default()
	};
	let factions = FactionReputationQuery {
		limit: Some(FactionReputationQuery::MAX_ROWS),
		..Default::default()
	};
	let (cargo, ship_locker) =
		crate::companion::hold_views(holds.cargo.as_ref(), holds.locker.as_ref());
	let route_check = plotted_routes::reconnaissance::view(
		commander.routes(),
		&holds.routes,
		&plotted_routes::reconnaissance::Evidence::Stored(holds.baselines.clone()),
		&plotted_routes::reconnaissance::Query::default(),
		at,
	);
	let reads = json!({
		"profile": crate::commander_profile::view(commander.profile(), at),
		"wealth": crate::wealth::view(commander.profile(), &wealth, at).unwrap(),
		"ranks": crate::ranks::view(commander.ranks(), at),
		"factions": crate::faction_reputation::view(commander.faction_reputation(), &factions, at).unwrap(),
		"engineers": crate::engineers::view(commander.engineers(), at),
		"cargo": cargo,
		"shipLocker": ship_locker,
		"ships": ships(commander, OwnedShipsView::Ships, at),
		"fittedModules": ships(commander, OwnedShipsView::Modules, at),
		"storedModules": ships(commander, OwnedShipsView::StoredModules, at),
		"openMissions": missions(commander, MissionsView::Open, at),
		"endedMissions": missions(commander, MissionsView::Ended, at),
		"communityGoals": crate::community_goals::view(commander.community_goals(), now(), at),
		"powerplay": crate::powerplay::view(commander.powerplay(), at),
		"survey": crate::system_survey::view(commander.body_scans(), at),
		"context": crate::private_views::context(&state),
		"inventory": crate::inventory_view::read(&state),
		"opportunities": crate::application::opportunities_view(&state),
		"bodyContext": crate::private_views::body_context(&state),
		"unsold": crate::unsold_data::without_page(unsold),
		"routes": plotted_routes::view(commander.routes(), &holds.routes, None, at),
		"routeCheck": route_check.unwrap(),
	});
	let Value::Object(reads) = reads else {
		unreachable!("an object above");
	};
	reads
}

/// An event at the station where the rich commander starts.
fn at_home(mut event: Value) -> Value {
	event["StarSystem"] = json!("Example Prime");
	event["SystemAddress"] = json!(1001);
	event["StationName"] = json!("Sample Port");
	event["MarketID"] = json!(5001);
	event
}

/// A commander with something in every read.
fn rich() -> Vec<Value> {
	[last_session(), game_start(), at_the_station(), exploring()].concat()
}

/// An earlier game start, for the history of the balance.
fn last_session() -> Vec<Value> {
	vec![
		json!({"event":"LoadGame", "Commander":"Example Pilot", "FID":"F0000000", "Credits":101_000_000, "Loan":0, "GameMode":"Open"}),
		json!({"event":"Statistics", "Bank_Account":{"Current_Wealth":930_000_000}}),
	]
}

fn rich_holds() -> Holds {
	let (routes, baselines) = plots();
	Holds {
		routes,
		baselines,
		cargo: Some(
			json!({"timestamp":"2026-01-02T08:30:00Z", "event":"Cargo", "Vessel":"Ship", "Count":21, "Inventory":[
			{"Name":"beer", "Count":16, "Stolen":0, "MissionID":9002},
			{"Name":"gold", "Count":5, "Stolen":2}]}),
		),
		locker: Some(
			json!({"timestamp":"2026-01-02T08:01:00Z", "event":"ShipLocker",
			"Items":[{"Name":"largecapacitypowerregulator", "Name_Localised":"Power Regulator", "OwnerID":0, "Count":3}],
			"Components":[{"Name":"graphene", "OwnerID":0, "Count":11}],
			"Consumables":[{"Name":"healthpack", "Name_Localised":"Medkit", "OwnerID":0, "Count":40}],
			"Data":[]}),
		),
	}
}

/// Two plots from the same place. The second goes through a system of every kind,
/// and through one of them twice.
fn plots() -> (RouteSnapshotHistory, RouteBaselines) {
	let stop = |address: u64, name: &str, x: f64, class: &str| json!({"StarSystem": name, "SystemAddress": address, "StarPos": [x, -8.5, 41.75], "StarClass": class});
	let start = stop(1002, "Synthetic Verge", 25.0, "K");
	let named = stop(1003, "Sample Drift", 61.5, "M");
	let missing = stop(1004, "Example Hollow", 98.0, "F");
	let files = [
		(
			"2026-01-02T08:50:00Z",
			json!([start, stop(1009, "Trial Deep", 40.0, "G"), missing]),
		),
		(
			"2026-01-02T08:53:00Z",
			json!([
				start,
				named,
				missing,
				named,
				stop(1005, "Fixture Lantern", 121.25, "N"),
				stop(1006, "Specimen Gate", 150.0, "G"),
			]),
		),
	]
	.map(|(timestamp, route)| {
		let content = json!({"timestamp": timestamp, "event": "NavRoute", "Route": route});
		let at: DateTime<Utc> = timestamp.parse().unwrap();
		let at = u64::try_from(at.timestamp()).unwrap() + 2;
		let snapshot = plotted_routes::baselines::tests::snapshot(&content.to_string(), at);
		let id = format!("{timestamp}:{}", snapshot.sha256);
		(
			id,
			at,
			json!({"snapshot": snapshot, "received_at_unix": at}),
		)
	});
	let old = 1_749_000_000;
	let dated = |state: &str, total: i64, cataloged: i64| {
		json!({"check": 0, "known": {"stored_before_plot": true, "updated_at": old, "oldest_report_at": old,
			"state": state, "reported_total": total, "cataloged": cataloged, "lacking_detail": 0, "route_only": false}})
	};
	let unseen = |stored: bool| {
		json!({"check": 0, "known": {"stored_before_plot": stored, "updated_at": null, "oldest_report_at": null,
			"state": "undated", "reported_total": null, "cataloged": 0, "lacking_detail": 0, "route_only": true}})
	};
	let baseline = |(id, at, _): &(String, u64, Value), systems: Value| {
		json!({"route_id": id, "plotted_at": at - 2, "systems": systems,
			"checks": [{"at": at + 1, "dump_loaded_at": old, "merged_at": at}]})
	};
	let mut came_from_first = unseen(false);
	came_from_first["absent_at"] = json!(files[0].1 + 1);
	let baselines = json!({"routes": [
		baseline(&files[0], json!({"1002": dated("count_matches", 5, 5), "1004": {"check": 0}, "1009": {"check": 0}})),
		baseline(&files[1], json!({"1002": dated("count_matches", 5, 5), "1003": unseen(true), "1004": came_from_first,
			"1005": {"check": 0}, "1006": dated("missing_bodies", 12, 3)})),
	]});
	let observations: Vec<_> = files.into_iter().map(|(_, _, file)| file).collect();
	let history = json!({"truncated": false, "observations": observations});
	(
		serde_json::from_value(history).unwrap(),
		serde_json::from_value(baselines).unwrap(),
	)
}

/// What the game writes when it starts, and the lists at a station.
fn game_start() -> Vec<Value> {
	let modules = json!([
		{"Slot":"Armour", "Item":"python_armour_grade1", "On":true, "Priority":1, "Health":1.0},
		{"Slot":"Slot01_Size6", "Item":"int_cargorack_size5_class1", "On":true, "Priority":1, "Health":1.0, "Value":111_566},
		{"Slot":"TinyHardpoint1", "Item":"synthetic_unlisted_booster", "On":true, "Priority":0, "Health":1.0},
		{"Slot":"PowerPlant", "Item":"int_powerplant_size6_class5", "On":true, "Priority":1, "Health":1.0, "Value":13_000_000,
			"Engineering":{"Engineer":"Sample Engineer", "EngineerID":1, "BlueprintID":2, "BlueprintName":"PowerPlant_Boosted",
				"Level":3, "Quality":0.75, "ExperimentalEffect":"special_powerplant_highcharge", "ExperimentalEffect_Localised":"Monstered"}},
		{"Slot":"MainEngines", "Item":"int_engine_size6_class5", "On":true, "Priority":0, "Health":0.94, "Value":13_000_000},
		{"Slot":"MediumHardpoint1", "Item":"hpt_beamlaser_gimbal_medium", "On":false, "Priority":2, "Health":1.0, "AmmoInClip":1, "AmmoInHopper":0},
	]);
	vec![
		json!({"event":"Commander", "Name":"Example Pilot", "FID":"F0000000"}),
		json!({"event":"Materials",
			"Raw":[{"Name":"carbon","Count":300}, {"Name":"iron","Count":124}, {"Name":"polonium","Count":7}, {"Name":"zinc","Count":0}],
			"Manufactured":[{"Name":"fedcorecomposites","Name_Localised":"Core Dynamics Composites","Count":100},
				{"Name":"compactcomposites","Name_Localised":"Compact Composites","Count":41},
				{"Name":"guardian_powercell","Name_Localised":"Guardian Power Cell","Count":12},
				{"Name":"synthetic_new_part","Name_Localised":"Synthetic New Part","Count":3}],
			"Encoded":[{"Name":"dataminedwake","Name_Localised":"Datamined Wake Exceptions","Count":18},
				{"Name":"disruptedwakeechoes","Name_Localised":"Atypical Disrupted Wake Echoes","Count":250}]}),
		json!({"event":"Rank", "Combat":3, "Trade":8, "Explore":6, "Soldier":0, "Exobiologist":2, "Empire":4, "Federation":0, "CQC":0}),
		json!({"event":"Progress", "Combat":42, "Trade":100, "Explore":7, "Soldier":0, "Exobiologist":65, "Empire":12, "Federation":0, "CQC":0}),
		json!({"event":"Reputation", "Empire":38.5, "Federation":-12.25, "Independent":0.0, "Alliance":91.0}),
		json!({"event":"EngineerProgress", "Engineers":[
			{"Engineer":"Sample Engineer", "EngineerID":1, "Progress":"Unlocked", "Rank":4, "RankProgress":35},
			{"Engineer":"Trial Tuner", "EngineerID":2, "Progress":"Invited"},
			{"Engineer":"Distant Expert", "EngineerID":3, "Progress":"Known"}]}),
		json!({"event":"LoadGame", "Commander":"Example Pilot", "FID":"F0000000", "Ship":"python", "ShipID":7,
			"Credits":123_456_789, "Loan":0, "GameMode":"Open"}),
		json!({"event":"Statistics",
			"Bank_Account":{"Current_Wealth":987_654_321, "Spent_On_Ships":400_000_000, "Spent_On_Outfitting":210_000_000,
				"Spent_On_Insurance":9_500_000, "Insurance_Claims":6, "Owned_Ship_Count":3},
			"Combat":{"Bounties_Claimed":120, "Bounty_Hunting_Profit":14_000_000.5, "Combat_Bonds":35, "Combat_Bond_Profits":2_100_000,
				"Assassinations":8, "Assassination_Profits":5_000_000, "Highest_Single_Reward":900_000, "Skimmers_Killed":0},
			"Trading":{"Markets_Traded_With":75, "Market_Profits":310_000_000, "Resources_Traded":48_000, "Average_Profit":1_250_000.5,
				"Highest_Single_Transaction":21_000_000},
			"Mining":{"Mining_Profits":18_000_000, "Quantity_Mined":640, "Materials_Collected":5200},
			"Exploration":{"Systems_Visited":2100, "Exploration_Profits":95_000_000, "Planets_Scanned_To_Level_2":8000,
				"Planets_Scanned_To_Level_3":320, "Efficient_Scans":280, "Highest_Payout":2_400_000,
				"Total_Hyperspace_Distance":84_210, "Total_Hyperspace_Jumps":3150, "Greatest_Distance_From_Start":5120.75,
				"Time_Played":1_814_400, "Planet_Footfalls":61, "First_Footfalls":14},
			"Exobiology":{"Organic_Genus_Encountered":9, "Organic_Species_Encountered":22, "Organic_Variant_Encountered":31,
				"Organic_Data":60, "Organic_Data_Profits":150_000_000, "First_Logged":12, "First_Logged_Profits":88_000_000,
				"Organic_Systems":19, "Organic_Planets":27},
			"Smuggling":{"Black_Markets_Traded_With":4, "Black_Markets_Profits":800_000, "Resources_Smuggled":120},
			"Crime":{"Notoriety":0, "Bounties_Received":7, "Total_Bounties":41_000},
			"Passengers":{"Passengers_Missions_Accepted":52, "Passengers_Missions_Delivered":310},
			"Search_And_Rescue":{"SearchRescue_Traded":18, "SearchRescue_Profit":240_000, "SearchRescue_Count":9},
			"Crafting":{"Count_Of_Used_Engineers":6, "Recipes_Generated":480, "Recipes_Generated_Rank_5":150},
			"Material_Trader_Stats":{"Trades_Completed":33, "Materials_Traded":2700}}),
		at_home(
			json!({"event":"Location", "Docked":true, "Taxi":false, "Multicrew":false, "StarPos":[10.5, -4.25, 33.0],
				"Factions":[{"Name":"Example Cooperative", "MyReputation":74.25}, {"Name":"Synthetic Raiders", "MyReputation":-41.0},
					{"Name":"Fixture Travel", "MyReputation":0.0}]}),
		),
		json!({"event":"Powerplay", "Power":"Example Power", "Rank":14, "Merits":20_500, "TimePledged":3_456_000}),
		json!({"event":"Missions", "Active":[
			{"MissionID":9001, "Name":"Mission_Courier_name", "PassengerMission":false, "Expires":86_400}], "Failed":[], "Complete":[]}),
		json!({"event":"Loadout", "Ship":"python", "ShipID":7, "ShipName":"Fixture Runner", "ShipIdent":"EX-07P", "HullValue":55_000_000,
			"ModulesValue":70_000_000, "HullHealth":0.98, "UnladenMass":540.5, "CargoCapacity":192, "MaxJumpRange":24.75,
			"FuelCapacity":{"Main":32.0, "Reserve":0.83}, "Rebuy":6_250_000, "Modules":modules}),
		at_home(json!({"event":"StoredShips",
			"ShipsHere":[{"ShipID":8, "ShipType":"diamondbackxl", "ShipType_Localised":"Diamondback Explorer", "Name":"Long Sample",
				"Value":24_000_000, "Hot":false}],
			"ShipsRemote":[{"ShipID":9, "ShipType":"cobramkiii", "ShipType_Localised":"Cobra Mk III", "Name":" ", "StarSystem":"Fixture Reach",
				"ShipMarketID":5002, "TransferPrice":41_000, "TransferTime":1260, "Value":3_100_000, "Hot":true}]})),
		at_home(json!({"event":"StoredModules", "Items":[
			{"Name":"$int_hyperdrive_size5_class5_name;", "Name_Localised":"FSD", "StorageSlot":12, "StarSystem":"Example Prime", "MarketID":5001,
				"TransferCost":0, "TransferTime":0, "BuyPrice":5_100_000, "Hot":false,
				"EngineerModifications":"FSD_LongRange", "Level":5, "Quality":1.0},
			{"Name":"$int_cargorack_size4_class1_name;", "Name_Localised":"Cargo Rack", "StorageSlot":13, "StarSystem":"Fixture Reach",
				"MarketID":5002, "TransferCost":900, "TransferTime":1260, "BuyPrice":34_000, "Hot":false}]})),
		json!({"event":"CommunityGoal", "CurrentGoals":[
			{"CGID":801, "Title":"Example Haulage Appeal", "SystemName":"Example Prime", "MarketName":"Sample Port",
				"Expiry":"2026-01-08T06:00:00Z", "IsComplete":false, "CurrentTotal":1_250_000, "PlayerContribution":640,
				"NumContributors":2100, "TopRankSize":10, "PlayerInTopRank":false, "TierReached":"Tier 2", "PlayerPercentileBand":25,
				"Bonus":400_000, "TopTier":{"Name":"Tier 6", "Bonus":"A synthetic decal"}},
			{"CGID":802, "Title":"Example Defense Drive", "SystemName":"Fixture Reach", "MarketName":"Trial Dock",
				"Expiry":"2026-01-02T10:00:00Z", "IsComplete":true, "CurrentTotal":77_000, "PlayerContribution":0,
				"NumContributors":300, "PlayerPercentileBand":100}]}),
	]
}

/// Missions and rewards.
fn at_the_station() -> Vec<Value> {
	vec![
		json!({"event":"MissionAccepted", "MissionID":9002, "Name":"Mission_Delivery", "LocalisedName":"Deliver 40 units of Beer",
			"Faction":"Example Cooperative", "Commodity":"$Beer_Name;", "Commodity_Localised":"Beer", "Count":40,
			"DestinationSystem":"Fixture Reach", "DestinationStation":"Trial Dock", "Expiry":"2026-01-03T08:00:00Z", "Wing":false,
			"Influence":"++", "Reputation":"+", "Reward":310_000}),
		json!({"event":"MissionAccepted", "MissionID":9003, "Name":"Mission_Massacre", "LocalisedName":"Kill Synthetic Raiders",
			"Faction":"Example Cooperative", "TargetType":"$MissionUtil_FactionTag_Pirate;", "TargetType_Localised":"Pirates",
			"TargetFaction":"Synthetic Raiders", "KillCount":9, "Expiry":"2026-01-02T10:30:00Z", "Wing":true,
			"Influence":"+", "Reputation":"++", "Reward":2_400_000}),
		json!({"event":"MissionAccepted", "MissionID":9004, "Name":"Mission_Sightseeing", "LocalisedName":"Tour for sample visitors",
			"Faction":"Fixture Travel", "PassengerCount":4, "PassengerType":"Tourist", "PassengerVIPs":true, "PassengerWanted":false,
			"DestinationSystem":"Fixture Reach", "Expiry":"2026-01-06T08:00:00Z", "Reward":1_100_000}),
		json!({"event":"MissionCompleted", "MissionID":9004, "Name":"Mission_Sightseeing_name", "Faction":"Fixture Travel", "Reward":1_100_000}),
		json!({"event":"MissionAccepted", "MissionID":9005, "Name":"Mission_Rescue", "LocalisedName":"Rescue a sample crew",
			"Faction":"Fixture Travel", "Expiry":"2026-01-04T08:00:00Z", "Reward":500_000}),
		json!({"event":"MissionFailed", "MissionID":9005, "Name":"Mission_Rescue_name", "Fine":20_000}),
		json!({"event":"CargoDepot", "MissionID":9002, "UpdateType":"Collect", "CargoType":"Beer", "Count":16, "StartMarketID":0,
			"EndMarketID":5002, "ItemsCollected":16, "ItemsDelivered":0, "TotalItemsToDeliver":40, "Progress":0.0}),
		json!({"event":"CommunityGoalReward", "CGID":802, "Name":"Example Defense Drive", "System":"Fixture Reach", "Reward":150_000}),
		json!({"event":"PowerplayMerits", "Power":"Example Power", "MeritsGained":120, "TotalMerits":20_620}),
		json!({"event":"SellOrganicData", "MarketID":5001, "BioData":[
			{"Genus":"$Codex_Ent_Stratum_Genus_Name;", "Species":"$Codex_Ent_Stratum_02_Name;", "Species_Localised":"Stratum Paleas",
				"Variant":"$Codex_Ent_Stratum_02_K_Name;", "Value":1_362_000, "Bonus":0}]}),
	]
}

/// One jump, a partly surveyed system and two samples.
fn exploring() -> Vec<Value> {
	vec![
		json!({"event":"Undocked", "StationName":"Sample Port", "MarketID":5001, "Taxi":false, "Multicrew":false}),
		json!({"event":"FSDJump", "StarSystem":"Synthetic Verge", "SystemAddress":1002, "StarPos":[25.0, -8.5, 41.75], "Taxi":false,
			"Multicrew":false, "Population":0, "JumpDist":17.4, "FuelUsed":3.1, "FuelLevel":28.9}),
		json!({"event":"FSSDiscoveryScan", "SystemAddress":1002, "SystemName":"Synthetic Verge", "Progress":0.4, "BodyCount":5, "NonBodyCount":2}),
		json!({"event":"Scan", "ScanType":"AutoScan", "StarSystem":"Synthetic Verge", "SystemAddress":1002, "BodyName":"Synthetic Verge", "BodyID":0,
			"DistanceFromArrivalLS":0.0, "StarType":"K", "StellarMass":0.7, "WasDiscovered":true, "WasMapped":false}),
		json!({"event":"Scan", "ScanType":"Detailed", "StarSystem":"Synthetic Verge", "SystemAddress":1002, "BodyName":"Synthetic Verge 1", "BodyID":1,
			"DistanceFromArrivalLS":310.5, "PlanetClass":"High metal content body", "TerraformState":"", "MassEM":0.21,
			"AtmosphereType":"CarbonDioxide", "SurfaceTemperature":188.5, "Landable":true, "WasDiscovered":false, "WasMapped":false,
			"WasFootfalled":false}),
		json!({"event":"Scan", "ScanType":"Detailed", "StarSystem":"Synthetic Verge", "SystemAddress":1002, "BodyName":"Synthetic Verge 2", "BodyID":2,
			"DistanceFromArrivalLS":920.0, "PlanetClass":"Earthlike body", "TerraformState":"", "MassEM":0.88,
			"AtmosphereType":"EarthLike", "SurfaceTemperature":287.0, "Landable":false, "WasDiscovered":true, "WasMapped":false}),
		json!({"event":"FSSBodySignals", "SystemAddress":1002, "BodyName":"Synthetic Verge 3", "BodyID":3,
			"Signals":[{"Type":"$SAA_SignalType_Biological;", "Type_Localised":"Biological", "Count":3}]}),
		json!({"event":"Scan", "ScanType":"Detailed", "StarSystem":"Synthetic Verge", "SystemAddress":1002, "BodyName":"Synthetic Verge 3", "BodyID":3,
			"DistanceFromArrivalLS":1450.0, "PlanetClass":"Rocky body", "TerraformState":"", "MassEM":0.03,
			"AtmosphereType":"Ammonia", "SurfaceTemperature":171.0, "Landable":true, "WasDiscovered":false, "WasMapped":false,
			"WasFootfalled":false}),
		json!({"event":"SAAScanComplete", "SystemAddress":1002, "BodyName":"Synthetic Verge 1", "BodyID":1, "ProbesUsed":4, "EfficiencyTarget":6}),
		json!({"event":"SAASignalsFound", "SystemAddress":1002, "BodyName":"Synthetic Verge 1", "BodyID":1,
			"Signals":[{"Type":"$SAA_SignalType_Biological;", "Type_Localised":"Biological", "Count":2}],
			"Genuses":[{"Genus":"$Codex_Ent_Stratum_Genus_Name;", "Genus_Localised":"Stratum"}]}),
		json!({"event":"ApproachBody", "StarSystem":"Synthetic Verge", "SystemAddress":1002, "Body":"Synthetic Verge 1", "BodyID":1}),
		json!({"event":"ScanOrganic", "ScanType":"Analyse", "Genus":"$Codex_Ent_Stratum_Genus_Name;", "Genus_Localised":"Stratum",
			"Species":"$Codex_Ent_Stratum_02_Name;", "Species_Localised":"Stratum Paleas", "Variant":"$Codex_Ent_Stratum_02_K_Name;",
			"WasLogged":false, "SystemAddress":1002, "Body":1}),
		json!({"event":"ScanOrganic", "ScanType":"Analyse", "Genus":"$Codex_Ent_Bacterial_Genus_Name;", "Genus_Localised":"Bacterium",
			"Species":"$Codex_Ent_Bacterial_01_Name;", "Species_Localised":"Bacterium Aurasus", "Variant":"$Codex_Ent_Bacterial_01_K_Name;",
			"WasLogged":true, "SystemAddress":1002, "Body":1}),
	]
}

/// A commander whose journal leaves most things unsaid: no lifetime totals, no
/// loan, no progress, one incomplete material list and a line that was lost.
fn sparse() -> Vec<Value> {
	vec![
		json!({"event":"LoadGame", "Commander":"Sample Novice", "Credits":0, "GameMode":"Solo"}),
		json!({"event":"Rank", "Combat":0, "Explore":1}),
		json!({"event":"Location", "StarSystem":"Example Prime", "SystemAddress":1001, "StarPos":[10.5, -4.25, 33.0]}),
		json!({"event":"Loadout", "Ship":"sidewinder", "ShipID":1, "Modules":[]}),
		json!({"event":"MaterialCollected", "Category":"Raw", "Name":"iron", "Count":3}),
		json!({"event":"Missions", "Active":[{"MissionID":9101, "Name":"Mission_Courier_name", "Expires":0}], "Failed":[], "Complete":[]}),
		json!({"event":"CommunityGoalJoin", "CGID":801, "Name":"Example Haulage Appeal", "System":"Example Prime"}),
		json!({"event":"PowerplayJoin", "Power":"Example Power"}),
		Value::Null,
	]
}

fn constant(name: &str, reads: &Map<String, Value>) -> String {
	let mut text = Vec::new();
	let tabs = serde_json::ser::PrettyFormatter::with_indent(b"\t");
	reads
		.serialize(&mut serde_json::Serializer::with_formatter(&mut text, tabs))
		.unwrap();
	let text = String::from_utf8(text).unwrap();
	format!("\n{}{text};\n", opening(name))
}

fn opening(name: &str) -> String {
	format!("export const {name}: CommanderReads = ")
}

/// Set `EDDINGTON_WRITE_DOCS=1` to rewrite the file after a read or a journal
/// here has changed.
#[test]
fn the_dashboard_fixtures_are_what_the_reads_answer() {
	let commanders = [
		("richCommander", reads(&journal(rich()), &rich_holds())),
		(
			"sparseCommander",
			reads(&journal(sparse()), &Holds::default()),
		),
		(
			"emptyCommander",
			reads(&journal(Vec::new()), &Holds::default()),
		),
	];
	if std::env::var_os("EDDINGTON_WRITE_DOCS").is_some() {
		let mut file = HEAD.to_owned();
		for (name, reads) in &commanders {
			write!(file, "{}", constant(name, reads)).unwrap();
		}
		assert!(!file.contains("F0000000"));
		std::fs::write(FILE, file).unwrap();
	}
	let file = std::fs::read_to_string(FILE).unwrap();
	for (name, reads) in commanders {
		let (_, rest) = file.split_once(&opening(name)).expect(name);
		let (written, _) = rest.split_once("\n};\n").expect(name);
		// The order of the keys can depend on the features of the build.
		let written: Map<String, Value> = serde_json::from_str(&format!("{written}\n}}")).unwrap();
		for (read, answer) in reads {
			assert_eq!(
				written.get(&read),
				Some(&answer),
				"{name}.{read} has changed: run again with EDDINGTON_WRITE_DOCS=1"
			);
		}
	}
}
