use anyhow::{Result, ensure};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use std::process::Command;

const QUERY: &str = include_str!("../../apps/edda-ui/src/density.sql");

fn read_feed(pg: &IsolatedPostgres, database: &IsolatedDatabase, mode: &str) -> Result<Value> {
	let options = database.options();
	let output = Command::new("bun")
		.args([
			"--no-env-file",
			concat!(
				env!("CARGO_MANIFEST_DIR"),
				"/../apps/edda-ui/test/density-postgres.ts"
			),
		])
		.arg(pg.socket_dir())
		.arg(options.get_port().to_string())
		.args([database.name(), options.get_username(), mode])
		.env_remove("DATABASE_URL")
		.env_remove("PGPASSWORD")
		.output()?;
	ensure!(
		output.status.success(),
		"Bun density fixture failed: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(serde_json::from_slice(&output.stdout)?)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL density feed verification"]
async fn density_feed_counts_box_and_uses_xz_index() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	assert_eq!(
		read_feed(&pg, &database, "missing")?,
		json!({"status":"unavailable"})
	);
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES
		 ('live','system','corner','{\"coords\":[0,1000,0],\"population\":10}',
		  jsonb_build_object('v',jsonb_build_array(jsonb_build_array(to_char(
		   (now() AT TIME ZONE 'UTC') - interval '2 days','YYYY-MM-DD\"T\"HH24:MI:SS.US\"000Z\"'))))),
		 ('live','system','center','{\"coords\":[1,0,3],\"population\":\"100\"}',
		  jsonb_build_object('v',jsonb_build_array(
		   jsonb_build_array('0001-01-01T00:00:00.000000000Z'),
		   jsonb_build_array('2026-01-01T00:00:00.000000000Z','hash','route:fixture')))),
		 ('live','system','edge','{\"coords\":[20,0,20]}','{\"v\":[]}'),
		 ('live','system','outside','{\"coords\":[10,0,21]}','{\"v\":[]}'),
		 ('live','system','missing','{}','{\"v\":[]}'),
		 ('legacy','system','legacy','{\"coords\":[1,0,1]}','{\"v\":[]}'),
		 ('live','station','station','{\"coords\":[1,0,1]}','{\"v\":[]}');
		 INSERT INTO edda_galaxy.entity(world,kind,key,data)
		 SELECT 'live','system','far-' || n,jsonb_build_object('coords',jsonb_build_array(n,0,n))
		 FROM generate_series(1000,13000) AS n;",
	)
	.execute(&mut db)
	.await?;
	edda_galaxy::migrate_online(&mut db).await?;
	sqlx::query("ANALYZE edda_galaxy.entity")
		.execute(&mut db)
		.await?;
	let plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {QUERY}"))
		.bind(0.0_f64)
		.bind(0.0_f64)
		.bind(20.0_f64)
		.bind(20.0_f64)
		.bind(5.0_f64)
		.bind(4_i32)
		.bind(4_i32)
		.bind(false)
		.fetch_all(&mut db)
		.await?;
	assert!(
		plan.iter()
			.any(|line| line.contains("Index") && line.contains("galaxy_system_xz")),
		"{plan:#?}"
	);
	let direct: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy.entity WHERE world='live' AND kind='system'
		 AND (data->'coords'->>0)::float8 BETWEEN 0 AND 20
		 AND (data->'coords'->>2)::float8 BETWEEN 0 AND 20",
	)
	.fetch_one(&mut db)
	.await?;
	let feed = read_feed(&pg, &database, "ready")?;
	assert_eq!(feed["status"], "available", "{feed}");
	let grid = &feed["grid"];
	assert_eq!(grid["cell_ly"], 5);
	assert_eq!(
		grid["cells"],
		json!([
			[0, 0, 2, 1, [0, 1, 0, 0, 0, 0, 0, 1]],
			[3, 3, 1, 0, [0, 0, 0, 0, 0, 0, 0, 1]]
		])
	);
	assert_eq!(
		grid["cells"]
			.as_array()
			.unwrap()
			.iter()
			.map(|cell| cell[2].as_i64().unwrap())
			.sum::<i64>(),
		direct
	);
	Ok(())
}
