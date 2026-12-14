//! Plotted routes and docking messages against owned PostgreSQL databases.
use anyhow::{Context, Result};
use edda_galaxy::{expand_provenance, ingest_eddn, ingest_spansh_system, migrate, read_system};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

fn envelope(schema: &str, event: &str, time: &str, extra: &Value) -> Value {
	let mut message = json!({"event":event,"timestamp":time,"horizons":true,"odyssey":true});
	message
		.as_object_mut()
		.unwrap()
		.extend(extra.as_object().unwrap().clone());
	json!({
		"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}/1"),
		"header":{"gameversion":"4.0.0.0"},
		"message":message
	})
}
fn hop(name: &str, address: u64, coords: [f64; 3], class: &str) -> Value {
	json!({"StarSystem":name,"SystemAddress":address,"StarPos":coords,"StarClass":class})
}
fn route(time: &str, hops: &[Value]) -> Value {
	envelope("navroute", "NavRoute", time, &json!({"Route":hops}))
}
fn jump(time: &str, name: &str, coords: [f64; 3]) -> Value {
	envelope(
		"journal",
		"FSDJump",
		time,
		&json!({"StarSystem":name,"SystemAddress":7,"StarPos":coords,"Population":100}),
	)
}
fn granted(time: &str, name: &str, kind: &str) -> Value {
	envelope(
		"dockinggranted",
		"DockingGranted",
		time,
		&json!({"MarketID":42,"StationName":name,"StationType":kind,"LandingPad":7}),
	)
}
/// A commodity message with enough distinct commodities to leave the row's page.
fn commodity(time: &str, system: &str, station: &str, kind: &str) -> Value {
	let list: Vec<_> = (0..1500)
		.map(|n| json!({"name":format!("item{n:x}q{}", n * 7919),"buyPrice":n,"sellPrice":n * 31,"stock":n * 17,"demand":0}))
		.collect();
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/commodity/3",
		"header":{"gameversion":"4.0.0.0"},
		"message":{"systemName":system,"stationName":station,"stationType":kind,"marketId":42,
			"timestamp":time,"commodities":list}
	})
}
async fn entities(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT jsonb_build_array(world,kind,key,data,provenance)::text
		 FROM edda_galaxy.entity ORDER BY world,kind,key",
	)
	.fetch_all(db)
	.await?)
}
/// Physical row versions: any write, even of equal values, changes them.
async fn versions(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT concat_ws(' ',key,ctid,xmin) FROM edda_galaxy.entity
		 UNION ALL SELECT concat_ws(' ',hash,ctid,xmin) FROM edda_galaxy.evidence ORDER BY 1",
	)
	.fetch_all(db)
	.await?)
}
async fn row(db: &mut PgConnection, kind: &str, key: &str) -> Result<(Value, Value)> {
	let (data, provenance): (Value, Value) = sqlx::query_as(
		"SELECT data,provenance FROM edda_galaxy.entity WHERE world='live' AND kind=$1 AND key=$2",
	)
	.bind(kind)
	.bind(key)
	.fetch_one(db)
	.await?;
	let provenance = expand_provenance(&provenance, &data)?;
	Ok((data, provenance))
}

