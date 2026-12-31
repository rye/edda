use super::*;
use edd_test_support::TestDatabase;
use serde_json::json;

#[test]
fn coverage_reporting_cadence_and_forced_publication() {
	let start = Instant::now();
	let mut cadence = Cadence {
		progress: None,
		snapshot: start,
	};
	assert!(cadence.progress_due(start, false));
	assert!(cadence.progress_due(start, false)); // Due until a publication succeeds.
	cadence.progress = Some(start);
	assert!(!cadence.progress_due(start + Duration::from_secs(59), false));
	assert!(cadence.progress_due(start + Duration::from_secs(60), false));
	assert!(cadence.progress_due(start + Duration::from_secs(1), true));
	assert!(!cadence.snapshot_due(start + Duration::from_secs(599), false));
	assert!(cadence.snapshot_due(start + Duration::from_secs(600), false));
	assert!(cadence.snapshot_due(start + Duration::from_secs(1), true));
	cadence.snapshot = start + SNAPSHOT_INTERVAL;
	assert!(!cadence.snapshot_due(cadence.snapshot, false));
}

#[test]
fn coverage_reporting_reconnect_backoff() {
	let mut now = Instant::now();
	let mut retry = Retry::default();
	assert!(retry.ready(now));
	for delay in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600, 600] {
		retry.failed(now);
		let due = now + Duration::from_secs(delay);
		assert!(!retry.ready(due.checked_sub(Duration::from_millis(1)).unwrap()));
		assert!(retry.ready(due));
		now = due;
	}
	retry = Retry::default();
	assert!(retry.ready(now));
	retry.failed(now);
	assert!(retry.ready(now + Duration::from_secs(1)));
}

