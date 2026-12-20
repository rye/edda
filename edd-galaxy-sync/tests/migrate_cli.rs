//! The commands that prepare the database of a root, and show its state.
#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result, ensure};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL command proof"]
async fn migrate_prepares_a_database_and_status_reports_it() -> Result<()> {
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
		let output = eddington::command("galaxy")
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
	let store = |lines: &[Value]| {
		lines
			.iter()
			.find(|line| line["galaxy"].is_object())
			.cloned()
	};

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
	let before = store(&run(&["status"])?).context("status")?;
	assert_eq!(before, json!({"galaxy": {"ready": false, "tables": null}}));
	assert!(run(&[&guarded[..], &["worker", "--once"]].concat()).is_err());
	run(&["migrate"])?;
	let mut db = database.connect().await?;

	// The service script runs `migrate` before each start, which also updates the
	// tables.
	sqlx::raw_sql(
		"ALTER TABLE galaxy.station DROP COLUMN market_system;
		DELETE FROM galaxy.migration WHERE version = 78",
	)
	.execute(&mut db)
	.await?;
	let outdated = store(&run(&["status"])?).context("status")?;
	assert_eq!(outdated["galaxy"]["ready"], false);
	run(&["migrate"])?;

	run(&[&guarded[..], &["worker", "--once"]].concat())?;
	run(&[&guarded[..], &["replay", "--apply"]].concat())?;
	let after = store(&run(&["status"])?).context("status")?;
	assert_eq!(after["galaxy"]["ready"], true);
	assert_eq!(after["galaxy"]["tables"]["estimated_rows"]["system"], 0);
	run(&["status", "--spansh-coverage"])?;
	run(&["storage-report"])?;
	run(&["preflight", "--required-bytes", "1", "--reserve-bytes", "1"])?;
	drop(db);
	pg.stop().await
}
