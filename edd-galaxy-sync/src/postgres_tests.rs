use crate::{
	artifact_kind::ArtifactKind,
	budget,
	capture::{budgeted_capture, guarded_listen},
	database,
	download::{self, Artifact},
	eddn_status,
	encoding::Encoding,
	guard::ResourceGuard,
	import::Progress,
	init,
	interrupt::{import_interrupted, import_signals},
	reporting,
	scope::{self, configure_scope},
	spansh_chain::MonthMode,
	typed_tests::{self, Fixture, jump},
};
#[cfg(unix)]
use crate::{
	maintenance::cycle::{MaintenancePolicy, MaintenanceSnapshot, maintain_snapshot},
	typed_tests::{address, record},
};
use anyhow::{Context, Result, ensure};
use edd_eddn::{
	outcomes::Ledger,
	spool,
	storage::{self, load, lock},
};
use edd_galaxy::storage_limit::StorageLimit;
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Connection as _;
#[cfg(unix)]
use std::fs::File;
use std::{fs, path::Path, time::Duration};

#[cfg(unix)]
#[tokio::test]
#[ignore = "explicit owned PostgreSQL fixture proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture proves signal handling and checkpoint publication in order"
)]
async fn maintenance_sigterm_checkpoint() -> Result<()> {
	const FIXTURE_CHILD: &str = "EDDINGTON_MAINTENANCE_SIGNAL_FIXTURE_CHILD";
	const WAIT: Duration = Duration::from_secs(90);
	let Ok(fixture_url) = std::env::var(FIXTURE_CHILD) else {
		let mut pg = IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let options = database.options();
		let mut socket_url = reqwest::Url::parse("postgresql:///postgres")?;
		socket_url.set_path(database.name());
		socket_url
			.query_pairs_mut()
			.append_pair(
				"host",
				pg.socket_dir().to_str().context("fixture socket path")?,
			)
			.append_pair("port", &options.get_port().to_string())
			.append_pair("user", options.get_username());

		// Isolate the process-wide signal handlers from other Rust tests.
		let output = tokio::time::timeout(
			WAIT * 3,
			tokio::process::Command::new(std::env::current_exe()?)
				.args([
					"--exact",
					"postgres_tests::maintenance_sigterm_checkpoint",
					"--ignored",
					"--nocapture",
				])
				.env(FIXTURE_CHILD, socket_url.as_str())
				.kill_on_drop(true)
				.output(),
		)
		.await??;
		ensure!(
			output.status.success(),
			"{}\n{}",
			String::from_utf8_lossy(&output.stdout),
			String::from_utf8_lossy(&output.stderr)
		);
		return pg.stop().await;
	};

	let options: sqlx::postgres::PgConnectOptions = fixture_url.parse()?;
	let socket = options
		.get_socket()
		.context("fixture Unix socket")?
		.canonicalize()?;
	let fixture_root = socket.parent().context("fixture socket parent")?;
	ensure!(
		options
			.get_database()
			.is_some_and(|name| name.starts_with("edd_test_"))
			&& socket.file_name().is_some_and(|name| name == "s")
			&& fixture_root.parent() == Some(Path::new("/tmp").canonicalize()?.as_path())
			&& fixture_root
				.file_name()
				.is_some_and(|name| name.to_string_lossy().starts_with("edd-pg-")),
		"expected an isolated PostgreSQL fixture"
	);
	let url = Some(fixture_url);
	let mut db = database::connect(url.as_deref()).await?;
	let data_dir: String = sqlx::query_scalar("SHOW data_directory")
		.fetch_one(&mut db)
		.await?;
	ensure!(
		Path::new(&data_dir).canonicalize()? == fixture_root.join("data"),
		"unexpected fixture data directory"
	);
	database::schema::migrate(&mut db).await?;
	let directory = tempfile::tempdir()?;
	let root = directory.path();
	init(root)?;
	configure_scope(root)?;
	let source = root.join("fixture.json.gz");
	let mut encoder =
		flate2::write::GzEncoder::new(File::create(&source)?, flate2::Compression::fast());
	let records: Vec<_> = (1..=2_500)
		.map(|number| record(number, "2025-01-01T00:00:00Z", 1_000))
		.collect();
	serde_json::to_writer(&mut encoder, &records)?;
	encoder.finish()?;
	let artifact = Artifact {
		url: "https://example.invalid/fixture.json.gz".into(),
		bytes: source.metadata()?.len(),
		sha256: None,
		etag: "\"fixture\"".into(),
		encoding: Encoding::Gzip,
		kind: ArtifactKind::Full,
		coverage_start: chrono::DateTime::UNIX_EPOCH,
		coverage_end: chrono::Utc::now(),
	};
	download::adopt(root, &artifact, &source)?;
	let guard = ResourceGuard {
		root: root.into(),
		database_volume: None,
		reserve: 0,
		reporting: reporting::Config::default(),
		fence: None,
		hosted: false,
	};
	// The second of three merges waits here.
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"CREATE FUNCTION public.maintenance_gate() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN PERFORM pg_advisory_xact_lock(144); RETURN NEW; END $$;
		CREATE TRIGGER maintenance_gate BEFORE INSERT ON galaxy.system FOR EACH ROW
			WHEN (NEW.address = {}) EXECUTE FUNCTION public.maintenance_gate();
		SELECT pg_advisory_lock(144)",
		address(1_500)
	)))
	.execute(&mut db)
	.await?;

	let acknowledged = tokio::sync::Notify::new();
	let signal = import_signals()?;
	let shutdown = async {
		signal.await?;
		acknowledged.notify_one();
		Ok(())
	};
	tokio::pin!(shutdown);
	let mut retirements = Vec::new();
	let cycle = maintain_snapshot(
		root,
		url.as_deref(),
		16 * 1024 * 1024,
		&guard,
		shutdown,
		&mut retirements,
		async |_| {
			Ok(MaintenanceSnapshot::Ready {
				artifact: artifact.clone(),
				policy: MaintenancePolicy {
					allow_full: false,
					month_mode: MonthMode::Normal,
					loopback: true,
					retain_completed_per_tier: 1,
					is_requested: false,
				},
				reserve: 0,
			})
		},
	);
	let interrupt = async {
		loop {
			let waiting: bool = sqlx::query_scalar(
				"SELECT EXISTS (SELECT FROM pg_locks WHERE locktype = 'advisory' AND \
				objid = 144 AND NOT granted)",
			)
			.fetch_one(&mut db)
			.await?;
			if waiting {
				break;
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		// This test runs in a process of its own, with its own signal handlers.
		edd_test_support::signal(Some(std::process::id()), libc::SIGTERM)?;
		acknowledged.notified().await;
		sqlx::query("SELECT pg_advisory_unlock(144)")
			.execute(&mut db)
			.await?;
		Ok::<_, anyhow::Error>(())
	};
	let (result, sent) = Box::pin(tokio::time::timeout(WAIT, async {
		tokio::join!(cycle, interrupt)
	}))
	.await?;
	sent?;
	let error = result.expect_err("SIGTERM must interrupt the maintenance import");
	ensure!(import_interrupted(&error), "{error:#}");
	let committed: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
		.fetch_one(&mut db)
		.await?;
	let path = root.join("imports").join(format!(
		"{}-{}.json",
		artifact.id(),
		scope::Scope::ALL.intake()
	));
	let progress: Progress = load(&path)?;
	assert_eq!((progress.ordinal, committed), (2_000, 2_000));
	assert!(!progress.complete);
	Ok(())
}

/// Merges commit without waiting for the disk, so the ACK has to.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn the_worker_flushes_the_wal_before_it_acknowledges() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	sqlx::raw_sql(
		"CREATE TABLE public.mark (
			lsn pg_lsn DEFAULT pg_current_wal_insert_lsn(),
			mode text DEFAULT current_setting('synchronous_commit'));
		CREATE FUNCTION public.mark() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN INSERT INTO public.mark DEFAULT VALUES; RETURN NEW; END $$;
		CREATE TRIGGER mark BEFORE INSERT ON galaxy.system
			FOR EACH ROW EXECUTE FUNCTION public.mark()",
	)
	.execute(&mut fixture.db)
	.await?;
	for number in 1..=3 {
		fixture.push(&jump(number, "2026-12-10T12:00:00Z", 1_000))?;
		fixture.drain().await?;
		assert_eq!(storage::ack(fixture.root())?, number);
		let state: Value = load(&fixture.root().join("worker-state.json"))?;
		assert_eq!(state["processed_through"], number);
		let flushed = state["wal_flushed_lsn"]
			.as_str()
			.context("WAL flush position")?;
		let (marks, is_covered): (i64, bool) = sqlx::query_as(
			"SELECT count(*), bool_and(mode = 'off' AND lsn < $1::pg_lsn
				AND $1::pg_lsn <= pg_current_wal_flush_lsn()) FROM public.mark",
		)
		.bind(flushed)
		.fetch_one(&mut fixture.db)
		.await?;
		assert_eq!((u64::try_from(marks)?, is_covered), (number, true));
	}
	drop(fixture);
	pg.stop().await
}