const DAY_1: &str = "2026-10-01T00:00:00Z";
const DAY_2: &str = "2026-10-02T00:00:00Z";
const DAY_3: &str = "2026-10-03T00:00:00Z";
const HOME: [f64; 3] = [1.5, -2.03125, 3.0];

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL route identity proof"]
async fn routes_identify_unseen_systems_once() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;

	let empty = ingest_eddn(&mut db, &route(DAY_1, &[]), "eddn").await?;
	assert!(empty.ignored);
	assert_eq!(versions(&mut db).await?, [""; 0]);

	let hops = [
		hop("Near", 7, HOME, "K"),
		hop("Far", u64::MAX, [-0.0, 2e1, 60_000.0], "N"),
	];
	let report = ingest_eddn(&mut db, &route(DAY_1, &hops), "eddn").await?;
	assert_eq!((report.classification, report.applied), ("applied", 6));
	let kinds: Vec<(String, i64)> =
		sqlx::query_as("SELECT kind,count(*) FROM edda_galaxy.entity GROUP BY kind")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(kinds, [("system".to_owned(), 2)]);
	let far = read_system(&mut db, u64::MAX).await?.context("far hop")?;
	assert_eq!(far["name"], "Far");
	assert_eq!(far["coords"]["z"].as_f64(), Some(60_000.0));
	assert_eq!(far["mainStarClass"], "N");
	let (_, provenance) = row(&mut db, "system", "7").await?;
	assert_eq!(provenance["name"][0], "2026-10-01T00:00:00.000000000Z");
	assert_eq!(provenance["name"][2], "route:eddn");
	let source: String = sqlx::query_scalar("SELECT source FROM edda_galaxy.evidence")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(source, "eddn");

	// Replays and later plots through the same systems leave every row alone.
	let before = versions(&mut db).await?;
	let reversed = [hops[1].clone(), hops[0].clone(), hops[0].clone()];
	for (time, hops) in [
		(DAY_1, &hops[..]),
		(DAY_3, &hops[..]),
		(DAY_2, &hops[..1]),
		(DAY_2, &reversed[..]),
	] {
		let report = ingest_eddn(&mut db, &route(time, hops), "eddn").await?;
		assert!(report.ignored && report.identity_conflicts.is_empty());
	}
	assert_eq!(versions(&mut db).await?, before);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL route precedence proof"]
async fn visits_and_dumps_beat_routes_in_every_order() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	for (route_time, visit_time, dump_time) in [
		(DAY_1, DAY_2, DAY_3),
		(DAY_3, DAY_2, DAY_1),
		(DAY_2, DAY_3, DAY_1),
	] {
		let plotted = route(route_time, &[hop("Home", 7, HOME, "K")]);
		let visit = jump(visit_time, "Home", HOME);
		for class in [Some("K1V"), None] {
			let mut dump = json!({
				"id64":7,"name":"Home","date":dump_time,
				"coords":{"x":HOME[0],"y":HOME[1],"z":HOME[2]},
				"bodies":[{"bodyId":0,"name":"Home","mainStar":true,"updateTime":dump_time}]
			});
			if let Some(class) = class {
				dump["bodies"][0]["spectralClass"] = json!(class);
			}
			let mut first = None;
			for order in [
				[0, 1, 2],
				[0, 2, 1],
				[1, 0, 2],
				[1, 2, 0],
				[2, 0, 1],
				[2, 1, 0],
			] {
				let mut tx = db.begin().await?;
				for step in order {
					match step {
						0 => ingest_eddn(&mut tx, &plotted, "eddn").await?,
						1 => ingest_eddn(&mut tx, &visit, "eddn").await?,
						_ => ingest_spansh_system(&mut tx, &dump, "dump").await?,
					};
				}
				let (data, provenance) = row(&mut tx, "system", "7").await?;
				assert_eq!(data["mainStarClass"], class.unwrap_or("K"), "{order:?}");
				for field in ["name", "coords"] {
					assert_ne!(provenance[field][2], "route:eddn", "{order:?} {field}");
				}
				let system = read_system(&mut tx, 7).await?.context("system")?;
				assert_eq!(system["mainStarClass"], class.unwrap_or("K"));
				let state = entities(&mut tx).await?;
				assert_eq!(first.get_or_insert(state.clone()), &state, "{order:?}");
				tx.rollback().await?;
			}
		}
	}
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL route conflict proof"]
async fn contradicting_hops_are_reported_and_not_applied() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	ingest_eddn(&mut db, &jump(DAY_1, "Home", HOME), "eddn").await?;
	let before = versions(&mut db).await?;
	let moved = hop("Home", 7, [1.5, -2.0, 3.0], "N");
	let renamed = hop("Other", 7, HOME, "N");
	for wrong in [&moved, &renamed] {
		let report =
			ingest_eddn(&mut db, &route(DAY_3, std::slice::from_ref(wrong)), "eddn").await?;
		assert_eq!(report.classification, "identity_conflict");
		assert_eq!(report.identity_conflicts, ["7"]);
		assert!(report.ignored);
	}
	assert_eq!(versions(&mut db).await?, before);

	// The other hops of the message still apply, and the first of two
	// contradicting hops for one unseen system is the one that counts.
	let hops = [
		moved,
		hop("New", 8, [0.0; 3], "M"),
		hop("New", 8, [5.0; 3], "G"),
	];
	let report = ingest_eddn(&mut db, &route(DAY_3, &hops), "eddn").await?;
	assert_eq!((report.classification, report.applied), ("applied", 3));
	assert_eq!(report.identity_conflicts, ["7", "8"]);
	let home = read_system(&mut db, 7).await?.context("home")?;
	assert_eq!(home["coords"], json!({"x":HOME[0],"y":HOME[1],"z":HOME[2]}));
	assert!(home.get("mainStarClass").is_none());
	assert_eq!(
		read_system(&mut db, 8).await?.context("new")?["mainStarClass"],
		"M"
	);

	// Values that only lost precision are the same place.
	let rounded = hop("HOME", 7, [1.5, -2.0313, 3.0], "K");
	let report = ingest_eddn(&mut db, &route(DAY_3, &[rounded]), "eddn").await?;
	assert_eq!((report.classification, report.applied), ("applied", 1));
	assert_eq!(
		read_system(&mut db, 7).await?.context("home")?["name"],
		"Home"
	);

	// A visit corrects a route that arrived first and discards its star class.
	let visit = envelope(
		"journal",
		"FSDJump",
		DAY_1,
		&json!({"StarSystem":"New","SystemAddress":8,"StarPos":[5.0,5.0,5.0]}),
	);
	ingest_eddn(&mut db, &visit, "eddn").await?;
	let (data, _) = row(&mut db, "system", "8").await?;
	assert_eq!(data, json!({"name":"New","coords":[5.0,5.0,5.0]}));
	let dangling: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.evidence WHERE refs<0")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(dangling, 0);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL docking projection proof"]
