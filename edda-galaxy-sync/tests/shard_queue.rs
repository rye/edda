use anyhow::{Context, Result, ensure};
use edda_galaxy_sync::split::{Input, Manifest, Policy, split};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	fs,
	io::Write,
	num::NonZeroU64,
	path::{Path, PathBuf},
	process::Stdio,
	time::Duration,
};
use tokio::process::Command;

struct Fixture {
	root: PathBuf,
	inbox: PathBuf,
	source: PathBuf,
	source_manifest: PathBuf,
	manifest: Manifest,
}

impl Fixture {
	async fn new(dir: &Path, name: &str, records: Vec<Value>, size: u64) -> Result<Self> {
		let root = dir.join(name);
		fs::create_dir(&root)?;
		let source = root.join("source.gz");
		let mut gzip = GzEncoder::new(fs::File::create(&source)?, Compression::fast());
		gzip.write_all(&serde_json::to_vec(&records)?)?;
		let bytes = gzip.finish()?.metadata()?.len();
		let source_manifest = root.join("source.json");
		fs::write(
			&source_manifest,
			serde_json::to_vec(&json!({
				"url":"https://example.invalid/fixture.json.gz", "kind":"full", "encoding":"gzip",
				"bytes":bytes, "etag":"\"fixture\"", "coverage_start":"2024-01-01T00:00:00Z",
				"coverage_end":"2024-01-31T00:00:00Z"
			}))?,
		)?;
		let inbox = root.join("inbox");
		let (split_source, split_inbox) = (source.clone(), inbox.clone());
		let manifest = tokio::task::spawn_blocking(move || {
			split(
				&Input::Local(split_source),
				&split_inbox,
				"full",
				Policy {
					systems: NonZeroU64::new(size),
					index_systems: false,
					zstd_level: 3,
				},
				1,
				0,
			)
		})
		.await??;
		Ok(Self {
			root,
			inbox,
			source,
			source_manifest,
			manifest,
		})
	}

	fn command(&self, db: &IsolatedDatabase) -> Result<Command> {
		let options = db.options();
		let mut url = reqwest::Url::parse("postgresql://localhost")?;
		url.set_username(options.get_username())
			.map_err(|()| anyhow::anyhow!("fixture username"))?;
		url.set_port(Some(options.get_port()))
			.map_err(|()| anyhow::anyhow!("fixture port"))?;
		url.set_path(db.name());
		url.query_pairs_mut()
			.append_pair("host", options.get_host())
			.append_pair("sslmode", "disable");
		let mut cmd = Command::new(env!("CARGO_BIN_EXE_edda-galaxy-sync"));
		cmd.env_clear()
			.env("DATABASE_URL", url.as_str())
			.args(["--root"])
			.arg(&self.root)
			.args(["--database-volume"])
			.arg(&self.root)
			.args(["--disk-reserve-bytes", "1"])
			.kill_on_drop(true);
		Ok(cmd)
	}

	async fn setup(&self, db: &IsolatedDatabase) -> Result<()> {
		success(self.command(db)?.arg("init")).await?;
		success(self.command(db)?.args(["configure-scope", "--all"])).await?;
		success(self.command(db)?.arg("migrate")).await?;
		success(
			self.command(db)?
				.args(["configure-budget", "--disk-floor-only", "--manifest"])
				.arg(&self.source_manifest),
		)
		.await?;
		Ok(())
	}

	fn consume(&self, db: &IsolatedDatabase) -> Result<Command> {
		let mut cmd = self.command(db)?;
		cmd.args(["import-shards", "--manifest"])
			.arg(self.inbox.join("manifest.json"))
			.arg("--inbox")
			.arg(&self.inbox);
		Ok(cmd)
	}

	fn shard(&self, index: usize) -> PathBuf {
		self.inbox.join(&self.manifest.shards[index].file)
	}
}

