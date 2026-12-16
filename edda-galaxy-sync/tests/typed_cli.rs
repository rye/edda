//! The commands that change a root to the typed tables and show its state. The
//! tables that they replace are dropped on the way.
use anyhow::{Context, Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::process::Command;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL command proof"]
async fn a_root_changes_to_the_typed_tables_and_reports_them() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &database.options().get_port().to_string())
		.append_pair("user", database.options().get_username());
	let directory = tempfile::tempdir()?;
	let run = |arguments: &[&str]| -> Result<Vec<Value>> {
		let output = Command::new(env!("CARGO_BIN_EXE_edda-galaxy-sync"))
			.arg("--root")
			.arg(directory.path().join("root"))
			.args(["--database-url", url.as_str()])
			.args(arguments)
			.env_remove("PGOPTIONS")
			.output()?;
		ensure!(
			output.status.success(),
			"{arguments:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		// Some commands also print plain lines.
		Ok(String::from_utf8(output.stdout)?
			.lines()
			.filter_map(|line| serde_json::from_str(line).ok())
			.collect())
	};
	let store = |lines: &[Value]| lines.iter().find(|line| line["store"].is_string()).cloned();

	run(&["init"])?;
	run(&["configure-scope", "--all"])?;
	let manifest = directory.path().join("manifest.json");
	let anchor = json!({"url": "https://example.invalid/full.gz", "bytes": 1, "sha256": null,
		"etag": "\"pin\"", "encoding": "gzip", "kind": "full",
		"coverage_start": "1970-01-01T00:00:00Z", "coverage_end": "1970-01-01T00:00:00Z"});
	std::fs::write(&manifest, anchor.to_string())?;
	let manifest = manifest.to_str().context("manifest path")?;
	let volume = directory.path().to_str().context("volume path")?;
	let guarded = ["--database-volume", volume, "--disk-reserve-bytes", "1"];
	let budget = [
		"configure-budget",
		"--manifest",
		manifest,
		"--disk-floor-only",
	];
	run(&[&guarded[..], &budget].concat())?;
	run(&["migrate"])?;
	let before = store(&run(&["status"])?).context("status")?;
	assert_eq!(
		(&before["store"], &before["typed"]),
		(&json!("retained"), &Value::Null)
	);
	assert!(run(&["configure-store", "typed"]).is_err());

	let mut db = database.connect().await?;
	edda_galaxy_store::install(&mut db).await?;
	let changed = run(&["configure-store", "typed"])?;
	assert_eq!(changed[0]["changed"], true);

	// The service script runs `migrate` before each start, which also updates the
	// typed schema.
	sqlx::raw_sql(
		"ALTER TABLE galaxy.station DROP COLUMN market_system;
		DELETE FROM galaxy.migration WHERE version = 78",
	)
	.execute(&mut db)
	.await?;
	let outdated = store(&run(&["status"])?).context("status")?;
	assert_eq!(outdated["typed_ready"], false);
	run(&["migrate"])?;

	for table in [
		"entity",
		"evidence",
		"system_record_chunk",
		"system_record_location",
		"body_signal",
		"body_value",
		"body_footfall",
		"body_organic",
		"station_stock",
	] {
		sqlx::raw_sql(&format!("DROP TABLE edda_galaxy.{table} CASCADE"))
			.execute(&mut db)
			.await?;
	}
	run(&[&guarded[..], &["worker", "--once"]].concat())?;
	run(&[&guarded[..], &["replay", "--apply"]].concat())?;
	let after = store(&run(&["status"])?).context("status")?;
	assert_eq!(after["store"], "typed");
	assert_eq!(after["typed_ready"], true);
	assert_eq!(after["typed"]["estimated_rows"]["system"], 0);
	run(&["status", "--spansh-coverage"])?;
	run(&["storage-report"])?;
	run(&["preflight", "--required-bytes", "1", "--reserve-bytes", "1"])?;
	let back = run(&["configure-store", "retained"])?;
	assert_eq!(back[0]["deleted_messages"], 0);
	drop(db);
	pg.stop().await
}