async fn docking_updates_only_the_identity_of_known_stations() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let report = ingest_eddn(&mut db, &granted(DAY_1, "Port", "Outpost"), "eddn").await?;
	assert_eq!(report.classification, "deferred_unlocated_or_ambiguous");
	assert!(report.ignored);
	assert_eq!(versions(&mut db).await?, [""; 0]);

	// Newest name and type win in either order, also against an older message
	// that repeats the stored values in between.
	let market = commodity(DAY_1, "Home", "Old name", "Outpost");
	let names = [
		granted(DAY_2, "New name", "Coriolis"),
		commodity(DAY_2, "Home", "Old name", "Outpost"),
		granted(DAY_3, "Old name", "Outpost"),
	];
	let mut first = None;
	for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]] {
		let mut tx = db.begin().await?;
		ingest_eddn(&mut tx, &market, "eddn").await?;
		for i in order {
			ingest_eddn(&mut tx, &names[i], "eddn").await?;
		}
		let (data, provenance) = row(&mut tx, "station", "42").await?;
		assert_eq!(
			(&data["name"], &data["type"]),
			(&json!("Old name"), &json!("Outpost"))
		);
		assert_eq!(data["padInferredFromType"], "medium");
		assert!(data.get("landingPads").is_none());
		assert_eq!(provenance["name"][0], "2026-10-03T00:00:00.000000000Z");
		assert_eq!(provenance["market"][0], "2026-10-02T00:00:00.000000000Z");
		let state = entities(&mut tx).await?;
		assert_eq!(first.get_or_insert(state.clone()), &state, "{order:?}");
		tx.rollback().await?;
	}

	let denied = envelope(
		"dockingdenied",
		"DockingDenied",
		DAY_3,
		&json!({"MarketID":42,"StationName":"ABC-123","StationType":"FleetCarrier","Reason":"TooLarge"}),
	);
	ingest_eddn(
		&mut db,
		&commodity(DAY_2, "Home", "ABC-123", "FleetCarrier"),
		"eddn",
	)
	.await?;
	let before = versions(&mut db).await?;
	let report = ingest_eddn(&mut db, &granted(DAY_1, "Older", "Outpost"), "eddn").await?;
	assert!(report.ignored, "older docking after a newer commodity");
	assert_eq!(versions(&mut db).await?, before);

	let toast =
		"SELECT pg_column_toast_chunk_id(data)::bigint FROM edda_galaxy.entity WHERE key='42'";
	let stored: Option<i64> = sqlx::query_scalar(toast).fetch_one(&mut db).await?;
	assert!(
		stored.is_some(),
		"fixture market must be stored out of line"
	);
	let (data, provenance) = row(&mut db, "station", "42").await?;
	let report = ingest_eddn(&mut db, &denied, "eddn").await?;
	assert_eq!(report.classification, "applied");
	let (after, refreshed) = row(&mut db, "station", "42").await?;
	assert_eq!(
		after, data,
		"no denial reason, pad or position is projected"
	);
	assert_eq!(refreshed["name"][0], "2026-10-03T00:00:00.000000000Z");
	for field in ["position", "market"] {
		assert_eq!(refreshed[field], provenance[field], "{field}");
	}
	let kept: Option<i64> = sqlx::query_scalar(toast).fetch_one(&mut db).await?;
	assert_eq!(kept, stored, "a newer stamp must not rewrite the market");
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

