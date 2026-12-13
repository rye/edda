use super::*;
use crate::{ingest_eddn, ingest_spansh_chunk, migrate_online};
use backfill::Extractor;
use edda_test_support::IsolatedPostgres;

const HIGH: u64 = u64::MAX;

fn body(body_id: u64, subtype: &str, terraform: &str, at: &str, mass: Option<f64>) -> Value {
	json!({"bodyId":body_id, "type":"Planet", "subType":subtype,
		"terraformingState":terraform, "updateTime":at, "earthMasses":mass})
}

fn system(address: u64, bodies: &[Value]) -> Value {
	json!({"id64":address, "name":"Value fixture", "coords":{"x":1,"y":2,"z":3},
		"date":"2025-01-01T00:00:00Z","bodies":bodies})
}

#[test]
fn only_planet_scans_keep_value_snapshots() -> Result<()> {
	let at = "2025-01-01T00:00:00.000000000Z";
	let position = json!([1, 2, 3]);
	let star = json!({"StarType":"K","StellarMass":0.8});
	assert!(scan_snapshot(&star, &position, at).is_none());
	let planet = json!({"PlanetClass":"Water world","MassEM":1.0,"TerraformState":""});
	let snapshot = scan_snapshot(&planet, &position, at).context("planet snapshot")?;
	assert_eq!(snapshot["body"]["type"], "Planet");
	Ok(())
}

#[test]
fn floors_and_missing_mass() -> Result<()> {
	let position = json!([1, 2, 3]);
	let at = "2025-01-01T00:00:00Z";
	let water = body(1, "Water world", "Not terraformable", at, Some(1.0));
	let terraformable = body(2, "Water world", "Terraformable", at, Some(1.0));
	let cold = body(3, "Icy body", "", at, Some(1.0));
	let missing = body(4, "Water world", "", at, None);
	let low = facts(&water, &position, DEFAULT_FLOOR).context("water estimate")?;
	let high = facts(&terraformable, &position, DEFAULT_FLOOR).context("terraformable estimate")?;
	assert!(high.est_value_mapped > low.est_value_mapped);
	assert!(high.est_value_unmapped > low.est_value_unmapped);
	assert!(facts(&water, &position, u32::try_from(low.est_value_mapped)?).is_none());
	assert!(facts(&cold, &position, DEFAULT_FLOOR).is_none());
	let mut rows = Retained::default();
	rows.add(
		&system(HIGH, &[water, terraformable, cold, missing]),
		&BTreeMap::new(),
		true,
		&BodyValues {
			floor: DEFAULT_FLOOR,
		},
	)?;
	assert_eq!(rows.missing_mass, 1);
	assert_eq!(
		rows.observations
			.iter()
			.filter(|o| o.facts.is_some())
			.count(),
		2
	);
	assert_eq!(
		BodyValues::REVISION,
		revision(FORMULA_REVISION, DEFAULT_FLOOR)
	);
	assert_ne!(
		BodyValues::REVISION,
		revision(FORMULA_REVISION + 1, DEFAULT_FLOOR)
	);
	assert_ne!(
		BodyValues::REVISION,
		revision(FORMULA_REVISION, DEFAULT_FLOOR - 1)
	);
	Ok(())
}

async fn walk(db: &mut PgConnection, floor: u32) -> Result<(u64, u64)> {
	backfill::prepare::<BodyValues>(db, None, false).await?;
	let mut batches = 0;
	let mut missing = 0;
	for shard in 0..16 {
		while let Some(batch) = backfill::batch(
			db,
			&BodyValues { floor },
			shard,
			backfill::DEFAULT_BATCH_SIZE,
			None,
		)
		.await?
		{
			batches += u64::from(batch.chunks);
			missing += batch.missing_mass;
		}
	}
	Ok((batches, missing))
}

fn scan(subtype: &str, terraform: &str, at: &str) -> Value {
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
		"header":{"gameversion":"4.0"},
		"message":{"event":"Scan","timestamp":at,"SystemAddress":HIGH,
			"StarSystem":"Value fixture","StarPos":[1,2,3],
			"BodyID":7,"PlanetClass":subtype,"TerraformState":terraform,
			"MassEM":1.0,"WasDiscovered":false,"WasMapped":false}
	})
}

