//! Compares the journal event registry with the indexes in this crate and with
//! the published table, which also lists the EDDN schemas `edd-galaxy` projects.
use crate::journal_indexes::Indexes;
use edd_commander::StoredRecord;
use edd_commander::event_support::{Gap, JOURNAL_EVENTS, JournalEvent, Reader, Support};
use serde_json::{Value, json};
use std::fmt::Write as _;

const DOCUMENT: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../docs/JOURNAL-EVENT-SUPPORT.md"
);
const START: &str = "<!-- event table start -->\n";
const END: &str = "<!-- event table end -->\n";

fn payload(kind: &str) -> Value {
	let mut payload = json!({
		"event":kind, "timestamp":"2026-01-01T00:00:00Z",
		"StarSystem":"Synthetic", "SystemAddress":2, "StarPos":[0.0,0.0,0.0], "BodyID":5,
		"BodyName":"Synthetic 5", "ScanType":"Analyse", "Body":5, "Species":"$Synthetic_Name;",
		"Genus":"$Codex_Ent_Stratum_Genus_Name;",
		"ProbesUsed":1, "EfficiencyTarget":4, "BodyCount":3,
		"Systems":["Synthetic"], "Discovered":[{"SystemName":"Synthetic","NumBodies":1}],
		"BioData":[{"Species":"$Synthetic_Name;","Value":1,"Bonus":0}],
		"ShipID":1, "Ship":"adder", "ShipType":"adder", "StoreShipID":1, "StoreOldShip":"adder",
		"SellShipID":1, "NewShipID":2, "ShipsHere":[], "ShipsRemote":[], "Items":[], "Modules":[],
		"Option":"rebuy", "Docked":true, "MarketID":77, "StationName":"Synthetic depot",
		"ConstructionProgress":0.5, "ConstructionComplete":false, "ConstructionFailed":false,
		"ResourcesRequired":[{"Name":"$steel_name;","RequiredAmount":10,"ProvidedAmount":5,"Payment":1}],
		"BrokerType":"guardian", "ItemsUnlocked":[{"Name":"Synthetic_Item"}],
		"CGID":9, "CurrentGoals":[], "Reward":1,
	});
	let pledge = json!({
		"Power":"Synthetic Power", "FromPower":"Synthetic Power", "ToPower":"Synthetic Rival",
		"Rank":2, "Merits":20, "TimePledged":60, "MeritsGained":5, "TotalMerits":25,
	});
	for (key, value) in pledge.as_object().unwrap() {
		payload[key] = value.clone();
	}
	payload["Count"] = json!(3);
	payload["NumBodies"] = json!(3);
	let mission = json!({
		"MissionID":1, "Active":[], "Complete":[], "Failed":[], "NewDestinationSystem":"Synthetic",
		"ItemsDelivered":1, "TotalItemsToDeliver":2,
	});
	for (key, value) in mission.as_object().unwrap() {
		payload[key] = value.clone();
	}
	payload
}

fn apply(indexes: &mut Indexes, kind: &str) {
	apply_value(indexes, &payload(kind));
}

fn apply_value(indexes: &mut Indexes, value: &Value) {
	let sequence = indexes.through() + 1;
	let stored: StoredRecord = serde_json::from_value(json!({"record":{
		"sequence":sequence, "file_id":"synthetic", "byte_offset":sequence * 100,
		"raw_line":format!("{value}\n"), "event_id":"0".repeat(64)},
		"received_at_unix":100 + sequence}))
	.unwrap();
	indexes.apply(Some(value), &stored).unwrap();
}

/// Docked at a construction depot that has already reported, with a ship, a
/// list of stored modules, an open mission, a broker unlock and an analysis on
/// another body, after a death that `Resurrect` can explain, with a rank, a
/// joined community goal and a Powerplay pledge.
fn docked_at_depot() -> Indexes {
	let mut indexes = Indexes::default();
	apply_value(&mut indexes, &json!({"event":"Rank","Combat":1}));
	apply_value(
		&mut indexes,
		&json!({"event":"Powerplay","Power":"Synthetic Power","Rank":1,"Merits":10,"TimePledged":1}),
	);
	apply_value(
		&mut indexes,
		&json!({"event":"CommunityGoal","CurrentGoals":[{"CGID":9,"PlayerContribution":0}]}),
	);
	let mut analysis = payload("ScanOrganic");
	analysis["Body"] = json!(6);
	apply_value(&mut indexes, &analysis);
	for kind in [
		"Docked",
		"ColonisationConstructionDepot",
		"Loadout",
		"StoredModules",
		"MissionAccepted",
		"TechnologyBroker",
		"Died",
	] {
		apply(&mut indexes, kind);
	}
	indexes
}

