#![cfg(unix)]
//! `drop-retained` on a root with both kinds of tables, and every command after it.
use anyhow::{Context, Result, ensure};
use edda_galaxy_model::spansh;
use edda_galaxy_store::Writer;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	path::{Path, PathBuf},
	process::Command,
};

/// Runs the programs against one database, as its operator would.
struct Site<'a> {
	pg: &'a IsolatedPostgres,
	database: String,
	directory: PathBuf,
}

impl Site<'_> {
	fn command(&self, program: &Path) -> Result<Command> {
		let mut path = self.pg.bin_dir().as_os_str().to_owned();
		path.push(":");
		path.push(std::env::var_os("PATH").context("PATH")?);
		let options = self.pg.options();
		let mut command = Command::new(program);
		command
			.env("PATH", path)
			.env("HOME", self.pg.root())
			.env("PGHOST", self.pg.socket_dir())
			.env("PGPORT", options.get_port().to_string())
			.env("PGUSER", options.get_username())
			.env_remove("PGOPTIONS");
		Ok(command)
	}

	/// What the command prints as JSON, or its error.
	fn sync(&self, root: &str, arguments: &[&str]) -> Result<Vec<Value>> {
		let program = Path::new(env!("CARGO_BIN_EXE_edda-galaxy-sync"));
		let volume = ["--disk-reserve-bytes", "1", "--database-volume"];
		let output = self
			.command(program)?
			.arg("--root")
			.arg(self.directory.join(root))
			.args(volume)
			.arg(&self.directory)
			.arg("--database-url")
			.arg(format!("postgresql:///{}", self.database))
			.args(arguments)
			.output()?;
		ensure!(
			output.status.success(),
			"{}",
			String::from_utf8_lossy(&output.stderr)
		);
		Ok(String::from_utf8(output.stdout)?
			.lines()
			.filter_map(|line| serde_json::from_str(line).ok())
			.collect())
	}

	fn backup(&self, action: &str, database: &str, bundle: &str) -> Result<()> {
		let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/galaxy-backup.py");
		let output = self
			.command(Path::new("python3"))?
			.arg(script)
			.args([action, "--database", database, "--bundle"])
			.arg(self.directory.join(bundle))
			.args(["--max-bytes", "16777216", "--timeout-seconds", "60"])
			.output()?;
		ensure!(
			output.status.success(),
			"{action}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		Ok(())
	}

	/// The reasons that a dry run gives. It never drops anything.
	fn missing(&self, bundle: Option<&str>) -> Result<Vec<String>> {
		let path = bundle.map(|bundle| self.directory.join(bundle));
		let mut arguments = vec!["drop-retained"];
		if let Some(path) = &path {
			arguments.extend(["--backup", path.to_str().context("bundle path")?]);
		}
		let report = self.sync("root", &arguments)?.remove(0);
		assert_eq!(report["dropped"], false);
		assert_eq!(report["tables"].as_array().map(Vec::len), Some(11));
		assert!(report["bytes"].as_i64() > Some(0));
		Ok(serde_json::from_value(report["missing"].clone())?)
	}

	fn create_root(&self, root: &str) -> Result<()> {
		self.sync(root, &["init"])?;
		self.sync(root, &["configure-scope", "--all"])?;
		let manifest = self.directory.join("manifest.json");
		let anchor = json!({"url": "https://example.invalid/full.gz", "bytes": 1, "sha256": null,
			"etag": "\"pin\"", "encoding": "gzip", "kind": "full",
			"coverage_start": "1970-01-01T00:00:00Z", "coverage_end": "1970-01-01T00:00:00Z"});
		std::fs::write(&manifest, anchor.to_string())?;
		let manifest = manifest.to_str().context("manifest path")?;
		let budget = [
			"configure-budget",
			"--manifest",
			manifest,
			"--disk-floor-only",
		];
		self.sync(root, &budget)?;
		Ok(())
	}
}

async fn run(db: &mut PgConnection, sql: &str) -> Result<()> {
	sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(db).await?;
	Ok(())
}

