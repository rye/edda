use super::*;
use crate::{ingest_eddn, migrate, migrate_online};
use edda_test_support::IsolatedPostgres;
use serde_json::json;

const HIGH: u64 = u64::MAX;
const EARLY: &str = "2026-10-01T00:00:00Z";
const MIDDLE: &str = "2026-10-02T00:00:00Z";
const LATE: &str = "2026-10-03T00:00:00Z";

fn scan(kind: &str, number: u8, at: &str) -> Value {
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/scanorganic/1",
		"header":{"gameversion":"4.5.0.0"},
		"message":{"event":"ScanOrganic","timestamp":at,"StarSystem":"Organic fixture",
			"SystemAddress":HIGH,"StarPos":[1,2,3],"BodyID":HIGH,"BodyName":"Organic fixture 7",
			"ScanType":kind,"Genus":"$Codex_Ent_Fixture_Genus_Name;",
			"Species":format!("$Codex_Ent_Fixture_{number:02}_Name;"),
			"Variant":format!("$Codex_Ent_Fixture_{number:02}_A_Name;"),
			"Latitude":12.5,"Longitude":-30.25,"horizons":true,"odyssey":true}
	})
}

fn with(mut envelope: Value, field: &str, value: Value) -> Value {
	envelope["message"][field] = value;
	envelope
}

fn species(number: u8, first: &str, last: &str) -> ReportedSpecies {
	let micros = |at: &str| at.replace('Z', ".000000Z");
	ReportedSpecies {
		species: format!("$Codex_Ent_Fixture_{number:02}_Name;"),
		genus: "$Codex_Ent_Fixture_Genus_Name;".into(),
		variant: Some(format!("$Codex_Ent_Fixture_{number:02}_A_Name;")),
		first_observed_at: micros(first),
		last_observed_at: micros(last),
	}
}

async fn versions(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT concat_ws(' ',ctid,xmin,to_jsonb(o)) FROM edda_galaxy.body_organic o ORDER BY species",
	)
	.fetch_all(db)
	.await?)
}

async fn clear(db: &mut PgConnection) -> Result<()> {
	sqlx::query("TRUNCATE edda_galaxy.body_organic,edda_galaxy.entity,edda_galaxy.evidence")
		.execute(db)
		.await?;
	Ok(())
}

#[test]
fn log_and_sample_report_the_same_fact() -> Result<()> {
	for kind in ["Log", "Sample"] {
		let envelope = scan(kind, 1, EARLY);
		let patches = crate::eddn_patches(&envelope)?;
		assert_eq!(patches.len(), 1, "{kind}");
		assert_eq!(
			(patches[0].kind, patches[0].key.as_str()),
			("system", HIGH.to_string().as_str())
		);
		// The surface position and the body stay out of the system.
		assert_eq!(
			patches[0].data,
			json!({"name":"Organic fixture","coords":[1,2,3]})
		);
		let observation = Observation::read(&envelope["message"], &patches[0].time)?;
		assert_eq!(observation.body_id, HIGH.to_string());
		assert_eq!(observation.species, "$Codex_Ent_Fixture_01_Name;");
		assert_eq!(observation.genus, "$Codex_Ent_Fixture_Genus_Name;");
		assert_eq!(observation.variant, Some("$Codex_Ent_Fixture_01_A_Name;"));
	}
	let time = format!("{}.000000000Z", EARLY.trim_end_matches('Z'));
	let plain = with(scan("Log", 1, EARLY), "Variant", Value::Null);
	assert_eq!(Observation::read(&plain["message"], &time)?.variant, None);
	Ok(())
}

