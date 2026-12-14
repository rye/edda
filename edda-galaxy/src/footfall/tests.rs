use super::*;
use crate::{ingest_eddn, migrate, migrate_online};
use anyhow::ensure;
use edda_test_support::IsolatedPostgres;
use serde_json::json;

const HIGH: u64 = u64::MAX;

/// Address, body, footfalled, time, discovered, mapped, arrival distance and x.
type Row = (
	String,
	String,
	bool,
	String,
	Option<bool>,
	Option<bool>,
	Option<f64>,
	Option<f64>,
);

fn ago(now: DateTime<Utc>, hours: i64) -> String {
	(now - TimeDelta::hours(hours)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn scan(address: u64, at: &str, footfalled: Option<bool>) -> Value {
	let mut scan = json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
		"header":{"gameversion":"4.5.0.0"},
		"message":{"event":"Scan","timestamp":at,"SystemAddress":address,
			"StarSystem":"Footfall fixture","StarPos":[1,2,3],"BodyID":7,
			"BodyName":"Footfall fixture 7","PlanetClass":"Icy body","Landable":true,
			"DistanceFromArrivalLS":120.5,"WasDiscovered":true,"WasMapped":false}
	});
	if let Some(footfalled) = footfalled {
		scan["message"]["WasFootfalled"] = json!(footfalled);
	}
	scan
}

fn with(mut envelope: Value, field: &str, value: Value) -> Value {
	envelope["message"][field] = value;
	envelope
}

async fn rows(db: &mut PgConnection) -> Result<Vec<Row>> {
	Ok(sqlx::query_as(
		"SELECT system_address,body_id::text,footfalled,
			to_char(observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),
			was_discovered,was_mapped,distance_to_arrival_ls,x
		 FROM edda_galaxy.body_footfall ORDER BY system_address,body_id",
	)
	.fetch_all(db)
	.await?)
}

fn unvisited(address: u64, at: &str) -> Row {
	(
		address.to_string(),
		"7".into(),
		false,
		at.into(),
		Some(true),
		Some(false),
		Some(120.5),
		Some(1.0),
	)
}

fn visited(address: u64, at: &str) -> Row {
	(
		address.to_string(),
		"7".into(),
		true,
		at.into(),
		None,
		None,
		None,
		None,
	)
}

async fn clear(db: &mut PgConnection) -> Result<()> {
	sqlx::query("TRUNCATE edda_galaxy.body_footfall")
		.execute(db)
		.await?;
	Ok(())
}

/// Deterministic shuffle, so a failure reproduces from its printed seed.
fn shuffle<T>(items: &mut [T], seed: &mut u64) {
	for i in (1..items.len()).rev() {
		*seed ^= *seed << 13;
		*seed ^= *seed >> 7;
		*seed ^= *seed << 17;
		let bound = u64::try_from(i + 1).expect("small fixture");
		items.swap(i, usize::try_from(*seed % bound).expect("small fixture"));
	}
}