async fn fixture(address: Address, root: &Path) -> Result<Import> {
	let db = address.connect().await?;
	Ok(Import {
		key: ImportKey {
			root: root
				.canonicalize()?
				.to_str()
				.context("fixture root")?
				.to_owned(),
			scope_hash: "box".into(),
			source: "synthetic".into(),
		},
		config: Config::default(),
		total: 100,
		address: Some(address),
		db: Some(db),
		cadence: Cadence {
			progress: None,
			snapshot: Instant::now(),
		},
		retry: Retry::default(),
		database_size: None,
		tallies: Some(Tallies::new(None)),
		warned: false,
	})
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL test database"]
async fn coverage_reporting_postgres_import_progress_and_retention() -> Result<()> {
	#[cfg(unix)]
	let pg = edd_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	#[cfg(unix)]
	let database = pg.create_database().await?;
	#[cfg(not(unix))]
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;

	let root = tempfile::tempdir()?;
	let mut import = fixture(database.options().into(), root.path()).await?;
	let mut p = Progress {
		ordinal: 10,
		selected: 7,
		outside: 2,
		deferred: 1,
		skipped_future_patches: 3,
		..Progress::default()
	};
	import.publish(&p, Some(20), false).await;
	import.publish(&p, Some(21), false).await;
	// Throttle is durable across separate writers and forced at clean stop.
	import.cadence.progress = None;
	import.publish(&p, Some(21), false).await;
	import.publish(&p, Some(22), true).await;
	p.complete = true;
	import.publish(&p, Some(100), false).await;
	let rows: Vec<Value> = sqlx::query_scalar(
		"SELECT to_jsonb(p) FROM edda_galaxy.import_progress p ORDER BY observed_at",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(rows.len(), 3);
	assert_eq!(rows[0]["root"], import.key.root);
	assert_eq!(rows[0]["scope_hash"], "box");
	assert_eq!(rows[0]["source"], "synthetic");
	assert_eq!(rows[0]["ordinal"], 10);
	assert_eq!(rows[0]["selected"], 7);
	assert_eq!(rows[0]["outside"], 2);
	assert_eq!(rows[0]["deferred"], 1);
	assert_eq!(rows[0]["skipped_future_patches"], 3);
	assert_eq!(rows[0]["source_position"], 20);
	assert_eq!(rows[0]["source_total"], 100);
	assert!(rows[0]["root_total_bytes"].as_u64().unwrap() > 0);
	assert!(rows[0]["root_free_bytes"].is_number());
	assert!(rows[0]["database_volume_free_bytes"].is_null());
	assert!(rows[0]["database_bytes"].as_u64().unwrap() > 0);
	assert_eq!(rows[1]["source_position"], 22);
	assert_eq!(rows[2]["complete"], true);

	for ordinal in 11..=14 {
		p.ordinal = ordinal;
		import.spansh(&[json!({"coords":[1,2,3],"population":10})]);
		import.snapshot(&p).await?;
	}
	let ordinals: Vec<i64> =
		sqlx::query_scalar("SELECT ordinal FROM edda_galaxy.coverage_snapshot ORDER BY ordinal")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(ordinals, [12, 13, 14]);
	let continuations: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.coverage_import_categories")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(continuations, 3);
	let restored = import.resume(13).await?.context("restore coverage")?;
	assert_eq!(restored.snapshot().0["systems"], 3);
	assert!(import.resume(11).await?.is_none());
	let mut resumed = import.resume(16).await?.context("restore with gap")?;
	assert_eq!(resumed.resumed_gap_ordinals, 2);
	resumed.spansh(&json!({"coords":[0,0,0]}));
	assert_eq!(resumed.snapshot().0["resumed_gap_ordinals"], 2);
	Ok(())
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL test database"]
async fn coverage_reporting_postgres_reconnect_preserves_tallies() -> Result<()> {
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let root = tempfile::tempdir()?;
	let mut import = fixture(database.options().into(), root.path()).await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(import.db.as_mut().context("reporting connection")?)
		.await?;
	let terminated: bool = sqlx::query_scalar(
		"SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
		WHERE datname=current_database() AND pid=$1",
	)
	.bind(pid)
	.fetch_one(&mut db)
	.await?;
	assert!(terminated);

	let record = json!({"coords":[1,2,3]});
	import.spansh(std::slice::from_ref(&record));
	let mut p = Progress {
		ordinal: 1,
		selected: 1,
		..Progress::default()
	};
	import.publish(&p, None, false).await;
	assert!(import.db.is_none());
	assert!(import.warned);
	let next = import.retry.next.context("scheduled reconnect")?;
	p.ordinal = 2;
	p.selected = 2;
	p.complete = true;
	import.spansh(&[record]);
	// Even forced samples honor backoff. An unavailable size sample also
	// allows the recovered publication to commit with NULL database_bytes.
	import.database_size = Some((next, None));
	import
		.publish_at(
			&p,
			Some(100),
			false,
			next.checked_sub(Duration::from_millis(1)).unwrap(),
		)
		.await;
	assert!(import.db.is_none());
	import.publish_at(&p, Some(100), false, next).await;
	assert!(import.db.is_some());
	assert!(!import.warned);
	assert!(import.retry.next.is_none());
	let progress: (i64, bool, Option<i64>) =
		sqlx::query_as("SELECT ordinal, complete, database_bytes FROM edda_galaxy.import_progress")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(progress, (2, true, None));
	let data: Value = sqlx::query_scalar(
		"SELECT data FROM edda_galaxy.coverage_snapshot WHERE ordinal=2 AND complete",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(data["systems"], 2);
	Ok(())
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL test database"]
async fn coverage_reporting_postgres_missing_tables_disable_writes() -> Result<()> {
	let database = TestDatabase::create().await?;
	let root = tempfile::tempdir()?;
	let mut import = fixture(database.options().into(), root.path()).await?;
	import.publish(&Progress::default(), None, false).await;
	assert!(import.db.is_none());
	assert!(import.tallies.is_none());
	assert!(import.config.missing.load(Ordering::Relaxed));
	import
		.publish(
			&Progress {
				complete: true,
				..Progress::default()
			},
			None,
			true,
		)
		.await;
	Ok(())
}