#[test]
fn records_that_cannot_be_trusted_are_implausible() -> Result<()> {
	for (field, value, what) in [
		// Its location can be wrong, and the first two steps came before it.
		("ScanType", json!("Analyse"), "scan type"),
		("ScanType", json!("Codex"), "scan type"),
		("ScanType", Value::Null, "scan type"),
		("BodyID", json!(-1), "body ID"),
		("BodyID", Value::Null, "body ID"),
		("Species", json!(""), "symbol"),
		("Species", json!("a\0b"), "symbol"),
		("Species", json!("x".repeat(129)), "symbol length"),
		("Genus", Value::Null, "symbol"),
		("Variant", json!(7), "symbol"),
		(
			"timestamp",
			json!("2021-05-18T23:59:59Z"),
			"observation time",
		),
		(
			"timestamp",
			json!("1970-01-01T00:00:00Z"),
			"observation time",
		),
	] {
		let envelope = with(scan("Log", 1, EARLY), field, value);
		let patches = crate::eddn_patches(&envelope)?;
		assert_eq!(
			Observation::read(&envelope["message"], &patches[0].time).err(),
			Some(Implausible(what)),
			"{field}"
		);
	}
	let release = scan("Log", 1, "2021-05-19T00:00:00Z");
	let patches = crate::eddn_patches(&release)?;
	assert!(Observation::read(&release["message"], &patches[0].time).is_ok());
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn every_order_and_repeat_gives_the_same_rows() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let scans = [
		scan("Log", 1, EARLY),
		with(scan("Sample", 1, MIDDLE), "Variant", Value::Null),
		scan("Sample", 1, LATE),
		// Another species in the same second shares the system observation.
		scan("Log", 2, EARLY),
	];
	let expected = [species(1, EARLY, LATE), species(2, EARLY, EARLY)];
	let mut orders = 0;
	for order in 0..256_usize {
		let order = [order & 3, order >> 2 & 3, order >> 4 & 3, order >> 6];
		if (0..4).any(|i| !order.contains(&i)) {
			continue;
		}
		orders += 1;
		clear(&mut db).await?;
		for i in order {
			ingest_eddn(&mut db, &scans[i], "eddn").await?;
		}
		assert_eq!(
			read_body_organic(&mut db, HIGH, HIGH).await?,
			expected,
			"{order:?}"
		);
		let before = versions(&mut db).await?;
		for i in order {
			let report = ingest_eddn(&mut db, &scans[i], "replay").await?;
			assert_ne!(report.classification, "applied", "{order:?}");
			assert_eq!(report.applied, 0);
		}
		assert_eq!(versions(&mut db).await?, before, "{order:?}");
	}
	assert_eq!(orders, 24);

	// Contradicting symbols end in the same row in both orders.
	let other = with(scan("Log", 1, EARLY), "Variant", json!("$B;"));
	let mut rows = Vec::new();
	for pair in [[&scans[0], &other], [&other, &scans[0]]] {
		clear(&mut db).await?;
		for envelope in pair {
			ingest_eddn(&mut db, envelope, "eddn").await?;
		}
		rows.push(read_body_organic(&mut db, HIGH, HIGH).await?);
	}
	assert_eq!(rows[0], rows[1]);
	assert_eq!(rows[0].len(), 1);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn only_live_scans_add_species_and_nothing_else_is_claimed() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;

	for version in ["3.8.0.0", "", "CAPI-Legacy-market"] {
		let mut envelope = scan("Log", 1, EARLY);
		envelope["header"]["gameversion"] = json!(version);
		ingest_eddn(&mut db, &envelope, "eddn").await?;
	}
	let tomorrow = (chrono::Utc::now() + chrono::TimeDelta::hours(30)).to_rfc3339();
	let report = ingest_eddn(&mut db, &scan("Log", 1, &tomorrow), "eddn").await?;
	assert_eq!(report.reason, Some("future_observation"));
	let far = with(scan("Log", 1, EARLY), "StarPos", json!([0, 1e7, 0]));
	let error = ingest_eddn(&mut db, &far, "eddn").await.expect_err("far");
	assert!(error.is::<crate::Implausible>(), "{error}");
	assert_eq!(read_body_organic(&mut db, HIGH, HIGH).await?, []);
	clear(&mut db).await?;

	// Neither the system nor the body is known. The species is kept, the system is
	// placed, and no body is made up from its name alone.
	let report = ingest_eddn(&mut db, &scan("Log", 1, MIDDLE), "eddn").await?;
	assert_eq!(report.classification, "applied");
	let entities: Vec<(String, String, String)> =
		sqlx::query_as("SELECT world,kind,data->>'name' FROM edda_galaxy.entity")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(
		entities,
		[("live".into(), "system".into(), "Organic fixture".into())]
	);
	let stored = [species(1, MIDDLE, MIDDLE)];
	assert_eq!(read_body_organic(&mut db, HIGH, HIGH).await?, stored);
	assert_eq!(read_body_organic(&mut db, HIGH, 1).await?, []);

	// A surface scan lists every genus. One species neither extends nor shortens it.
	let mut mapped = scan("Log", 1, EARLY);
	mapped["$schemaRef"] = json!("https://eddn.edcd.io/schemas/journal/1");
	mapped["message"] = json!({"event":"SAASignalsFound","timestamp":EARLY,
		"StarSystem":"Organic fixture","SystemAddress":HIGH,"StarPos":[1,2,3],"BodyID":HIGH,
		"BodyName":"Organic fixture 7",
		"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}],
		"Genuses":[{"Genus":"$Codex_Ent_Other_Genus_Name;"},{"Genus":"$Codex_Ent_Third_Genus_Name;"}]});
	ingest_eddn(&mut db, &mapped, "eddn").await?;
	let signals = "SELECT concat_ws(' ',ctid,xmin,to_jsonb(s)) FROM edda_galaxy.body_signal s";
	let before: String = sqlx::query_scalar(signals).fetch_one(&mut db).await?;
	// The system is already known at a later time, but the older scan is news.
	let report = ingest_eddn(&mut db, &scan("Sample", 2, EARLY), "eddn").await?;
	assert_eq!((report.classification, report.reason), ("applied", None));
	assert!(!report.ignored && !report.duplicate);
	let after: String = sqlx::query_scalar(signals).fetch_one(&mut db).await?;
	assert_eq!(after, before);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn one_body_is_found_through_the_primary_key() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.body_organic
		 SELECT '2026-01-01','2026-01-02',(s*9)::text,b,'$Species_'||n||';','$Genus;',NULL
		 FROM generate_series(1,5000) s, generate_series(1,2) b, generate_series(1,2) n;
		 INSERT INTO edda_galaxy.body_organic
		 SELECT '2026-01-01','2026-01-02','9',7,'$Species_'||n||';','$Genus;',NULL
		 FROM generate_series(1,150) n;
		 ANALYZE edda_galaxy.body_organic",
	)
	.execute(&mut db)
	.await?;
	let visited = "SELECT min(first_observed_at)::text,max(last_observed_at)::text
		FROM edda_galaxy.body_organic WHERE system_address=$1 AND body_id=$2::text::numeric
		HAVING count(*) < $3";
	for sql in [READ, visited] {
		let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("EXPLAIN {sql}")))
			.bind("4500")
			.bind("2")
			.bind(MAX_SPECIES)
			.fetch_all(&mut db)
			.await?;
		let plan = plan.join("\n");
		assert!(plan.contains("body_organic_pkey"), "{plan}");
		assert!(!plan.contains("Seq Scan"), "{plan}");
		let condition = plan
			.lines()
			.find(|line| line.contains("Index Cond"))
			.context("index condition")?;
		assert!(
			condition.contains("system_address") && condition.contains("body_id"),
			"{plan}"
		);
	}
	let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("EXPLAIN {VISITED}")))
		.bind("4500")
		.bind("2")
		.bind(1_000_i64)
		.fetch_all(&mut db)
		.await?;
	let plan = plan.join("\n");
	assert!(plan.contains("Index Cond: (ROW(system_address"), "{plan}");
	assert!(!plan.contains("Sort"), "{plan}");
	assert_eq!(read_body_organic(&mut db, 4500, 2).await?.len(), 2);
	assert_eq!(read_body_organic(&mut db, 9, 7).await?.len(), 100);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn scans_are_held_until_the_table_exists() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	// The rollback in docs/GALAXY-SYNC.md.
	sqlx::raw_sql(
		"BEGIN;
		DROP TABLE edda_galaxy.body_organic;
		DELETE FROM edda_galaxy.migration WHERE version = 67;
		COMMIT;",
	)
	.execute(&mut db)
	.await?;
	let envelope = scan("Log", 1, EARLY);
	let report = ingest_eddn(&mut db, &envelope, "eddn").await?;
	assert_eq!(report.classification, UNSUPPORTED);
	let written: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.entity")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(written, 0);
	migrate_online(&mut db).await?;
	let report = ingest_eddn(&mut db, &envelope, "eddn").await?;
	assert_eq!(report.classification, "applied");
	assert_eq!(
		read_body_organic(&mut db, HIGH, HIGH).await?,
		[species(1, EARLY, EARLY)]
	);
	pg.stop().await?;
	Ok(())
}
