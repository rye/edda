use super::*;
use crate::{
	IngestReport, compact_records, ingest_eddn, ingest_spansh_chunk, migrate_online, read_system,
};
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::Connection;

const OLD: &str = "2026-10-01T00:00:00Z";
const NOW: &str = "2026-10-02T00:00:00Z";
const NEW: &str = "2026-10-03T00:00:00Z";
const SITE: &str = "$MULTIPLAYER_SCENARIO14_TITLE;";

fn named(name: &str) -> Value {
	json!({"timestamp":NOW,"SignalName":name,"IsStation":true,"SignalType":"FleetCarrier"})
}

fn site() -> Value {
	json!({"timestamp":NOW,"SignalName":SITE,"SignalType":"ResourceExtraction"})
}

fn source(threat: u64) -> Value {
	json!({
		"timestamp":NOW,"SignalName":"$USS_Type_Salvage;","USSType":"$USS_Type_Salvage;",
		"SpawningState":"$FactionState_None;","SpawningFaction":"$faction_none;","ThreatLevel":threat
	})
}

/// Merge lists as consecutive observations of one system.
fn merged(observations: &[(&str, &Value)]) -> (Value, u64) {
	let (mut data, mut provenance, mut writes) = (json!({}), json!({}), 0);
	for (time, list) in observations {
		let patch = json!({"signals":list});
		let (changed, _) = crate::merge(
			"system",
			&mut data,
			&mut provenance,
			&patch,
			time,
			"evidence",
			"source",
		);
		writes += changed;
	}
	(data["signals"].take(), writes)
}

fn names(list: &Value) -> Vec<&str> {
	let entries = list.as_array().unwrap().iter();
	entries
		.map(|entry| entry["SignalName"].as_str().unwrap())
		.collect()
}

#[test]
fn lists_of_one_time_unite_in_every_order() {
	let lists = [
		json!([named("CARRIER A"), site(), site(), source(1)]),
		json!([source(2), named("CARRIER B"), named("CARRIER A")]),
		json!([site(), named("PORT C")]),
	];
	for order in [
		[0, 1, 2],
		[0, 2, 1],
		[1, 0, 2],
		[1, 2, 0],
		[2, 0, 1],
		[2, 1, 0],
	] {
		let mut arrivals: Vec<_> = order.iter().map(|&index| (NOW, &lists[index])).collect();
		let (list, writes) = merged(&arrivals);
		// Two sites in one list are two signals; the third list repeats one.
		assert_eq!(
			list,
			json!([
				site(),
				site(),
				source(1),
				source(2),
				named("CARRIER A"),
				named("CARRIER B"),
				named("PORT C")
			]),
			"{order:?}"
		);
		arrivals.extend(arrivals.clone());
		assert_eq!(merged(&arrivals), (list, writes), "repeats of {order:?}");
	}
}

#[test]
fn newer_list_replaces_and_older_list_is_dropped() {
	let (old, now, new) = (
		json!([named("OLD")]),
		json!([named("NOW")]),
		json!([named("NEW")]),
	);
	assert_eq!(merged(&[(NOW, &now), (NEW, &new)]).0, new);
	assert_eq!(merged(&[(NOW, &now), (OLD, &old)]), (now.clone(), 1));
	assert_eq!(
		merged(&[(OLD, &old), (NOW, &now), (NEW, &new), (NOW, &old)]).0,
		new
	);
	assert_eq!(merged(&[(NOW, &now), (NEW, &json!([]))]).0, json!([]));
	assert_eq!(merged(&[(NOW, &now), (NEW, &json!("none"))]).0, now);
}

#[test]
fn best_described_entry_of_a_signal_wins() {
	let bare = json!({"timestamp":NEW,"SignalName":"CARRIER A"});
	let early = named("CARRIER A");
	let mut late = early.clone();
	late["timestamp"] = json!("2026-10-02T00:00:01Z");
	let mut raw = late.clone();
	raw["event"] = json!("FSSSignalDiscovered");
	raw["TimeRemaining"] = json!(12.5);
	let lists = [json!([bare]), json!([early]), json!([raw])];
	for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]] {
		let arrivals = order.map(|index| (NOW, &lists[index]));
		assert_eq!(merged(&arrivals).0, json!([late]), "{order:?}");
	}
	// One list can repeat a carrier too, but there is only one of it.
	assert_eq!(merged(&[(NOW, &json!([early, late]))]).0, json!([late]));
}