/// A backend writes WAL for its own transaction only when its commit waits
/// for a flush; asynchronous commits leave the write to the WAL writer.
/// Counting client-backend WAL writes (PostgreSQL 18+ `pg_stat_io`) across
/// [`database::flush_wal`] therefore distinguishes a real synchronous
/// barrier from one PostgreSQL silently commits asynchronously, which the
/// flush-position comparison alone cannot do reliably.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn flush_wal_makes_the_backend_flush_wal_itself() -> Result<()> {
	// Statistics reach shared memory when the backend goes idle after a
	// forced flush; each read runs as a separate statement afterwards.
	async fn backend_wal_writes(conn: &mut sqlx::PgConnection) -> Result<i64> {
		sqlx::query("SELECT pg_catalog.pg_stat_force_next_flush()")
			.execute(&mut *conn)
			.await?;
		Ok(sqlx::query_scalar(
			"SELECT COALESCE(sum(writes), 0)::bigint FROM pg_catalog.pg_stat_io \
			 WHERE backend_type = 'client backend' AND object = 'wal'",
		)
		.fetch_one(&mut *conn)
		.await?)
	}
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let database = pg.create_database().await?;
	let mut conn = database.connect().await?;
	let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::int")
		.fetch_one(&mut conn)
		.await?;
	if version < 180_000 {
		eprintln!("skipped: WAL rows in pg_stat_io need PostgreSQL 18 (server {version})");
		return Ok(());
	}
	sqlx::raw_sql("CREATE TABLE public.async_mark(n int); SET synchronous_commit = off;")
		.execute(&mut conn)
		.await?;
	let start = backend_wal_writes(&mut conn).await?;
	// Control: asynchronous commits, with and without WAL, are not flushed
	// by this backend, so the counter can tell the two cases apart.
	for _ in 0..3 {
		sqlx::query("INSERT INTO public.async_mark VALUES (1)")
			.execute(&mut conn)
			.await?;
		let mut tx = conn.begin().await?;
		sqlx::query("SELECT pg_catalog.pg_current_xact_id()")
			.execute(&mut *tx)
			.await?;
		tx.commit().await?;
	}
	let after_async = backend_wal_writes(&mut conn).await?;
	assert_eq!(
		after_async, start,
		"asynchronous commits wrote WAL from the backend"
	);
	for round in 1..=3 {
		let before = backend_wal_writes(&mut conn).await?;
		let _flushed = database::flush_wal(&mut conn).await?;
		let after = backend_wal_writes(&mut conn).await?;
		assert!(
			after > before,
			"barrier {round} did not flush WAL from the backend ({before} -> {after})"
		);
	}
	let mode: String = sqlx::query_scalar("SHOW synchronous_commit")
		.fetch_one(&mut conn)
		.await?;
	assert_eq!(
		mode, "off",
		"the barrier's setting must stay transaction-local"
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_full_budget_stops_capture_and_merging() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let url = Some(fixture.url.clone());
	let source = root.join("source.gz");
	fs::write(&source, [0; 4096])?;
	let anchor = budget::tests::anchor(118_495_356_573);
	let configure = |margin| {
		let source = Some(source.clone());
		budget::configure(
			&root,
			&anchor,
			vec![],
			margin,
			source,
			StorageLimit::default(),
		)
	};
	configure(0)?;
	fixture.push(&jump(1, "2026-12-10T12:00:00Z", 1_000))?;
	fixture.drain().await?;

	let report = budget::report(&root, url.as_deref()).await?;
	let schemas = fixture
		.count(
			"SELECT sum(pg_total_relation_size(oid))::bigint FROM pg_class
			WHERE relkind IN ('r', 'm')
				AND relnamespace IN ('edda_galaxy'::regnamespace, 'galaxy'::regnamespace)",
		)
		.await?;
	assert_eq!(report["schema_total_bytes"], schemas);
	let bytes = |field: &str| report[field].as_u64().context("bytes");
	let reserved = bytes("source_remaining_reserved_bytes")?;
	assert_eq!(reserved, anchor.bytes - 4096);
	assert_eq!(
		bytes("accounted_total_bytes")?,
		bytes("filesystem_allocated_bytes")? + reserved + u64::try_from(schemas)?
	);

	configure(u64::MAX / 2)?;
	fixture.push(&jump(2, "2026-12-10T12:00:00Z", 1_000))?;
	assert!(
		budget::Monitor::load(&root)?
			.check(&mut fixture.db)
			.await
			.is_err()
	);
	budget::background_check(&root, url.as_deref())
		.await
		.unwrap_err();
	assert!(
		guarded_listen(
			url.clone(),
			edd_eddn::Config {
				spool_root: root.clone(),
				endpoint: "tcp://127.0.0.1:1".into(),
				queue_bytes: 10_000,
				reserve_bytes: 0,
				max_record_bytes: 1000,
				..Default::default()
			},
		)
		.await
		.is_err()
	);
	lock(&root, "capture.lock").unwrap();
	assert!(fixture.drain().await.is_err());
	assert_eq!(storage::ack(&root)?, 1);

	// The budget fills up while capture runs.
	configure(0)?;
	let reader = async {
		let _owned_queue = spool::Queue::open(&root, spool::Limits::quota(u64::MAX))?;
		configure(u64::MAX / 2)?;
		std::future::pending::<Result<()>>().await
	};
	let refused = tokio::time::timeout(
		Duration::from_secs(5),
		budgeted_capture(
			&root,
			url.as_deref(),
			Duration::from_millis(10),
			Duration::from_secs(60),
			reader,
		),
	)
	.await?;
	assert!(format!("{:#}", refused.unwrap_err()).contains("combined budget"));
	lock(&root, "capture.lock").unwrap();

	configure(0)?;
	fixture.drain().await?;
	assert_eq!(storage::ack(&root)?, 2);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn every_message_gets_an_outcome_while_others_arrive() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	fixture.push(&jump(1, "2026-12-10T12:00:00Z", 1_000))?;
	fixture.push(&jump(1, "invalid", 1_000))?;
	// A failed status write is logged and never stops projection.
	let rename = async |db: &mut sqlx::PgConnection, from: &str, to: &str| {
		let sql = format!("ALTER TABLE edda_galaxy.{from} RENAME TO {to}");
		sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(db).await
	};
	rename(&mut fixture.db, "eddn_worker_status", "hidden").await?;
	fixture.drain().await?;
	rename(&mut fixture.db, "hidden", "eddn_worker_status").await?;
	assert_eq!(storage::ack(&root)?, 2);
	assert!(matches!(
		spool::Reader::open(&root)?.summary(2)?,
		spool::QueueSummary::Sqlite {
			quarantine_records: 1,
			..
		}
	));

	let capture_root = root.clone();
	let publisher = tokio::task::spawn_blocking(move || -> Result<()> {
		let mut queue = spool::Queue::open(&capture_root, spool::Limits::quota(u64::MAX))?;
		for _ in 0..750 {
			queue.push_batch(&[spool::Record::encode(
				&typed_tests::envelope("fixture/1", &json!({"StarPos":[0,0,0]})),
				std::time::SystemTime::now(),
			)?])?;
		}
		Ok(())
	});
	while !publisher.is_finished() {
		fixture.drain().await?;
	}
	publisher.await??;
	fixture.drain().await?;
	assert_eq!(storage::ack(&root)?, 752);
	// Every acknowledged message has an outcome; only the first was merged.
	let ledger = Ledger::open(&root)?;
	assert_eq!(ledger.unrecorded(1..=752)?, 0);
	let totals = ledger.totals()?;
	assert_eq!((totals.held, totals.counts["rejected"]), (751, 1));
	assert_eq!(totals.counts["unsupported_schema"], 750);
	// The database copy matches the published ACK and keeps a bounded tail.
	let canonical = root.canonicalize()?.into_os_string().into_string().unwrap();
	let recorded: (i64, i64) = sqlx::query_as(
		"SELECT ack, captured_through FROM edda_galaxy.eddn_worker_status
		WHERE host = $1 AND root = $2",
	)
	.bind(eddn_status::worker_host())
	.bind(&canonical)
	.fetch_one(&mut fixture.db)
	.await?;
	assert_eq!(recorded, (752, 752));
	let (rows, first, last, classification): (i64, i64, i64, String) = sqlx::query_as(
		"SELECT count(*), min(sequence), max(sequence), min(classification)
		FROM edda_galaxy.eddn_recent_outcome WHERE host = $1 AND root = $2",
	)
	.bind(eddn_status::worker_host())
	.bind(&canonical)
	.fetch_one(&mut fixture.db)
	.await?;
	let retained = i64::try_from(eddn_status::RECENT_OUTCOMES)?;
	assert_eq!((rows, first, last), (retained, 753 - retained, 752));
	assert_eq!(classification, "unsupported_schema");
	drop(fixture);
	pg.stop().await
}