fn assert_reasons(found: &[String], expected: &[&str]) {
	assert_eq!(found.len(), expected.len(), "{found:#?}");
	for reason in expected {
		assert!(
			found.iter().any(|found| found.contains(reason)),
			"{reason}: {found:#?}"
		);
	}
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL command proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one database goes through every state"
)]
async fn the_tables_are_dropped_once_nothing_is_missing() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let directory = tempfile::tempdir()?;
	let site = Site {
		pg: &pg,
		database: database.name().to_owned(),
		directory: directory.path().to_owned(),
	};
	let mut db = database.connect().await?;
	site.create_root("root")?;
	site.create_root("other")?;
	site.sync("root", &["migrate"])?;
	run(
		&mut db,
		"INSERT INTO edda_galaxy.entity (world, kind, key, data)
			VALUES ('live', 'system', '1', '{}')",
	)
	.await?;

	assert_reasons(
		&site.missing(None)?,
		&[
			"still fills the retained tables",
			"not ready, or empty",
			"no --backup",
		],
	);
	assert!(site.sync("root", &["drop-retained", "--apply"]).is_err());

	edda_galaxy_store::install(&mut db).await?;
	let system = json!({"id64": 2_557_351_138_058_u64, "name": "Col 359 Sector IL-V c3-9",
		"date": "2026-12-10T12:00:00Z", "coords": {"x": -251.25, "y": 130.75, "z": 294.6875},
		"bodies": [], "stations": []});
	Writer::new(database.connect().await?)
		.await?
		.reports(vec![spansh::read(system.to_string().as_bytes())?])
		.await?;
	site.backup("backup", database.name(), "early")?;
	site.sync("root", &["configure-store", "typed"])?;
	assert_reasons(
		&site.missing(Some("early"))?,
		&["run copy-to-galaxy", "older than the change"],
	);
	site.sync("root", &["copy-to-galaxy"])?;
	assert_reasons(&site.missing(Some("none"))?, &["cannot read"]);

	site.backup("backup", database.name(), "stale")?;
	assert_reasons(&site.missing(Some("stale"))?, &[]);
	run(&mut db, "UPDATE edda_galaxy.entity SET key = '2'").await?;
	// The server counts a change up to a second later, or when its session ends.
	run(&mut db, "SELECT pg_stat_force_next_flush()").await?;
	assert_reasons(&site.missing(Some("stale"))?, &["entity was written since"]);

	site.backup("backup", database.name(), "bundle")?;
	// A root that still fills the tables keeps them, whatever this one does.
	run(
		&mut db,
		"INSERT INTO edda_galaxy.eddn_worker_status
				(host, root, scope_hash, ack, captured_through, started_at, updated_at)
			VALUES ('host', 'root', 'other', 0, 0, now(), now())",
	)
	.await?;
	assert_reasons(&site.missing(Some("bundle"))?, &["a worker still fills"]);
	run(&mut db, "DELETE FROM edda_galaxy.eddn_worker_status").await?;
	let elsewhere = pg.create_database().await?;
	site.backup("restore", elsewhere.name(), "bundle")?;
	site.backup("backup", elsewhere.name(), "elsewhere")?;
	assert_reasons(&site.missing(Some("elsewhere"))?, &["of another database"]);
	assert_reasons(&site.missing(Some("bundle"))?, &[]);

	let bundle = directory.path().join("bundle");
	let apply = [
		"drop-retained",
		"--backup",
		bundle.to_str().context("bundle path")?,
		"--apply",
	];
	let dump = bundle.join("galaxy.dump");
	let good = std::fs::read(&dump)?;
	let mut bad = good.clone();
	*bad.last_mut().context("empty dump")? ^= 1;
	std::fs::write(&dump, bad)?;
	let error = site.sync("root", &apply).unwrap_err().to_string();
	assert!(error.contains("does not match its checksum"), "{error}");
	assert!(!edda_galaxy::is_retained_dropped(&mut db).await?);
	std::fs::write(&dump, good)?;

	let report = site.sync("root", &apply)?.remove(0);
	assert_eq!(report["dropped"], true);
	assert!(edda_galaxy::is_retained_dropped(&mut db).await?);

	// Everything that a root with the typed tables runs goes on.
	let status = |root| -> Result<Value> {
		let lines = site.sync(root, &["status"])?;
		let line = lines.iter().find(|line| line["store"].is_string());
		line.cloned().context("status without the store")
	};
	for arguments in [
		&["migrate"][..],
		&["worker", "--once"],
		&["replay", "--apply"],
		&["status", "--spansh-coverage"],
		&["storage-report"],
		&["preflight", "--required-bytes", "1", "--reserve-bytes", "1"],
	] {
		site.sync("root", arguments)
			.with_context(|| arguments.join(" "))?;
	}
	let after = status("root")?;
	assert_eq!(
		(&after["store"], &after["retained_dropped"]),
		(&json!("typed"), &json!(true))
	);

	// What needs the tables says so, and status still works.
	let other = status("other")?;
	assert_eq!(
		(&other["store"], &other["retained_dropped"]),
		(&json!("retained"), &json!(true))
	);
	for (root, arguments) in [
		("root", &apply[..]),
		("root", &["configure-store", "retained"]),
		("root", &["copy-to-galaxy"]),
		("root", &["compare-galaxy"]),
		("other", &["worker", "--once"]),
		("other", &["replay", "--apply"]),
		("other", &["replay-footfall"]),
		("other", &["replay-organic-footfall"]),
		("other", &["purge", "--before", "2026-12-01T00:00:00Z"]),
		("other", &["compact-records"]),
		("other", &["backfill", "--extractor", "stations"]),
		("other", &["retry-rejected"]),
		(
			"other",
			&[
				"maintain",
				"--once",
				"--day-url",
				"http://127.0.0.1:1/day.gz",
				"--allow-loopback-http",
			],
		),
	] {
		let error = site.sync(root, arguments).unwrap_err().to_string();
		assert!(
			error.contains("were dropped from this database (migration 82)"),
			"{arguments:?}: {error}"
		);
	}

	// The way back is the backup, in a database of its own.
	let restored = pg.create_database().await?;
	site.backup("restore", restored.name(), "bundle")?;
	let mut copy = restored.connect().await?;
	edda_galaxy::migrate(&mut copy).await?;
	edda_galaxy::ensure_retained(&mut copy).await?;
	let key: String = sqlx::query_scalar("SELECT key FROM edda_galaxy.entity")
		.fetch_one(&mut copy)
		.await?;
	assert_eq!(key, "2");
	drop((db, copy));
	pg.stop().await
}
