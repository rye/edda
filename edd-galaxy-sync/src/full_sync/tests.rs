use super::*;
use crate::{
	configure_scope, init, reporting,
	typed_tests::{address, jump, record, serve},
};
use clap::Parser;
use edd_test_support::IsolatedPostgres;
use std::{io::Write, time::SystemTime};

fn manifest() -> Artifact {
	Artifact {
		url: "https://example.invalid/galaxy.json.gz".into(),
		bytes: 123,
		sha256: None,
		etag: "\"pinned\"".into(),
		encoding: "gzip".into(),
		kind: "full".into(),
		coverage_start: DateTime::UNIX_EPOCH,
		coverage_end: "2026-12-10T04:27:00Z".parse().unwrap(),
	}
}

fn guard(root: &Path) -> ResourceGuard {
	ResourceGuard {
		root: root.to_owned(),
		database_volume: Some(root.to_owned()),
		reserve: 1,
		reporting: reporting::Config::default(),
		fence: None,
		hosted: false,
	}
}

#[test]
fn handoff_requires_an_explicit_positive_count() {
	for args in [
		vec![],
		vec!["--verified-batches", "0"],
		vec!["--verified-batches", "-1"],
	] {
		assert!(crate::Cli::try_parse_from(["galaxy", "handoff"].into_iter().chain(args)).is_err());
	}
	assert!(
		crate::Cli::try_parse_from(["galaxy", "handoff", "--verified-batches", "1", "--once"])
			.is_ok()
	);
}

#[test]
fn changing_a_pin_does_not_reuse_progress() -> Result<()> {
	let mut source = manifest();
	validate_source(&source)?;
	let pin = Pin {
		id: Uuid::new_v4(),
		intake: Scope::ALL.intake(),
		manifest: source.clone(),
		verified_batches: 3,
		created_at: Utc::now(),
	};
	let saved: Pin = serde_json::from_slice(&serde_json::to_vec(&pin)?)?;
	assert_eq!(pin.identity()?, saved.identity()?);
	saved.validate(&pin.intake, &source, 3)?;
	assert!(saved.validate("other", &source, 3).is_err());
	assert!(saved.validate(&pin.intake, &source, 2).is_err());
	source.etag = "\"changed\"".into();
	assert!(saved.validate(&pin.intake, &source, 3).is_err());
	source.kind = "month".into();
	assert!(validate_source(&source).is_err());
	source.kind = "full".into();
	source.url = "https://example.invalid/full?key=private".into();
	assert!(validate_source(&source).is_err());
	Ok(())
}