async fn success(cmd: &mut Command) -> Result<Vec<u8>> {
	let output = tokio::time::timeout(Duration::from_secs(45), cmd.output()).await??;
	ensure!(
		output.status.success(),
		"{:?}: {}",
		cmd.as_std(),
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(output.stdout)
}

fn observation(id: u64, day: u64) -> Value {
	let stamp = format!("2024-01-{day:02}T00:00:00Z");
	let mut value = json!({
		"id64":id, "name":format!("system-{id}-{day}"), "date":stamp,
		"coords":{"x":day,"y":1,"z":2},
		"bodies":[{"bodyId":1,"name":format!("body-{day}"),"updateTime":stamp}],
		"stations":[{"id":id,"marketId":id,"name":format!("port-{day}"),"updateTime":stamp,
			"market":{"updateTime":stamp,"commodities":[{"name":"Gold","supply":day,"buyPrice":10}]}
		}]
	});
	if day == 1 {
		value["legacyField"] = json!("retained");
	}
	value
}

async fn snapshot(db: &mut PgConnection) -> Result<Value> {
	let entities: Vec<Value> = sqlx::query_scalar(
		"SELECT jsonb_build_array(world,kind,key,data) FROM edda_galaxy.entity ORDER BY world,kind,key",
	)
	.fetch_all(&mut *db)
	.await?;
	let evidence: Vec<Value> = sqlx::query_scalar(
		"SELECT jsonb_build_array(hash,observed_at,refs) FROM edda_galaxy.evidence ORDER BY hash",
	)
	.fetch_all(&mut *db)
	.await?;
	let addresses: Vec<String> = sqlx::query_scalar(
		"SELECT address FROM edda_galaxy.system_record_location ORDER BY address",
	)
	.fetch_all(&mut *db)
	.await?;
	let mut systems = Vec::new();
	for address in addresses {
		systems.push(edda_galaxy::read_system(db, address.parse()?).await?);
	}
	Ok(json!({"entities":entities,"evidence":evidence,"systems":systems}))
}

#[tokio::test]
#[ignore = "starts one isolated PostgreSQL fixture"]
async fn forward_and_reverse_inbox_match_unsplit_observations() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let dir = tempfile::tempdir()?;
	let records: Vec<_> = [1, 3, 2]
		.into_iter()
		.flat_map(|day| (1..=64).map(move |id| observation(id, day)))
		.collect();
	let mut expected = None;
	for (name, reverse) in [("unsplit", false), ("forward", false), ("reverse", true)] {
		let fixture = Fixture::new(dir.path(), name, records.clone(), 64).await?;
		let db = pg.create_database().await?;
		fixture.setup(&db).await?;
		if name == "unsplit" {
			success(
				fixture
					.command(&db)?
					.args(["adopt", "--manifest"])
					.arg(&fixture.source_manifest)
					.arg("--input")
					.arg(&fixture.source),
			)
			.await?;
			success(
				fixture
					.command(&db)?
					.args(["import", "--manifest"])
					.arg(&fixture.source_manifest),
			)
			.await?;
		} else {
			let mut cmd = fixture.consume(&db)?;
			if reverse {
				cmd.arg("--reverse");
			}
			let summary: Value = serde_json::from_slice(&success(&mut cmd).await?)?;
			assert_eq!(summary["done"], 3);
			assert_eq!(summary["complete"], true);
			for index in 0..3 {
				assert!(!fixture.shard(index).exists());
			}
			assert!(!fixture.root.join("spansh-coverage.json").exists());
		}
		let mut conn = db.connect().await?;
		let state = snapshot(&mut conn).await?;
		if let Some(expected) = &expected {
			assert_eq!(&state, expected, "{name}");
		} else {
			let system = edda_galaxy::read_system(&mut conn, 1)
				.await?
				.context("missing system")?;
			assert_eq!(system["name"], "system-1-3");
			assert_eq!(system["bodies"][0]["name"], "body-3");
			assert_eq!(
				system["stations"][0]["market"]["commodities"][0]["supply"],
				3
			);
			assert_eq!(system["legacyField"], "retained");
			expected = Some(state);
		}
	}

	// Separate open publications may write simultaneously. Each has its own
	// queue ledger and all writers use the normal Spansh reconciliation path.
	let parallel = pg.create_database().await?;
	let mut fixtures = Vec::new();
	for (index, group) in records.chunks(64).enumerate() {
		let fixture =
			Fixture::new(dir.path(), &format!("parallel-{index}"), group.to_vec(), 64).await?;
		fixture.setup(&parallel).await?;
		fixtures.push(fixture);
	}
	let mut first = fixtures[0].consume(&parallel)?;
	let mut second = fixtures[1].consume(&parallel)?;
	let mut third = fixtures[2].consume(&parallel)?;
	tokio::try_join!(
		success(&mut first),
		success(&mut second),
		success(&mut third)
	)?;
	assert_eq!(
		snapshot(&mut parallel.connect().await?).await?,
		expected.unwrap()
	);
	pg.assert_storage_bound()?;
	Ok(())
}