/// Held messages are projected long after newer data arrived, in any number of
/// runs.
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL held route and docking replay proof"]
async fn held_messages_replay_without_touching_newer_data() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let dump = json!({
		"id64":8,"name":"Dumped","date":DAY_3,"coords":{"x":4,"y":5,"z":6},
		"bodies":[{"bodyId":0,"name":"Dumped","mainStar":true,"spectralClass":"K1V","updateTime":DAY_3}]
	});
	ingest_spansh_system(&mut db, &dump, "dump").await?;
	ingest_eddn(&mut db, &jump(DAY_3, "Home", HOME), "eddn").await?;
	ingest_eddn(&mut db, &route(DAY_3, &[hop("Home", 7, HOME, "K")]), "eddn").await?;
	ingest_eddn(
		&mut db,
		&commodity(DAY_3, "Home", "Port", "Outpost"),
		"eddn",
	)
	.await?;
	let known = versions(&mut db).await?;
	let held = [
		route(
			DAY_1,
			&[
				hop("Home", 7, HOME, "K"),
				hop("Dumped", 8, [4.0, 5.0, 6.0], "M"),
			],
		),
		granted(DAY_1, "Old name", "Coriolis"),
		granted(DAY_2, "Port", "Outpost"),
	];
	let reasons = ["unchanged", "older_observation", "older_observation"];
	for (message, reason) in held.iter().zip(reasons).chain(held.iter().zip(reasons)) {
		let report = ingest_eddn(&mut db, message, "eddn").await?;
		assert_eq!(
			(report.classification, report.reason),
			("ignored", Some(reason))
		);
	}
	assert_eq!(
		versions(&mut db).await?,
		known,
		"neither a row nor an index entry is written"
	);

	let unseen = route(
		DAY_1,
		&[hop("Home", 7, HOME, "K"), hop("New", 9, HOME, "M")],
	);
	assert_eq!(ingest_eddn(&mut db, &unseen, "eddn").await?.applied, 3);
	let replayed = versions(&mut db).await?;
	assert!(known.iter().all(|row| replayed.contains(row)));
	assert!(ingest_eddn(&mut db, &unseen, "eddn").await?.ignored);
	assert_eq!(versions(&mut db).await?, replayed);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