#[test]
fn require_capture_and_preserve_existing_limits() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	init(root)?;
	assert!(require_listener(root).is_err());
	let _listener = spool::CaptureLock::acquire(root)?;
	require_listener(root)?;
	let mut guard = guard(root);
	let limit = check_budget(&guard)?;
	budget::configure(root, &manifest(), vec![], 0, None, limit)?;
	check_budget(&guard)?;
	guard.reserve = 2;
	assert!(check_budget(&guard).is_err());
	guard.reserve = u64::MAX;
	assert!(check_budget(&guard).is_err());
	assert_eq!(
		StorageLimit::load(root)?.disk_floor.unwrap().reserve_bytes,
		1
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit loopback HTTP and isolated PostgreSQL fixture"]
async fn handoff_then_maintenance_preserves_capture_and_advances_the_chain() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = format!(
		"postgresql:///{}?host={}&port={}&user={}",
		database.name(),
		pg.socket_dir().to_str().context("socket path")?,
		database.options().get_port(),
		database.options().get_username()
	);
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	let guard = guard(root);
	init(root)?;
	let intake = configure_scope(root)?.intake();
	let manifest = manifest();
	atomic(&root.join("baseline-manifest.json"), &manifest)?;
	let mut db = database.connect().await?;
	edd_galaxy_store::create_tables(&mut db).await?;
	let line = record(9, "2026-12-09T21:59:00Z", 1000).to_string();
	let loaded = edd_galaxy_store::load(&database.options(), line.as_bytes(), 1, 1, None).await?;
	assert_eq!((loaded.batches, loaded.systems, loaded.rejected), (1, 1, 0));
	let capture = spool::CaptureLock::acquire(root)?;
	let mut queue = spool::Queue::open_locked(&capture, u64::MAX, 0)?;
	queue.push_batch(&[spool::Record::encode(
		&jump(9, "2026-12-10T23:00:00Z", 3000),
		SystemTime::now(),
	)?])?;
	drop(queue);
	assert!(
		prepare(&guard, &url, Input::Stdin(2))
			.await
			.unwrap_err()
			.to_string()
			.contains("contiguous")
	);
	assert!(!root.join(PIN).exists());
	baseline::lock(&mut db).await?;
	assert!(
		prepare(&guard, &url, Input::Stdin(1))
			.await
			.unwrap_err()
			.to_string()
			.contains("another full sync")
	);
	check_claim_restart(&mut db, root, &manifest, &intake).await?;
	db.close().await?;
	prepare(&guard, &url, Input::Stdin(1)).await?;
	assert_eq!(storage::ack(root)?, 0);
	let chain = spansh_chain::State::load(root, &intake)?;
	assert_eq!(
		chain.generation(&manifest).unwrap().covered_end(),
		Some("2026-12-09T21:59:00Z".parse()?)
	);
	let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	write!(encoder, "[{}]", record(9, "2026-12-10T21:59:00Z", 2000))?;
	let server = serve(encoder.finish()?)?;
	let settings = maintenance::Settings {
		root: root.into(),
		day_url: format!("{server}/day"),
		week_url: format!("{server}/week"),
		month_url: format!("{server}/month"),
		reserve_bytes: 1,
		allow_loopback_http: true,
		..Default::default()
	};
	let config = maintenance::Config::cli(settings, Some(url.clone()), guard.clone(), true, false);
	Box::pin(maintenance::run(config, std::future::pending())).await?;
	assert_eq!(storage::ack(root)?, 1);
	let population: i64 =
		sqlx::query_scalar("SELECT population FROM galaxy.system WHERE address=$1")
			.bind(address(9).cast_signed())
			.fetch_one(&mut database.connect().await?)
			.await?;
	assert_eq!(population, 3000);
	let state = spansh_chain::State::load(root, &intake)?;
	assert!(
		state
			.generations
			.iter()
			.any(|g| g.complete && g.kind == "day")
	);
	prepare(&guard, &url, Input::Stdin(1)).await?;
	assert!(prepare(&guard, &url, Input::Stdin(2)).await.is_err());
	pg.stop().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit loopback EDDN, HTTP and isolated PostgreSQL fixture"]
async fn full_sync_captures_loads_replays_and_reuses_the_sealed_snapshot() -> Result<()> {
	use std::time::Duration;
	use zeromq::{PubSocket, Socket, SocketSend};

	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = format!(
		"postgresql:///{}?host={}&port={}&user={}",
		database.name(),
		pg.socket_dir().to_str().context("socket path")?,
		database.options().get_port(),
		database.options().get_username()
	);
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	init(root)?;
	configure_scope(root)?;
	let guard = guard(root);
	// A test HTTP URL cannot be a production budget anchor.
	budget::configure(root, &manifest(), vec![], 0, None, check_budget(&guard)?)?;
	let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	write!(gzip, "[{}]", record(9, "2026-12-10T21:59:00Z", 1000))?;
	let server = serve(gzip.finish()?)?;
	let settings = maintenance::Settings {
		root: root.into(),
		full_url: format!("{server}/full"),
		day_url: format!("{server}/day"),
		week_url: format!("{server}/week"),
		month_url: format!("{server}/month"),
		reserve_bytes: 1,
		allow_loopback_http: true,
		..Default::default()
	};
	let mut publisher = PubSocket::new();
	let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
	let listener = edd_eddn::Config {
		spool_root: root.into(),
		endpoint: endpoint.to_string(),
		reserve_bytes: 1,
		..Default::default()
	};
	let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
	serde_json::to_writer(&mut encoder, &jump(9, "2026-12-10T23:00:00Z", 3000))?;
	let frame = encoder.finish()?;
	let mut db = database.connect().await?;
	let (done, shutdown) = tokio::sync::oneshot::channel();
	let running = automatic::supervise(
		guard.clone(),
		url.clone(),
		settings.clone(),
		listener,
		async { shutdown.await.map_err(std::io::Error::other) },
	);
	let observe = async {
		loop {
			publisher.send(frame.clone().into()).await?;
			tokio::time::sleep(Duration::from_millis(100)).await;
			if storage::ack(root)? > 0 {
				break;
			}
		}
		let population: i64 =
			sqlx::query_scalar("SELECT population FROM galaxy.system WHERE address=$1")
				.bind(address(9).cast_signed())
				.fetch_one(&mut db)
				.await?;
		assert_eq!(population, 3000);
		done.send(())
			.map_err(|()| anyhow::anyhow!("supervisor exited early"))?;
		anyhow::Ok(())
	};
	tokio::time::timeout(Duration::from_secs(80), async {
		tokio::try_join!(Box::pin(running), observe)
	})
	.await??;
	let receipt = root.join("verified-stream.json");
	let first = fs::read(&receipt)?;
	prepare(&guard, &url, Input::Stream(&settings)).await?;
	assert_eq!(first, fs::read(&receipt)?);
	assert!(lock(root, "capture.lock").is_ok());
	let mut changed = settings.clone();
	changed.full_url.push_str("-different");
	assert!(
		prepare(&guard, &url, Input::Stream(&changed))
			.await
			.is_err()
	);
	let mut damaged: serde_json::Value = serde_json::from_slice(&first)?;
	damaged["batches"] = serde_json::json!(99);
	atomic(&receipt, &damaged)?;
	assert!(
		prepare(&guard, &url, Input::Stream(&settings))
			.await
			.is_err()
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

async fn check_claim_restart(
	db: &mut PgConnection,
	root: &Path,
	manifest: &Artifact,
	intake: &str,
) -> Result<()> {
	// Simulate interruptions on either side of the database claim.
	let mut trial = db.begin().await?;
	let pin = prepare_stdin(root, &mut trial, intake.to_owned(), 1).await?;
	trial.rollback().await?;
	assert_eq!(
		pin.identity()?,
		prepare_stdin(root, db, intake.to_owned(), 1)
			.await?
			.identity()?
	);
	assert!(!root.join(CONFIG_FILE).exists());
	let other = tempfile::tempdir()?;
	atomic(&other.path().join("baseline-manifest.json"), manifest)?;
	assert!(
		prepare_stdin(other.path(), db, intake.to_owned(), 1)
			.await
			.err()
			.unwrap()
			.to_string()
			.contains("another root")
	);
	let mut changed = manifest.clone();
	changed.etag = "\"another\"".into();
	atomic(&root.join("baseline-manifest.json"), &changed)?;
	assert!(
		prepare_stdin(root, db, intake.to_owned(), 1)
			.await
			.err()
			.unwrap()
			.to_string()
			.contains("manifest")
	);
	atomic(&root.join("baseline-manifest.json"), manifest)?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "isolated PostgreSQL fixture"]
async fn a_replayed_download_must_match_every_saved_batch() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy_store::create_tables(&mut db).await?;
	baseline::bind(&mut db, "fixture", true).await?;
	let dir = tempfile::tempdir()?;
	let disk = Disk::new(dir.path().to_owned(), 1);
	let options = database.options();
	let first = record(1, "2026-12-10T21:59:00Z", 100).to_string();
	let changed = record(1, "2026-12-10T21:59:00Z", 101).to_string();
	let load = |bytes| edd_galaxy_store::load_pinned(&options, bytes, &disk, "fixture");
	assert_eq!(load(first.as_bytes()).await?.systems, 1);
	assert_eq!(load(first.as_bytes()).await?.skipped, 1);
	assert!(
		load(changed.as_bytes())
			.await
			.unwrap_err()
			.to_string()
			.contains("differs")
	);
	assert!(
		edd_galaxy_store::load(&options, first.as_bytes(), 1, 1, None)
			.await
			.is_err()
	);
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(count, 1);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
