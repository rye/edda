use super::*;
use crate::{backfill::Extractor, ingest_eddn, ingest_spansh_chunk, migrate_online};
use anyhow::Context;
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::Connection;

const STRATUM: &str = "$Codex_Ent_Stratum_Genus_Name;";
const BACTERIUM: &str = "$Codex_Ent_Bacterial_Genus_Name;";
const OLD: &str = "2025-01-01T00:00:00Z";
const NEW: &str = "2025-01-02T00:00:00Z";

fn spansh(address: u64, x: f64, genera: &[&str]) -> Value {
	json!({
		"id64":address,"name":"Fixture","date":OLD,"coords":{"x":x,"y":0,"z":0},
		"bodies":[{"bodyId":3,"updateTime":OLD,"isLandable":true,"gravity":0.5,
			"signals":{"updateTime":OLD,"signals":{"Biological":2},"genuses":genera},
			"rings":[{"name":"Fixture A Ring","id64":(4_u64 << 55) | (address & ((1_u64 << 55) - 1)),"signals":{"updateTime":OLD,"signals":{"Platinum":2,"Tritium":1}}}]}]
	})
}

fn eddn(address: u64, time: &str, genus: Option<&str>) -> Value {
	let (schema, event) = if genus.is_some() {
		("journal/1", "SAASignalsFound")
	} else {
		("fssbodysignals/1", "FSSBodySignals")
	};
	let mut message = json!({
		"event":event,"timestamp":time,"StarSystem":"Fixture","SystemAddress":address,
		"StarPos":[2,0,0],"BodyID":3,"BodyName":"Fixture A",
		"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}]
	});
	if let Some(genus) = genus {
		message["Genuses"] = json!([{"Genus":genus}]);
	}
	json!({
		"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}"),
		"header":{"gameversion":"4.0"},"message":message
	})
}

#[test]
fn spansh_and_eddn_yield_the_same_body_snapshots() -> Result<()> {
	let stamps = BTreeMap::from([
		(
			"/bodies/body:3/signals/signals".into(),
			json!([OLD, "fixture"]),
		),
		(
			"/bodies/body:3/signals/genuses".into(),
			json!([OLD, "fixture"]),
		),
	]);
	let mut observations = Vec::new();
	let mut record = spansh(1, 2.0, &[STRATUM]);
	record["bodies"][0]["atmosphereType"] = json!("Thin Sulphur dioxide");
	retained(&record, &stamps, true, &mut observations)?;
	let mut wire = eddn(1, OLD, Some(STRATUM));
	wire["message"]["Atmosphere"] = json!("thin sulphur dioxide atmosphere");
	let patches = crate::eddn_patches(&wire)?;
	let journal = eddn_observation(&patches[1], &patches[0], &patches[1].data)?.context("DSS")?;
	assert_eq!(
		observations[0].counts.as_ref().unwrap().value,
		journal.counts.as_ref().unwrap().value
	);
	assert_eq!(
		observations[0].genuses.as_ref().unwrap().value,
		journal.genuses.as_ref().unwrap().value
	);
	assert_eq!(
		journal.facts["atmosphere_type"],
		observations[0].facts["atmosphere_type"]
	);
	assert_eq!(observations[1].body_id, "4");
	assert_eq!(
		observations[1].counts.as_ref().unwrap().value,
		json!({"platinum":2,"tritium":1})
	);
	let fss = crate::eddn_patches(&eddn(1, NEW, None))?;
	let fss = eddn_observation(&fss[1], &fss[0], &fss[1].data)?.context("FSS")?;
	assert_eq!(fss.counts.unwrap().value, json!({"biological":2}));
	assert!(fss.genuses.is_none());
	Ok(())
}