#[test]
fn only_flagged_landable_planets_have_a_state() {
	let position = json!([1, 2, 3]);
	let message = |footfalled| scan(1, "2026-01-01T00:00:00Z", footfalled)["message"].clone();
	assert!(matches!(
		state(&message(Some(true)), &position),
		Some(State::Footfalled)
	));
	assert!(matches!(
		state(&message(Some(false)), &position),
		Some(State::NotReported { .. })
	));
	assert!(state(&message(None), &position).is_none());
	for (field, value) in [
		("WasFootfalled", json!("false")),
		("WasFootfalled", Value::Null),
		("Landable", json!(false)),
		("Landable", Value::Null),
		("PlanetClass", Value::Null),
	] {
		let mut message = message(Some(false));
		message[field] = value;
		assert!(state(&message, &position).is_none(), "{field}");
	}
	for position in [json!([1e200, 0, 1e200]), json!([0, -2e6, 0]), json!([0, 0])] {
		assert!(
			state(&message(Some(false)), &position).is_none(),
			"{position}"
		);
	}
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn footfall_is_sticky_and_otherwise_the_newest_scan_wins() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let now = Utc::now();
	let (old, mid, new) = (ago(now, 72), ago(now, 48), ago(now, 24));

	// Unknown, foreign and out-of-range reports leave no row.
	let refused = [
		scan(1, &new, None),
		with(scan(1, &new, Some(false)), "Landable", json!(false)),
		scan(1, &ago(now, -25), Some(false)),
		scan(1, &ago(now, 24 * 181), Some(false)),
		scan(1, &ago(now, 24 * 181), Some(true)),
	];
	for envelope in refused {
		ingest_eddn(&mut db, &envelope, "refused").await?;
	}
	let mut test_schema = scan(1, &new, Some(false));
	test_schema["$schemaRef"] = json!("https://eddn.edcd.io/schemas/journal/1/test");
	assert!(ingest_eddn(&mut db, &test_schema, "test").await?.ignored);
	for version in ["3.8.0.1", "", "CAPI-Legacy-market"] {
		let mut other_world = scan(1, &new, Some(false));
		other_world["header"]["gameversion"] = json!(version);
		ingest_eddn(&mut db, &other_world, "other world").await?;
	}
	assert_eq!(rows(&mut db).await?, []);

	// The newest report wins, and a duplicate entity receipt still projects.
	ingest_eddn(&mut db, &scan(HIGH, &mid, Some(false)), "live").await?;
	assert_eq!(rows(&mut db).await?, [unvisited(HIGH, &mid)]);
	ingest_eddn(&mut db, &scan(HIGH, &old, Some(false)), "late").await?;
	assert_eq!(rows(&mut db).await?, [unvisited(HIGH, &mid)]);
	clear(&mut db).await?;
	assert!(
		ingest_eddn(&mut db, &scan(HIGH, &mid, Some(false)), "replay")
			.await?
			.duplicate
	);
	assert_eq!(rows(&mut db).await?, [unvisited(HIGH, &mid)]);

	// An older footfall marks the row, and a newer `false` does not clear it.
	ingest_eddn(&mut db, &scan(HIGH, &old, Some(true)), "late footfall").await?;
	assert_eq!(rows(&mut db).await?, [visited(HIGH, &mid)]);
	ingest_eddn(&mut db, &scan(HIGH, &new, Some(false)), "live").await?;
	assert_eq!(rows(&mut db).await?, [visited(HIGH, &new)]);

	// A clock ahead of time, refused or within the tolerance, never blocks a
	// later footfall.
	for hours in [-25, -23] {
		ingest_eddn(&mut db, &scan(5, &ago(now, hours), Some(false)), "ahead").await?;
	}
	assert_eq!(rows(&mut db).await?.len(), 2);
	ingest_eddn(&mut db, &scan(5, &new, Some(true)), "live").await?;
	let ahead: bool = sqlx::query_scalar(
		"DELETE FROM edda_galaxy.body_footfall WHERE system_address='5' RETURNING footfalled",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(ahead);

	// Other evidence marks existing and new rows.
	ingest_eddn(&mut db, &scan(2, &new, Some(false)), "live").await?;
	mark_footfall(&mut db, 2, 7, old.parse()?).await?;
	mark_footfall(&mut db, 3, 7, mid.parse()?).await?;
	mark_footfall(&mut db, 4, 7, now + TimeDelta::hours(25)).await?;
	mark_footfall(&mut db, 4, 7, now - TimeDelta::days(181)).await?;
	ingest_eddn(&mut db, &scan(3, &new, Some(false)), "live").await?;
	assert_eq!(
		rows(&mut db).await?,
		[visited(HIGH, &new), visited(2, &new), visited(3, &new)]
	);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn every_arrival_order_gives_the_same_rows() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let now = Utc::now();
	let mut envelopes = Vec::new();
	// Body 1 is never footfalled, body 2 has one old footfall, and body 3 has
	// conflicting reports at one time.
	for hours in [90, 60, 30] {
		envelopes.push(scan(1, &ago(now, hours), Some(false)));
		envelopes.push(scan(2, &ago(now, hours), Some(hours == 90)));
	}
	let tie = ago(now, 30);
	envelopes.push(with(scan(1, &tie, Some(false)), "WasMapped", json!(true)));
	envelopes.push(with(
		scan(1, &tie, Some(false)),
		"DistanceFromArrivalLS",
		Value::Null,
	));
	envelopes.push(with(
		scan(1, &tie, Some(false)),
		"WasDiscovered",
		Value::Null,
	));
	envelopes.push(scan(3, &tie, Some(true)));
	envelopes.push(scan(3, &tie, Some(false)));

	let mut expected: Option<Vec<Row>> = None;
	let mut seed = 0x9E37_79B9_7F4A_7C15;
	for round in 0..60 {
		clear(&mut db).await?;
		shuffle(&mut envelopes, &mut seed);
		// Repeat a prefix, as an overlapping replay does.
		for envelope in envelopes.iter().chain(&envelopes[..round % 5]) {
			ingest_eddn(&mut db, envelope, "permutation").await?;
		}
		let actual = rows(&mut db).await?;
		if let Some(expected) = &expected {
			assert_eq!(&actual, expected, "round {round}: {envelopes:?}");
		} else {
			assert_eq!(actual.len(), 3);
			assert_eq!((actual[0].2, &actual[0].3), (false, &tie));
			assert_eq!(actual[1], visited(2, &tie));
			assert_eq!(actual[2], visited(3, &tie));
			expected = Some(actual);
		}
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn populated_systems_and_expired_rows_are_dropped() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let now = Utc::now();
	let jump = |address: u64, population: Value| {
		json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
			"header":{"gameversion":"4.5.0.0"},
			"message":{"event":"FSDJump","timestamp":ago(now, 50),"SystemAddress":address,
				"StarSystem":"Footfall fixture","StarPos":[1,2,3],"Population":population}
		})
	};
	let recent = ago(now, 1);
	ingest_eddn(&mut db, &jump(1, json!(25_000)), "populated").await?;
	ingest_eddn(&mut db, &jump(2, json!(0)), "empty").await?;
	for address in [1, 2, 3] {
		ingest_eddn(&mut db, &scan(address, &recent, Some(false)), "scan").await?;
	}
	mark_footfall(&mut db, 1, 8, now).await?;
	assert_eq!(
		rows(&mut db).await?,
		[unvisited(2, &recent), unvisited(3, &recent)]
	);
	// A row stored before the population was known goes with the next scan.
	ingest_eddn(&mut db, &jump(3, json!(1)), "populated later").await?;
	ingest_eddn(&mut db, &scan(3, &ago(now, 0), Some(false)), "scan").await?;
	assert_eq!(rows(&mut db).await?, [unvisited(2, &recent)]);

	// Each write removes a bounded number of the oldest expired rows.
	let expired = |count: i32| {
		format!(
			"INSERT INTO edda_galaxy.body_footfall
			 (x,y,z,observed_at,footfalled,system_address,body_id)
			 SELECT n,0,0,now()-interval '180 days'-n*interval '1 hour',false,'9',n
			 FROM generate_series(1,{count}) n"
		)
	};
	sqlx::raw_sql(&expired(10)).execute(&mut db).await?;
	let mut remaining = Vec::new();
	for hours in [5, 4, 3, 2] {
		ingest_eddn(&mut db, &scan(2, &ago(now, hours), Some(false)), "scan").await?;
		let oldest: (i64, Option<i64>) = sqlx::query_as(
			"SELECT count(*),max(body_id)::bigint FROM edda_galaxy.body_footfall
			 WHERE system_address='9'",
		)
		.fetch_one(&mut db)
		.await?;
		remaining.push(oldest);
	}
	assert_eq!(
		remaining,
		[(6, Some(6)), (2, Some(2)), (0, None), (0, None)]
	);
	assert_eq!(rows(&mut db).await?, [unvisited(2, &recent)]);

	// A row locked by another writer is left for a later write.
	sqlx::raw_sql(&expired(1)).execute(&mut db).await?;
	let mut other = database.connect().await?;
	let mut holder = sqlx::Connection::begin(&mut other).await?;
	sqlx::query("SELECT 1 FROM edda_galaxy.body_footfall WHERE system_address='9' FOR UPDATE")
		.execute(&mut *holder)
		.await?;
	ingest_eddn(&mut db, &scan(2, &ago(now, 6), Some(false)), "scan").await?;
	assert_eq!(rows(&mut db).await?.len(), 2);
	holder.rollback().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn searches_and_retention_use_their_indexes() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	// Loading the fixture can outlast the statement timeout on a busy machine.
	sqlx::query("SET statement_timeout='60s'")
		.execute(&mut db)
		.await?;
	// Scattered addresses fill the indexes as live traffic does.
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.body_footfall
		 (x,y,z,distance_to_arrival_ls,observed_at,footfalled,was_discovered,was_mapped,
		  system_address,body_id)
		 SELECT CASE WHEN f THEN NULL ELSE 40000*random() END,
			CASE WHEN f THEN NULL ELSE 2000*random() END,
			CASE WHEN f THEN NULL ELSE 60000*random() END,
			CASE WHEN f THEN NULL ELSE 1000*random() END,
			now()-(20000-n)*interval '1 second',f,
			CASE WHEN f THEN NULL ELSE true END,CASE WHEN f THEN NULL ELSE false END,
			(n*2654435761::bigint%99999999999999)::text,n%60
		 FROM (SELECT n,n%8=0 AS f FROM generate_series(1,20000) n) s",
	)
	.execute(&mut db)
	.await?;
	sqlx::query("VACUUM ANALYZE edda_galaxy.body_footfall")
		.execute(&mut db)
		.await?;
	for (query, index) in [
		(
			"EXPLAIN SELECT system_address,body_id FROM edda_galaxy.body_footfall
			 WHERE NOT footfalled AND point(x,z) <@ box(point(900,900),point(1100,1100))
				AND (x-1000)^2+y^2+(z-1000)^2 <= 100^2
			 ORDER BY (x-1000)^2+y^2+(z-1000)^2 LIMIT 20",
			"galaxy_body_footfall_xz",
		),
		(
			"EXPLAIN SELECT ctid FROM edda_galaxy.body_footfall
			 WHERE observed_at < now()-interval '180 days'
			 ORDER BY observed_at LIMIT 4 FOR UPDATE SKIP LOCKED",
			"galaxy_body_footfall_observed",
		),
	] {
		let plan: Vec<String> = sqlx::query_scalar(query).fetch_all(&mut db).await?;
		assert!(plan.join("\n").contains(index), "{plan:?}");
	}
	let (count, bytes, heap): (i64, i64, i64) = sqlx::query_as(
		"SELECT count(*),pg_total_relation_size('edda_galaxy.body_footfall'),
			pg_relation_size('edda_galaxy.body_footfall') FROM edda_galaxy.body_footfall",
	)
	.fetch_one(&mut db)
	.await?;
	println!(
		"rows={count} bytes_per_row={} heap_bytes_per_row={}",
		bytes / count,
		heap / count
	);
	// Guards the documented growth estimate.
	ensure!(bytes / count < 350, "{} bytes per row", bytes / count);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn projection_continues_without_the_table_and_upgrades() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	// An installation from before migration 0065.
	sqlx::raw_sql(
		"DROP TABLE edda_galaxy.body_footfall;
		 DELETE FROM edda_galaxy.migration WHERE version=65",
	)
	.execute(&mut db)
	.await?;
	let at = ago(Utc::now(), 1);
	let envelope = scan(5, &at, Some(false));
	let report = ingest_eddn(&mut db, &envelope, "before upgrade").await?;
	assert!(report.applied > 0);
	mark_footfall(&mut db, 5, 7, at.parse()?).await?;
	assert!(crate::read_system(&mut db, 5).await?.is_some());

	// The same connection starts projecting after the migration.
	migrate(&mut db).await?;
	assert!(ingest_eddn(&mut db, &envelope, "replay").await?.duplicate);
	assert_eq!(rows(&mut db).await?, [unvisited(5, &at)]);
	pg.stop().await?;
	Ok(())
}