async fn progress(db: &mut PgConnection) -> Result<(i64, bool, bool)> {
	Ok(sqlx::query_as(
		"SELECT (progress->>'ordinal')::bigint, (progress->>'complete')::boolean, failed
		 FROM edda_galaxy.shard_import WHERE shard=1",
	)
	.fetch_one(db)
	.await?)
}

#[tokio::test]
#[ignore = "starts one isolated PostgreSQL fixture"]
async fn replayed_shard_persists_skip_count() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let dir = tempfile::tempdir()?;
	let records = (1..=64)
		.chain(1..=64)
		.map(|address| observation(address, 1))
		.collect();
	let fixture = Fixture::new(dir.path(), "replay", records, 64).await?;
	let database = pg.create_database().await?;
	fixture.setup(&database).await?;
	success(&mut fixture.consume(&database)?).await?;
	let mut db = database.connect().await?;
	let checkpoints: Vec<(i64, i64, bool)> = sqlx::query_as(
		"SELECT (progress->>'ordinal')::bigint, (progress->>'skipped_identical')::bigint,
		        (progress->>'complete')::boolean FROM edda_galaxy.shard_import ORDER BY shard",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(checkpoints, [(64, 0, true), (64, 64, true)]);
	let systems: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.system_record_location")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(systems, 64);
	pg.assert_storage_bound()?;
	Ok(())
}

async fn wait_for_gate(db: &mut PgConnection, waiting: bool) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(20), async {
		loop {
			let exists: bool = sqlx::query_scalar(
				"SELECT EXISTS(SELECT 1 FROM pg_locks
				 WHERE locktype='advisory' AND classid=0 AND objid=137001 AND NOT granted)",
			)
			.fetch_one(&mut *db)
			.await?;
			if exists == waiting {
				return Ok::<(), anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(30)).await;
		}
	})
	.await?
}

async fn hold_second_checkpoint(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(
		"
		CREATE FUNCTION hold_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN
			IF (OLD.progress->>'ordinal')::bigint > 0
			   AND (NEW.progress->>'ordinal')::bigint > (OLD.progress->>'ordinal')::bigint THEN
				PERFORM pg_advisory_xact_lock(137001);
			END IF;
			RETURN NEW;
		END $$;
		CREATE TRIGGER hold_checkpoint BEFORE UPDATE ON edda_galaxy.shard_import
			FOR EACH ROW EXECUTE FUNCTION hold_checkpoint();
		SELECT pg_advisory_lock(137001);
	",
	)
	.execute(db)
	.await?;
	Ok(())
}