async fn traverse(db: &mut PgConnection) -> Result<()> {
	for shard in 0..16 {
		while backfill::batch(db, &BodySignals, shard, None)
			.await?
			.is_some()
		{}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL signal backfill and spatial query proof"]
async fn body_signals_backfill_precedence_and_spatial_index() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let records = [
		spansh(u64::MAX, 2.0, &[STRATUM]),
		spansh(2, 4.0, &[STRATUM]),
		spansh(3, 200.0, &[STRATUM]),
	];
	ingest_spansh_chunk(&mut db, &records, "fixture").await?;
	let forward: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.body_signal")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(forward, 6);
	sqlx::raw_sql("TRUNCATE edda_galaxy.body_signal")
		.execute(&mut db)
		.await?;
	let mut replacement = records[0].clone();
	replacement["date"] = json!(NEW);
	replacement["name"] = json!("Fixture updated");
	ingest_spansh_chunk(&mut db, &[replacement], "rolling fixture").await?;
	let repacked: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.body_signal WHERE system_address='2'")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(repacked, 2);
	sqlx::raw_sql("TRUNCATE edda_galaxy.body_signal")
		.execute(&mut db)
		.await?;

	traverse(&mut db).await?;
	traverse(&mut db).await?;
	let completed: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.backfill_cursor WHERE extractor=$1 AND revision=$2 AND complete")
		.bind(BodySignals::NAME).bind(BodySignals::REVISION).fetch_one(&mut db).await?;
	assert_eq!(completed, 16);
	let after_backfill: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.body_signal")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(after_backfill, forward);

	assert_spatial_index(&mut db).await?;

	ingest_eddn(&mut db, &eddn(u64::MAX, NEW, Some(BACTERIUM)), "fixture").await?;
	ingest_eddn(&mut db, &eddn(u64::MAX, OLD, Some(STRATUM)), "older replay").await?;
	ingest_eddn(
		&mut db,
		&eddn(u64::MAX, "2025-01-03T00:00:00Z", None),
		"fss",
	)
	.await?;
	let current: (Value, Vec<String>) = sqlx::query_as(
		"SELECT signal_counts,genuses
		FROM edda_galaxy.body_signal WHERE system_address=$1 AND body_id=3",
	)
	.bind(u64::MAX.to_string())
	.fetch_one(&mut db)
	.await?;
	assert_eq!(current, (json!({"biological":2}), vec![BACTERIUM.into()]));

	let mut dropped = spansh(2, 4.0, &[]);
	dropped["date"] = json!(NEW);
	dropped["bodies"][0]["updateTime"] = json!(NEW);
	dropped["bodies"][0]["signals"]["updateTime"] = json!(NEW);
	dropped["bodies"][0]["signals"]["signals"] = json!({"$SAA_SignalType_Human;":1});
	ingest_spansh_chunk(&mut db, &[dropped], "replacement snapshot").await?;
	ingest_eddn(&mut db, &eddn(2, OLD, None), "older count").await?;
	let current: (Value, Vec<String>) = sqlx::query_as(
		"SELECT signal_counts,genuses
		FROM edda_galaxy.body_signal WHERE system_address='2' AND body_id=3",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(current, (json!({"human":1}), vec![]));
	let retained = crate::read_body(&mut db, 2, 3)
		.await?
		.context("retained body")?;
	assert!(retained.pointer("/signals/signals/Biological").is_none());

	let mut ring = eddn(u64::MAX, NEW, Some(STRATUM));
	let message = ring["message"].as_object_mut().context("ring message")?;
	message.remove("Genuses");
	message.insert("BodyID".into(), json!(4));
	message.insert("BodyName".into(), json!("Fixture A Ring"));
	message.insert("Signals".into(), json!([{"Type":"Platinum","Count":3}]));
	ingest_eddn(&mut db, &ring, "fixture").await?;
	let hotspots: Vec<(String, Value)> = sqlx::query_as(
		"SELECT body_id::text,signal_counts
		FROM edda_galaxy.body_signal WHERE system_address=$1 AND ring_name IS NOT NULL",
	)
	.bind(u64::MAX.to_string())
	.fetch_all(&mut db)
	.await?;
	assert_eq!(hotspots, [("4".into(), json!({"platinum":3}))]);

	pg.stop().await?;
	Ok(())
}

async fn assert_spatial_index(db: &mut PgConnection) -> Result<()> {
	let radius_query = "SELECT system_address FROM edda_galaxy.body_signal
		WHERE $1=ANY(genuses) AND point(x,z) <@ box(point(-10,-10),point(10,10))
		AND x*x+y*y+z*z <= 100 ORDER BY x*x+y*y+z*z,system_address";
	let mut plan_fixture = db.begin().await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.body_signal (system_address,body_id,genuses,x,y,z)
		SELECT n::text,3,ARRAY[$1::text],1000+n,0,n
		FROM generate_series(1000,10000) n",
	)
	.bind(STRATUM)
	.execute(&mut *plan_fixture)
	.await?;
	sqlx::query("ANALYZE edda_galaxy.body_signal")
		.execute(&mut *plan_fixture)
		.await?;
	let plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {radius_query}"))
		.bind(STRATUM)
		.fetch_all(&mut *plan_fixture)
		.await?;
	assert!(
		plan.iter()
			.any(|line| line.contains("Index") && line.contains("galaxy_body_signal_xz")),
		"{plan:?}"
	);
	let addresses: Vec<String> = sqlx::query_scalar(radius_query)
		.bind(STRATUM)
		.fetch_all(&mut *plan_fixture)
		.await?;
	assert_eq!(addresses, [u64::MAX.to_string(), "2".into()]);
	plan_fixture.rollback().await?;

	Ok(())
}

#[tokio::test]
#[ignore = "explicit public 8 MiB Spansh prefix and isolated PostgreSQL storage measurement"]
async fn measure_public_spansh_prefix() -> Result<()> {
	use std::{
		fs::File,
		io::{BufRead, BufReader, ErrorKind},
	};

	let file = File::open(
		std::env::var_os("EDDA_SIGNAL_PREFIX").context("EDDA_SIGNAL_PREFIX is required")?,
	)?;
	assert_eq!(file.metadata()?.len(), 8 * 1024 * 1024);
	let mut reader = BufReader::new(flate2::read::GzDecoder::new(file));
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	sqlx::query("SET statement_timeout='30s'")
		.execute(&mut db)
		.await?;
	let mut line = String::new();
	let (mut systems, mut bodies) = (0usize, 0usize);
	let mut observations = Vec::new();
	loop {
		line.clear();
		match reader.read_line(&mut line) {
			Ok(0) => break,
			Ok(_) => {}
			Err(error) if error.kind() == ErrorKind::UnexpectedEof => break,
			Err(error) => return Err(error.into()),
		}
		let line = line.trim().trim_end_matches(',');
		if !line.starts_with('{') {
			continue;
		}
		let system: Value = serde_json::from_str(line)?;
		systems += 1;
		let members = system["bodies"].as_array().into_iter().flatten();
		let mut stamps = BTreeMap::new();
		for body in members {
			bodies += 1;
			let Some(id) = body["bodyId"].as_u64() else {
				continue;
			};
			let body_time = crate::timestamp(&body["updateTime"])
				.unwrap_or_else(|_| crate::UNKNOWN_SPANSH_TIME.into());
			let time = crate::timestamp(&body["signals"]["updateTime"])
				.unwrap_or_else(|_| body_time.clone());
			let prefix = format!("/bodies/body:{id}");
			stamps.insert(format!("{prefix}/signals/signals"), json!([time, "prefix"]));
			stamps.insert(format!("{prefix}/signals/genuses"), json!([time, "prefix"]));
			stamps.insert(format!("{prefix}/rings"), json!([body_time, "prefix"]));
		}
		retained(&system, &stamps, false, &mut observations)?;
		if observations.len() >= 256 {
			write(&mut db, std::mem::take(&mut observations)).await?;
		}
	}
	write(&mut db, observations).await?;
	let (body_rows, ring_rows, bytes): (i64, i64, i64) = sqlx::query_as(
		"SELECT count(*) FILTER (WHERE ring_name IS NULL),count(*) FILTER (WHERE ring_name IS NOT NULL),
		pg_total_relation_size('edda_galaxy.body_signal') FROM edda_galaxy.body_signal"
	).fetch_one(&mut db).await?;
	assert!(body_rows > 0 && ring_rows > 0);
	println!(
		"prefix systems={systems} bodies={bodies} body_rows={body_rows} ring_rows={ring_rows} bytes={bytes}"
	);
	pg.stop().await?;
	Ok(())
}