async fn indexed(db: &mut PgConnection) -> Result<Vec<(String, i64, i16)>> {
	Ok(sqlx::query_as(
		"SELECT sub_type,est_value_mapped,source FROM edda_galaxy.body_value
		 WHERE system_address=$1 ORDER BY body_id",
	)
	.bind(HIGH.to_string())
	.fetch_all(db)
	.await?)
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn body_values_backfill_precedence_and_spatial_index() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	ingest_spansh_chunk(
		&mut db,
		&[system(
			HIGH,
			&[
				body(7, "Water world", "", "2025-01-02T00:00:00Z", Some(1.0)),
				body(8, "Water world", "", "2025-01-02T00:00:00Z", None),
			],
		)],
		"original",
	)
	.await?;
	let forward = indexed(&mut db).await?;
	assert_eq!(forward.len(), 1);
	assert_eq!(forward[0].2, SPANSH);
	sqlx::query("TRUNCATE edda_galaxy.body_value")
		.execute(&mut db)
		.await?;
	assert_eq!(walk(&mut db, DEFAULT_FLOOR).await?, (1, 1));
	assert_eq!(walk(&mut db, DEFAULT_FLOOR).await?, (0, 0));
	assert_eq!(
		indexed(&mut db).await?,
		vec![(forward[0].0.clone(), forward[0].1, SPANSH_BACKFILL)]
	);

	assert_eq!(walk(&mut db, 2_000_000).await?, (1, 1));
	assert_eq!(indexed(&mut db).await?, []);
	assert_eq!(walk(&mut db, DEFAULT_FLOOR).await?, (1, 1));
	assert_eq!(indexed(&mut db).await?.len(), 1);
	sqlx::query("UPDATE edda_galaxy.backfill_toast_cursor SET revision=$1")
		.bind(revision(FORMULA_REVISION - 1, DEFAULT_FLOOR))
		.execute(&mut db)
		.await?;
	assert_eq!(walk(&mut db, DEFAULT_FLOOR).await?, (1, 1));
	// A newer formula's cursor refuses this binary at any configured floor.
	sqlx::query("UPDATE edda_galaxy.backfill_toast_cursor SET revision=$1")
		.bind(revision(FORMULA_REVISION + 1, 0))
		.execute(&mut db)
		.await?;
	for floor in [0, DEFAULT_FLOOR, FLOOR_RADIX.cast_unsigned() - 1] {
		let error = walk(&mut db, floor).await.err().context("older formula")?;
		assert!(error.to_string().contains("older extractor revision"));
	}
	sqlx::query("UPDATE edda_galaxy.backfill_toast_cursor SET revision=$1")
		.bind(revision(FORMULA_REVISION, DEFAULT_FLOOR))
		.execute(&mut db)
		.await?;

	assert_scan_and_dump_precedence(&mut db, forward[0].1).await?;
	assert_spatial_plan(&mut db).await?;
	pg.stop().await?;
	Ok(())
}

async fn assert_scan_and_dump_precedence(
	db: &mut PgConnection,
	original_mapped: i64,
) -> Result<()> {
	ingest_eddn(
		db,
		&scan("Water world", "Terraformable", "2025-01-03T00:00:00Z"),
		"live",
	)
	.await?;
	let corrected = indexed(db).await?;
	assert_eq!(corrected[0].2, EDDN);
	assert!(corrected[0].1 > original_mapped);
	assert_eq!(
		Some(corrected[0].1),
		facts(
			&body(7, "Water world", "Terraformable", "", Some(1.0)),
			&json!([1, 2, 3]),
			DEFAULT_FLOOR
		)
		.map(|f| f.est_value_mapped)
	);
	ingest_eddn(db, &scan("Icy body", "", "2025-01-04T00:00:00Z"), "live").await?;
	assert_eq!(indexed(db).await?, []);

	// Revisit the old retained value without resurrecting it.
	sqlx::query("TRUNCATE edda_galaxy.backfill_toast_cursor")
		.execute(&mut *db)
		.await?;
	walk(db, DEFAULT_FLOOR).await?;
	assert_eq!(indexed(db).await?, []);
	ingest_spansh_chunk(
		db,
		&[system(
			HIGH,
			&[body(
				7,
				"Water world",
				"Terraformable",
				"2025-01-05T00:00:00Z",
				Some(1.0),
			)],
		)],
		"corrected dump",
	)
	.await?;
	assert_eq!(indexed(db).await?[0].2, SPANSH);
	ingest_spansh_chunk(
		db,
		&[system(
			HIGH,
			&[body(7, "Icy body", "", "2025-01-07T00:00:00Z", Some(1.0))],
		)],
		"cold dump",
	)
	.await?;
	assert_eq!(indexed(db).await?, []);
	ingest_eddn(
		db,
		&scan("Water world", "Terraformable", "2025-01-06T00:00:00Z"),
		"late",
	)
	.await?;
	assert_eq!(indexed(db).await?, []);
	ingest_eddn(db, &scan("Water world", "", "2025-01-08T00:00:00Z"), "live").await?;
	assert_eq!(indexed(db).await?[0].1, original_mapped);

	Ok(())
}