#[test]
fn union_is_bounded_in_every_order() {
	let half = |start: usize| -> Value {
		(start..start + MAX_ENTRIES)
			.map(|number| named(&format!("CARRIER {number:05}")))
			.collect()
	};
	let mut first = half(0);
	let second = half(MAX_ENTRIES / 2);
	let sites: Value = (0..3).map(|_| site()).collect();
	first.as_array_mut().unwrap().extend([
		named(&"X".repeat(MAX_ENTRY_BYTES)),
		named("\0"),
		json!({"timestamp":NOW}),
		json!("text"),
	]);
	let lists = [first, second, sites];
	let mut results = Vec::new();
	for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]] {
		let arrivals = order.map(|index| (NOW, &lists[index]));
		let (list, writes) = merged(&arrivals);
		assert_eq!(merged(&[(NOW, &list), arrivals[0], arrivals[1]]).1, 1);
		results.push(list);
		assert!(writes <= 3);
	}
	let listed = names(&results[0]);
	assert_eq!(listed.len(), MAX_ENTRIES);
	assert_eq!(listed[..3], [SITE; 3]);
	assert_eq!(listed[3], "CARRIER 00000");
	assert_eq!(listed[MAX_ENTRIES - 1], "CARRIER 01996");
	assert!(results.windows(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn only_system_signal_lists_unite() {
	let first = json!({"signals":[{"Type":"Biological","Count":1}],"factions":[{"Name":"A"}]});
	let second = json!({"signals":[{"Type":"Geological","Count":2}],"factions":[{"Name":"B"}]});
	for (kind, field) in [("body", "signals"), ("system", "factions")] {
		let (mut data, mut provenance) = (json!({}), json!({}));
		for patch in [&first, &second] {
			crate::merge(
				kind,
				&mut data,
				&mut provenance,
				patch,
				NOW,
				"evidence",
				"source",
			);
		}
		let kept = &data[field];
		assert!(kept == &first[field] || kept == &second[field], "{kind}");
	}
}

fn message(time: &str, uploader: &str, signals: &[Value]) -> Value {
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/fsssignaldiscovered/1",
		"header":{"gameversion":"4.0","uploaderID":uploader},
		"message":{
			"event":"FSSSignalDiscovered","timestamp":time,"StarSystem":"Fixture",
			"SystemAddress":1,"StarPos":[1,2,3],"signals":signals
		}
	})
}

struct Fixture {
	pg: IsolatedPostgres,
	db: PgConnection,
}

impl Fixture {
	async fn start() -> Result<Self> {
		let pg = IsolatedPostgres::start().await?;
		let mut db = pg.create_database().await?.connect().await?;
		migrate_online(&mut db).await?;
		Ok(Self { pg, db })
	}

	async fn stop(mut self) -> Result<()> {
		self.db.close().await?;
		self.pg.stop().await?;
		Ok(())
	}

	async fn ingest(&mut self, message: &Value, source: &str) -> Result<IngestReport> {
		ingest_eddn(&mut self.db, message, source).await
	}

	/// The names a system read returns.
	async fn read(&mut self) -> Result<Vec<String>> {
		let system = read_system(&mut self.db, 1).await?.unwrap();
		Ok(names(&system["signals"])
			.into_iter()
			.map(str::to_owned)
			.collect())
	}

	/// Changes whenever the row is written, even with the same values.
	async fn version(&mut self) -> Result<String> {
		Ok(sqlx::query_scalar(
			"SELECT ctid::text||' '||xmin::text FROM edda_galaxy.entity WHERE kind='system' AND key='1'",
		)
		.fetch_one(&mut self.db)
		.await?)
	}

