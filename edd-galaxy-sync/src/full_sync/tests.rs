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
		prepare(&guard, &url, 2)
			.await
			.unwrap_err()
			.to_string()
			.contains("contiguous")
	);
	assert!(!root.join(PIN).exists());
	baseline::lock(&mut db).await?;
	assert!(
		prepare(&guard, &url, 1)
			.await
			.unwrap_err()
			.to_string()
			.contains("another full sync")
	);
	check_claim_restart(&mut db, root, &manifest, &intake).await?;
	db.close().await?;
	prepare(&guard, &url, 1).await?;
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
	prepare(&guard, &url, 1).await?;
	assert!(prepare(&guard, &url, 2).await.is_err());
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