#[tokio::test]
#[ignore = "starts one isolated PostgreSQL fixture and kills its importer child"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture walks verification, commit control, deletion and resume in order"
)]
async fn verification_and_commit_control_deletion_and_resume() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let dir = tempfile::tempdir()?;
	let fixture = Fixture::new(
		dir.path(),
		"resume",
		(1..=321).map(|id| observation(id, 1)).collect(),
		320,
	)
	.await?;
	let db = pg.create_database().await?;
	fixture.setup(&db).await?;
	let mut conn = db.connect().await?;
	let shard = fixture.shard(0);
	let original = fs::read(&shard)?;
	let first_bytes = original.len().to_string();

	let budget = fixture.root.join("storage-budget.json");
	let disk_floor = fs::read(&budget)?;
	fs::write(&budget, br#"{"ceiling_bytes":4294967296}"#)?;
	let output = fixture.consume(&db)?.output().await?;
	assert!(!output.status.success(), "{output:?}");
	assert!(
		String::from_utf8_lossy(&output.stderr)
			.contains("requires configure-budget --disk-floor-only")
	);
	fs::write(&budget, disk_floor)?;

	// A same-size corruption remains in the inbox, with no rows or ordinal applied.
	let mut corrupt = original.clone();
	let middle = corrupt.len() / 2;
	corrupt[middle] ^= 1;
	fs::write(&shard, &corrupt)?;
	let output = fixture
		.consume(&db)?
		.args(["--max-bytes", &first_bytes])
		.output()
		.await?;
	assert!(!output.status.success(), "{output:?}");
	assert_eq!(fs::read(&shard)?, corrupt);
	assert_eq!(progress(&mut conn).await?, (0, false, true));
	assert!(edda_galaxy::read_system(&mut conn, 1).await?.is_none());
	let summary: Value =
		serde_json::from_slice(&success(fixture.consume(&db)?.arg("--status")).await?)?;
	assert_eq!(summary["failed"], 1);
	// The budget fits either shard individually. Corruption in the first shard
	// leaves enough allowance for the second shard to commit.
	assert_eq!(summary["done"], 1);
	assert!(!fixture.shard(1).exists());
	fs::write(&shard, &original)?;

	// Use the existing stop marker and verify that import can resume once cleared.
	let marker = fixture.root.join("disk-floor.stop");
	fs::write(&marker, [])?;
	let output = fixture.consume(&db)?.output().await?;
	assert!(!output.status.success(), "{output:?}");
	assert!(String::from_utf8_lossy(&output.stderr).contains("disk-floor stop marker"));
	assert_eq!(progress(&mut conn).await?, (0, false, true));
	fs::remove_file(marker)?;

	sqlx::raw_sql(
		"
		CREATE FUNCTION reject_write() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN RAISE EXCEPTION 'fixture write unavailable'; END $$;
		CREATE TRIGGER reject_write BEFORE INSERT ON edda_galaxy.evidence
			FOR EACH ROW EXECUTE FUNCTION reject_write();
	",
	)
	.execute(&mut conn)
	.await?;
	let output = fixture.consume(&db)?.output().await?;
	assert!(!output.status.success(), "{output:?}");
	assert!(String::from_utf8_lossy(&output.stderr).contains("fixture write unavailable"));
	assert_eq!(progress(&mut conn).await?, (0, false, false));
	sqlx::query("DROP TRIGGER reject_write ON edda_galaxy.evidence")
		.execute(&mut conn)
		.await?;

	// Block publication of the second group inside its row-write transaction.
	hold_second_checkpoint(&mut conn).await?;
	let mut child = fixture
		.consume(&db)?
		.args(["--max-bytes", &first_bytes])
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()?;
	wait_for_gate(&mut conn, true).await?;
	let (ordinal, complete, failed) = progress(&mut conn).await?;
	assert!(ordinal > 0 && ordinal < 320 && !complete && !failed);
	let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.system_record_location")
		.fetch_one(&mut conn)
		.await?;
	assert_eq!(rows, ordinal + 1);
	assert!(shard.exists());
	let summary: Value =
		serde_json::from_slice(&success(fixture.consume(&db)?.arg("--status")).await?)?;
	assert_eq!(summary["in_progress"], 1);
	child.kill().await?;
	sqlx::raw_sql(
		"
		SELECT pg_advisory_unlock(137001);
		DROP TRIGGER hold_checkpoint ON edda_galaxy.shard_import;
		CREATE FUNCTION reject_replay() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN
			IF EXISTS (SELECT 1 FROM edda_galaxy.evidence WHERE hash=NEW.hash) THEN
				RAISE EXCEPTION 'attempt to replay an already committed observation';
			END IF;
			RETURN NEW;
		END $$;
		CREATE TRIGGER reject_replay BEFORE INSERT ON edda_galaxy.evidence
			FOR EACH ROW EXECUTE FUNCTION reject_replay();
	",
	)
	.execute(&mut conn)
	.await?;

	let summary: Value = serde_json::from_slice(
		&success(fixture.consume(&db)?.args(["--max-bytes", &first_bytes])).await?,
	)?;
	assert_eq!(summary["done"], 2);
	assert_eq!(summary["pending"], 0);
	assert_eq!(progress(&mut conn).await?, (320, true, false));
	assert!(!shard.exists());
	assert!(!fixture.shard(1).exists());

	fs::write(&shard, &corrupt)?;
	let summary: Value =
		serde_json::from_slice(&success(fixture.consume(&db)?.arg("--status")).await?)?;
	assert_eq!(
		summary["foreign_files"],
		json!([fixture.manifest.shards[0].file])
	);
	assert_eq!(summary["failed"], 0);
	assert_eq!(fs::read(&shard)?, corrupt);

	// Restore the file to reproduce the state after commit and before unlink.
	fs::write(&shard, original)?;
	let summary: Value =
		serde_json::from_slice(&success(fixture.consume(&db)?.args(["--max-bytes", "0"])).await?)?;
	assert_eq!(summary["done"], 2);
	assert_eq!(summary["foreign_files"], json!([]));
	assert!(!shard.exists() && !fixture.shard(1).exists());
	assert_eq!(progress(&mut conn).await?, (320, true, false));
	let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.system_record_location")
		.fetch_one(&mut conn)
		.await?;
	assert_eq!(rows, 321);
	pg.assert_storage_bound()?;
	Ok(())
}