	/// Every receipt counts the entity rows whose provenance names it.
	async fn assert_references(&mut self) -> Result<()> {
		let wrong: i64 = sqlx::query_scalar(
			"SELECT count(*) FROM edda_galaxy.evidence e WHERE refs<>(
				SELECT count(DISTINCT r.key) FROM edda_galaxy.entity r,
					jsonb_array_elements(r.provenance->'v') stamp
				WHERE stamp->>1=e.hash)",
		)
		.fetch_one(&mut self.db)
		.await?;
		assert_eq!(wrong, 0);
		Ok(())
	}
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL signal list proof"]
async fn stored_union_survives_other_sources_and_maintenance() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let first = message(NOW, "one", &[named("CARRIER A"), named("CARRIER B")]);
	let second = message(
		NOW,
		"two",
		&[named("CARRIER B"), named("CARRIER C"), site()],
	);
	let part = message(NOW, "two", &[named("CARRIER C"), named("CARRIER A")]);
	let all = [SITE, "CARRIER A", "CARRIER B", "CARRIER C"];

	assert_eq!(fixture.ingest(&first, "eddn-live").await?.applied, 3);
	assert_eq!(fixture.ingest(&second, "archive").await?.applied, 1);
	assert_eq!(fixture.read().await?, all);
	fixture.assert_references().await?;

	// Neither a repeat nor a list that adds nothing writes the row.
	let version = fixture.version().await?;
	assert!(fixture.ingest(&first, "archive").await?.duplicate);
	assert!(fixture.ingest(&second, "eddn-live").await?.duplicate);
	assert_eq!(
		fixture.ingest(&part, "eddn-live").await?.reason,
		Some("unchanged")
	);
	assert_eq!(
		fixture
			.ingest(&message(OLD, "one", &[named("GONE")]), "archive")
			.await?
			.reason,
		Some("older_observation")
	);
	assert_eq!(fixture.version().await?, version);

	// A newer dump, repacking its record and a retained projection leave the
	// list alone.
	let dump = |id: u64, date: &str| json!({"id64":id,"name":format!("Fixture {id}"),"date":date,"coords":{"x":1,"y":2,"z":3}});
	// Ingestion repairs some fragmented chunks itself; leave more than it does.
	for id in [1, 3, 5, 7] {
		ingest_spansh_chunk(&mut fixture.db, &[dump(id, NEW), dump(id + 1, NEW)], "dump").await?;
	}
	let moved = [2, 4, 6, 8].map(|id| dump(id, "2026-10-04T00:00:00Z"));
	ingest_spansh_chunk(&mut fixture.db, &moved, "dump").await?;
	let compacted = compact_records(&mut fixture.db, 100, false).await?;
	assert_eq!(compacted["repacked"], 2);
	crate::backfill::prepare::<crate::backfill::Stations>(&mut fixture.db, None, false).await?;
	for shard in 0..16 {
		while crate::backfill::batch(
			&mut fixture.db,
			&crate::backfill::Stations,
			shard,
			crate::backfill::DEFAULT_BATCH_SIZE,
			None,
		)
		.await?
		.is_some()
		{}
	}
	assert_eq!(fixture.read().await?, all);
	fixture.assert_references().await?;

	// A newer list still replaces the union.
	fixture
		.ingest(&message(NEW, "one", &[named("CARRIER D")]), "eddn-live")
		.await?;
	assert_eq!(fixture.read().await?, ["CARRIER D"]);
	assert!(fixture.ingest(&second, "archive").await?.duplicate);
	assert_eq!(fixture.read().await?, ["CARRIER D"]);
	fixture.assert_references().await?;
	fixture.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL signal list repair proof"]
async fn repeated_messages_complete_a_list_that_lost_signals() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let messages = [
		message(NOW, "one", &[named("CARRIER B"), named("CARRIER A")]),
		message(NOW, "two", &[named("CARRIER C")]),
		message(NOW, "two", &[named("CARRIER D")]),
	];
	for message in &messages {
		fixture.ingest(message, "eddn-live").await?;
	}
	// Earlier builds kept one of the lists, in the order it was sent.
	let kept = &messages[0]["message"]["signals"];
	sqlx::query(
		"UPDATE edda_galaxy.entity SET data=jsonb_set(data,'{signals}',$1) WHERE kind='system'",
	)
	.bind(kept)
	.execute(&mut fixture.db)
	.await?;

	// The message whose list was kept adds nothing, so its repeat writes nothing.
	let version = fixture.version().await?;
	assert!(fixture.ingest(&messages[0], "archive").await?.duplicate);
	assert_eq!(fixture.version().await?, version);
	for message in &messages[1..] {
		let report = fixture.ingest(message, "archive").await?;
		assert_eq!((report.applied, report.duplicate), (1, false));
	}
	let all = ["CARRIER A", "CARRIER B", "CARRIER C", "CARRIER D"];
	assert_eq!(fixture.read().await?, all);
	fixture.assert_references().await?;

	// Once complete, every further repeat is an ordinary duplicate.
	let version = fixture.version().await?;
	for message in &messages {
		assert!(fixture.ingest(message, "archive").await?.duplicate);
	}
	assert_eq!(fixture.version().await?, version);
	fixture.stop().await
}

/// An unchanged row value is left in place when only its time is newer, but a
/// list that an earlier build stored as reported must still be rewritten.
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL fixture proof"]
async fn newer_equal_list_replaces_an_unnormalized_one() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let mut raw = named("CARRIER A");
	raw["TimeRemaining"] = json!(12.5);
	fixture
		.ingest(&message(OLD, "a", std::slice::from_ref(&raw)), "eddn")
		.await?;
	sqlx::query(
		"UPDATE edda_galaxy.entity SET data=jsonb_set(data,'{signals}',$1) WHERE kind='system'",
	)
	.bind(json!([raw]))
	.execute(&mut fixture.db)
	.await?;
	fixture.ingest(&message(NEW, "a", &[raw]), "eddn").await?;
	let system = read_system(&mut fixture.db, 1).await?.unwrap();
	assert_eq!(system["signals"], json!([named("CARRIER A")]));
	fixture.stop().await
}