fn construction(indexes: &Indexes) -> Value {
	let query = serde_json::from_value(json!({})).unwrap();
	let mut value = indexes.construction.query(&query, 10, false).unwrap();
	value.as_object_mut().unwrap().remove("processed_through");
	value
}

fn body_scanned(indexes: &Indexes) -> bool {
	indexes.scan_evidence(&[(2, 5)], 10, false)["bodies"][0]["status"] == "scanned"
}

#[test]
fn index_readers_are_the_ones_whose_state_changes() {
	let before = construction(&docked_at_depot());
	assert_eq!(before["status"], "ok");
	let Indexes {
		unsold,
		ships,
		missions,
		ranks,
		goals,
		powerplay,
		brokers,
		organics,
		scans,
		..
	} = docked_at_depot();
	for event in JOURNAL_EVENTS {
		let mut indexes = docked_at_depot();
		apply(&mut indexes, event.kind);
		for (reader, changed) in [
			(Reader::Construction, construction(&indexes) != before),
			(Reader::BodyScans, body_scanned(&indexes)),
			(Reader::SystemSurvey, indexes.scans != scans),
			(Reader::UnsoldData, indexes.unsold != unsold),
			(Reader::OwnedShips, indexes.ships != ships),
			(Reader::Missions, indexes.missions != missions),
			(Reader::Ranks, indexes.ranks != ranks),
			(Reader::CommunityGoals, indexes.goals != goals),
			(Reader::Powerplay, indexes.powerplay != powerplay),
			(Reader::TechnologyBrokers, indexes.brokers != brokers),
			(Reader::AnalyzedOrganics, indexes.organics != organics),
			(Reader::Routes, indexes.routes.signals().next().is_some()),
		] {
			assert_eq!(
				event.readers.contains(&reader),
				changed,
				"{} {reader:?}",
				event.kind
			);
		}
	}
}

fn question(gap: &Gap) -> String {
	let mut text = gap.question.to_owned();
	for issue in gap.issues {
		write!(
			text,
			" [#{issue}](https://github.com/rye/edda/issues/{issue})"
		)
		.unwrap();
	}
	text
}

fn row(event: &JournalEvent) -> String {
	let labels = |labels: Vec<&str>| labels.join(", ");
	let cells = [
		format!("`{}`", event.kind),
		event.support.label().to_owned(),
		labels(event.readers.iter().map(|reader| reader.label()).collect()),
		labels(event.live.iter().map(|live| live.label()).collect()),
		edd_galaxy::projected_schemas(event.kind)
			.map(|schema| format!("`{schema}`"))
			.collect::<Vec<_>>()
			.join(", "),
		event
			.recognized_since
			.map_or_else(|| "none".to_owned(), |version| version.to_string()),
		match &event.support {
			Support::Modeled { unread: None } => String::new(),
			Support::Modeled { unread: Some(gap) } => format!("Not read yet: {}", question(gap)),
			Support::RawOnly(reason) => (*reason).to_owned(),
			Support::Unsupported(gap) => question(gap),
		},
	];
	let mut row = String::from("|");
	for cell in cells {
		row.push(' ');
		row.push_str(&cell);
		row.push_str(if cell.is_empty() { "|" } else { " |" });
	}
	row.push('\n');
	row
}

fn table() -> String {
	let mut table = String::from(
		"| Event | Status | Read by | Live use | EDDN | Parser | Reason or open question |\n\
		 | --- | --- | --- | --- | --- | --- | --- |\n",
	);
	table.extend(JOURNAL_EVENTS.iter().map(row));
	table
}

/// Set `EDDINGTON_WRITE_DOCS=1` to rewrite the table after a registry or EDDN change.
#[test]
fn published_table_matches_the_registry_and_the_eddn_projector() {
	let document = std::fs::read_to_string(DOCUMENT).unwrap();
	let (head, rest) = document.split_once(START).expect("table start marker");
	let (published, tail) = rest.split_once(END).expect("table end marker");
	let expected = table();
	if std::env::var_os("EDDINGTON_WRITE_DOCS").is_some_and(|value| value == "1") {
		std::fs::write(DOCUMENT, [head, START, &expected, END, tail].concat()).unwrap();
		return;
	}
	for (published, expected) in published.lines().zip(expected.lines()) {
		assert_eq!(published, expected);
	}
	assert!(
		published == expected,
		"the table and the registry differ in length"
	);
}