async fn rejection_counts(db: &mut PgConnection) -> Result<(i64, i64)> {
	Ok(sqlx::query_as(
		"SELECT (progress->>'skipped_future_patches')::bigint,
		        (progress->>'dropped_older_fields')::bigint
		 FROM edda_galaxy.shard_import WHERE shard=1",
	)
	.fetch_one(db)
	.await?)
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "starts one isolated PostgreSQL fixture and interrupts its importer child"]
async fn shard_resume_preserves_both_rejection_counters_after_sigterm() -> Result<()> {
	use tokio::io::{AsyncBufReadExt, BufReader};

	let pg = IsolatedPostgres::start().await?;
	let dir = tempfile::tempdir()?;
	let records = (1..=640)
		.map(|id| {
			let mut record = observation(id, 1);
			if id == 2 || id == 640 {
				record["date"] = json!("2999-01-01T00:00:00Z");
			}
			record
		})
		.collect();
	let fixture = Fixture::new(dir.path(), "rejections", records, 640).await?;
	let original = fs::read(fixture.shard(0))?;
	let newer = [observation(1, 3), observation(639, 3)];

	let uninterrupted = pg.create_database().await?;
	fixture.setup(&uninterrupted).await?;
	let mut oracle = uninterrupted.connect().await?;
	edda_galaxy::ingest_spansh_chunk(&mut oracle, &newer, "newer").await?;
	success(&mut fixture.consume(&uninterrupted)?).await?;
	let expected = rejection_counts(&mut oracle).await?;
	drop(oracle);
	fs::write(fixture.shard(0), original)?;

	let interrupted = pg.create_database().await?;
	fixture.setup(&interrupted).await?;
	let mut conn = interrupted.connect().await?;
	edda_galaxy::ingest_spansh_chunk(&mut conn, &newer, "newer").await?;
	hold_second_checkpoint(&mut conn).await?;
	let mut child = fixture
		.consume(&interrupted)?
		.stdout(Stdio::null())
		.stderr(Stdio::piped())
		.spawn()?;
	let mut stderr =
		BufReader::new(child.stderr.take().context("missing importer stderr")?).lines();
	wait_for_gate(&mut conn, true).await?;
	let before = rejection_counts(&mut conn).await?;
	assert!(before.0 > 0 && before.1 > 0, "{before:?}");

	let pid = i32::try_from(child.id().context("missing importer PID")?)?;
	// SAFETY: this PID belongs to the fixture's own importer child.
	ensure!(
		unsafe { libc::kill(pid, libc::SIGTERM) } == 0,
		"signal importer"
	);
	tokio::time::timeout(Duration::from_secs(20), async {
		while let Some(line) = stderr.next_line().await? {
			if line.contains("Import shutdown requested") {
				return Ok(());
			}
		}
		anyhow::bail!("importer exited without acknowledging SIGTERM");
	})
	.await??;
	sqlx::query("SELECT pg_advisory_unlock(137001)")
		.execute(&mut conn)
		.await?;
	let exit = tokio::time::timeout(Duration::from_secs(30), child.wait()).await??;
	assert_eq!(exit.code(), Some(130));
	let (ordinal, complete, failed) = progress(&mut conn).await?;
	assert!(ordinal > 0 && ordinal < 640 && !complete && !failed);
	let saved = rejection_counts(&mut conn).await?;
	assert!(saved.0 >= before.0 && saved.1 >= before.1);
	assert!(
		saved.0 < expected.0 && saved.1 < expected.1,
		"{saved:?} vs {expected:?}"
	);
	assert!(fixture.shard(0).exists());

	sqlx::query("DROP TRIGGER hold_checkpoint ON edda_galaxy.shard_import")
		.execute(&mut conn)
		.await?;
	success(&mut fixture.consume(&interrupted)?).await?;
	assert_eq!(progress(&mut conn).await?, (640, true, false));
	assert_eq!(rejection_counts(&mut conn).await?, expected);
	assert!(!fixture.shard(0).exists());
	pg.assert_storage_bound()?;
	Ok(())
}