async fn assert_spatial_plan(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.body_value
		 (x,y,z,earth_masses,est_value_unmapped,est_value_mapped,observed_at,source,system_address,body_id,sub_type)
		 SELECT n,0,n,1,100000,500000,'2025-01-01',2,n::text,7,'Water world'
		 FROM generate_series(100,20100) n;
		 ANALYZE edda_galaxy.body_value;",
	).execute(&mut *db).await?;
	let plan: Vec<String> = sqlx::query_scalar(
		"EXPLAIN SELECT system_address,body_id FROM edda_galaxy.body_value
		 WHERE point(x,z) <@ box(point(-10,-10),point(10,10))
			AND x*x+y*y+z*z <= 100
		 ORDER BY est_value_mapped DESC LIMIT 20",
	)
	.fetch_all(&mut *db)
	.await?;
	assert!(plan.join("\n").contains("galaxy_body_value_xz"), "{plan:?}");
	// An empty region must not walk every row in estimate order.
	let plan: Vec<String> = sqlx::query_scalar(
		"EXPLAIN SELECT system_address,body_id FROM edda_galaxy.body_value
		 WHERE point(x,z) <@ box(point(50000,70000),point(50050,70050))
		 ORDER BY est_value_mapped DESC LIMIT 20",
	)
	.fetch_all(db)
	.await?;
	assert!(plan.join("\n").contains("galaxy_body_value_xz"), "{plan:?}");
	Ok(())
}

#[tokio::test]
#[ignore = "requires a public 8 MiB Spansh prefix and owned isolated PostgreSQL"]
async fn measure_body_value_public_spansh_prefix() -> Result<()> {
	use std::{
		fs::File,
		io::{BufRead, BufReader, ErrorKind},
	};

	let file = File::open(
		std::env::var_os("EDDA_VALUE_PREFIX").context("EDDA_VALUE_PREFIX is required")?,
	)?;
	assert_eq!(file.metadata()?.len(), 8 * 1024 * 1024);
	let mut reader = BufReader::new(flate2::read::GzDecoder::new(file));
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let mut line = String::new();
	let mut systems = 0;
	let mut bodies = 0;
	let mut rows = Retained::default();
	let config = BodyValues {
		floor: DEFAULT_FLOOR,
	};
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
		let mut stamps = BTreeMap::new();
		for body in system["bodies"].as_array().into_iter().flatten() {
			bodies += 1;
			if let (Ok(id), Ok(at)) = (id(&body["bodyId"]), crate::timestamp(&body["updateTime"])) {
				stamps.insert(format!("/bodies/body:{id}/type"), json!([at, "prefix"]));
			}
		}
		rows.add(&system, &stamps, false, &config)?;
		if rows.observations.len() >= 1024 {
			std::mem::take(&mut rows).write(&mut db, &config).await?;
		}
	}
	rows.write(&mut db, &config).await?;
	let (count, bytes): (i64, i64) = sqlx::query_as(
		"SELECT count(*),pg_total_relation_size('edda_galaxy.body_value') FROM edda_galaxy.body_value",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(count > 0);
	println!("prefix systems={systems} bodies={bodies} value_rows={count} bytes={bytes}");
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL merged-record and compaction proof"]
async fn body_values_follow_all_repacked_members() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let water = body(
		7,
		"Water world",
		"Terraformable",
		"2025-01-02T00:00:00Z",
		Some(1.0),
	);
	ingest_spansh_chunk(
		&mut db,
		&[
			system(42, std::slice::from_ref(&water)),
			system(43, &[water]),
		],
		"retained",
	)
	.await?;
	sqlx::query("TRUNCATE edda_galaxy.body_value")
		.execute(&mut db)
		.await?;
	ingest_spansh_chunk(
		&mut db,
		&[system(
			42,
			&[json!({"bodyId":7,"updateTime":"2025-01-03T00:00:00Z","distanceToArrival":128})],
		)],
		"one member changed",
	)
	.await?;
	let result: Vec<(String, Option<f64>)> = sqlx::query_as(
		"SELECT system_address,distance_to_arrival_ls FROM edda_galaxy.body_value ORDER BY system_address",
	).fetch_all(&mut db).await?;
	assert_eq!(
		result,
		vec![("42".into(), Some(128.0)), ("43".into(), None)]
	);
	pg.stop().await?;
	Ok(())
}
