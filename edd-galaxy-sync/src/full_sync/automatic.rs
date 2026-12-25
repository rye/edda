//! First use of a dedicated, local database. The spool and the database each
//! keep half of the binding, so an unrelated store cannot inherit batch numbers.
use super::{Input, PIN, Pin, check_budget, prepare};
use crate::{
	Artifact, ImportInterrupted, ResourceGuard, atomic, configure_scope, download, init, load,
	lock, maintenance, spansh_chain, spool, storage,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edd_galaxy_store::{Disk, baseline as store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{fs, io, path::Path, time::Duration};
use tokio::sync::watch;
use uuid::Uuid;

pub(super) const STREAM_PIN: &str = "full-stream.json";
const RECEIPT: &str = "verified-stream.json";

#[derive(Serialize, Deserialize)]
struct Verified {
	identity: String,
	sha256: String,
	systems: u64,
	batches: i64,
	observed: DateTime<Utc>,
}

impl Verified {
	fn task(&self) -> Result<String> {
		Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
	}
}

async fn pin_source(
	db: &mut PgConnection,
	root: &Path,
	settings: &maintenance::Settings,
	intake: String,
) -> Result<Pin> {
	let path = root.join(STREAM_PIN);
	let schema: bool = sqlx::query_scalar("SELECT to_regnamespace('galaxy') IS NOT NULL")
		.fetch_one(&mut *db)
		.await?;
	if path.try_exists()? {
		let pin: Pin = load(&path)?;
		ensure!(
			pin.intake == intake
				&& pin.manifest.url == settings.full_url
				&& pin.verified_batches == 0,
			"stream scope or source changed; restore the pinned configuration"
		);
		ensure!(
			schema,
			"pinned database is missing; restore its database and state directory together"
		);
		store::bind(db, &pin.identity()?, false).await?;
		return Ok(pin);
	}
	ensure!(
		!schema
			&& !root.join(PIN).try_exists()?
			&& !root.join(RECEIPT).try_exists()?
			&& !spansh_chain::State::exists(root)?
			&& storage::ack(root)? == 0,
		"full-sync requires a fresh galaxy database and root or their matching pin; for a verified stdin load use handoff"
	);
	let manifest = download::discover_with_loopback(
		Artifact {
			url: settings.full_url.clone(),
			kind: "full".into(),
			encoding: "gzip".into(),
			bytes: 1,
			etag: "\"probe\"".into(),
			sha256: None,
			coverage_start: DateTime::UNIX_EPOCH,
			coverage_end: Utc::now(),
		},
		settings.allow_loopback_http,
	)
	.await?;
	let mut tx = db.begin().await?;
	edd_galaxy_store::create_tables(&mut tx).await?;
	let created_at =
		sqlx::query_scalar("SELECT applied_at FROM galaxy.migration WHERE version = 69")
			.fetch_one(&mut *tx)
			.await?;
	let pin = Pin {
		id: Uuid::new_v4(),
		intake,
		manifest,
		verified_batches: 0,
		created_at,
	};
	store::bind(&mut tx, &pin.identity()?, true).await?;
	atomic(&path, &pin)?;
	tx.commit().await?;
	Ok(pin)
}

// Wake a blocked reader even when no more bytes arrive from the server.
struct Cancel(tokio::task::AbortHandle);
impl Drop for Cancel {
	fn drop(&mut self) {
		self.0.abort();
	}
}

async fn stream(
	db: &mut PgConnection,
	pin: &Pin,
	guard: &ResourceGuard,
	url: &str,
	settings: &maintenance::Settings,
) -> Result<Verified> {
	let options = edd_pg_session::connect_options(Some(url))?;
	let mut source = download::stream::open(
		&pin.manifest,
		settings.allow_loopback_http,
		settings.max_record_bytes,
	)
	.await?;
	let disk = Disk::new(
		guard
			.database_volume
			.clone()
			.context("missing database volume")?,
		guard.reserve,
	);
	let _cancel = Cancel(source.canceller());
	let handle = tokio::runtime::Handle::current();
	eprintln!(
		"Streaming {} compressed bytes. Replaying committed batches is safe.",
		pin.manifest.bytes
	);
	let identity = pin.identity()?;
	let mut work = tokio::task::spawn_blocking(move || {
		let loaded = handle.block_on(edd_galaxy_store::load_pinned(
			&options,
			&mut source,
			&disk,
			&identity,
		))?;
		anyhow::Ok((loaded, source.finish()?))
	});
	let (loaded, receipt) = loop {
		tokio::select! {
			result = &mut work => break result??,
			() = tokio::time::sleep(Duration::from_secs(30)) => {
				let batches: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.progress WHERE task = 'load'")
					.fetch_one(&mut *db).await?;
				eprintln!("Full sync: {batches} batches committed");
			}
		}
	};
	ensure!(
		receipt.systems > 0 && loaded.rejected == 0,
		"full stream had {} rejected systems or no data; refusing to finish",
		loaded.rejected
	);
	Ok(Verified {
		identity: pin.identity()?,
		sha256: receipt.sha256,
		systems: receipt.systems,
		batches: i64::try_from(loaded.skipped + loaded.batches)?,
		observed: receipt
			.observed_data_cutoff
			.context("no observed timestamp in full snapshot")?,
	})
}

pub(super) async fn baseline(
	db: &mut PgConnection,
	guard: &ResourceGuard,
	url: &str,
	settings: &maintenance::Settings,
	intake: String,
) -> Result<(Pin, i64, Option<DateTime<Utc>>)> {
	let root = &guard.root;
	let pin = pin_source(db, root, settings, intake).await?;
	let path = root.join(RECEIPT);
	let sealed: Option<(String, i64)> = sqlx::query_as(
		"SELECT task, step FROM galaxy.progress WHERE task LIKE 'verified-stream %' LIMIT 1",
	)
	.fetch_optional(&mut *db)
	.await?;
	let verified = if let Some((task, step)) = sealed {
		let receipt: Verified =
			load(&path).context("restore the matching verified stream receipt")?;
		ensure!(
			receipt.identity == pin.identity()?
				&& receipt.batches == step
				&& task == format!("verified-stream {}", receipt.task()?),
			"stream receipt differs from database"
		);
		receipt
	} else {
		let receipt = stream(db, &pin, guard, url, settings).await?;
		store::check_stdin(db, receipt.batches).await?;
		atomic(&path, &receipt)?;
		store::seal(db, &receipt.task()?, receipt.batches).await?;
		receipt
	};
	Ok((pin, verified.batches, Some(verified.observed)))
}

async fn stopped(mut rx: watch::Receiver<bool>) -> io::Result<()> {
	let _ = rx.wait_for(|v| *v).await;
	Ok(())
}

pub(crate) async fn run(mut guard: ResourceGuard, url: Option<String>) -> Result<()> {
	let url = url.context("--database-url or DATABASE_URL required")?;
	let volume = guard
		.database_volume
		.as_ref()
		.context("specify --database-volume for the PostgreSQL filesystem")?;
	guard.database_volume = Some(fs::canonicalize(volume)?);
	let root = &guard.root;
	fs::create_dir_all(root)?;
	let _owner = lock(root, "full-sync.lock").context("another full sync owns the root")?;
	check_budget(&guard)?;
	ensure!(
		!root.join(PIN).try_exists()? && !root.join("baseline-manifest.json").try_exists()?,
		"existing stdin setup; use handoff after verifying the load"
	);
	ensure!(
		!root.join(STREAM_PIN).try_exists()? || spool::exists(root)?,
		"restore the missing full-sync queue"
	);
	init(root)?;
	configure_scope(root)?;
	let settings = maintenance::Settings {
		root: root.clone(),
		reserve_bytes: guard.reserve,
		..Default::default()
	};
	let config = edd_eddn::Config {
		spool_root: root.clone(),
		reserve_bytes: guard.reserve,
		..Default::default()
	};
	supervise(guard, url, settings, config, crate::import_signals()?).await
}

pub(super) async fn supervise(
	guard: ResourceGuard,
	url: String,
	settings: maintenance::Settings,
	config: edd_eddn::Config,
	shutdown: impl Future<Output = io::Result<()>>,
) -> Result<()> {
	let (max, reserve) = (config.queue_bytes, config.reserve_bytes);
	let listener = edd_eddn::Listener::new(config)?;
	let status = listener.status();
	let (tx, rx) = watch::channel(false);
	let mut shutdown = std::pin::pin!(shutdown);
	let mut capture = std::pin::pin!(listener.run(
		move |l| spool::Queue::open_locked(l, max, reserve),
		async move || stopped(rx.clone()).await,
	));
	let start = async {
		eprintln!("Waiting for the EDDN subscription before starting full sync");
		while !status.snapshot().connected {
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
		prepare(&guard, &url, Input::Stream(&settings)).await
	};
	let result = tokio::select! {
		biased;
		signal = &mut shutdown => signal.map_err(anyhow::Error::from).and(Err(ImportInterrupted.into())),
		result = &mut capture => return result.and(Err(anyhow::anyhow!("EDDN capture ended during setup"))),
		result = Box::pin(start) => result,
	};
	if let Err(error) = result {
		tx.send_replace(true);
		capture.await?;
		return Err(error);
	}
	eprintln!(
		"Baseline finished. Starting live replay and rolling maintenance. Check status for gaps."
	);
	let config = maintenance::Config::cli(settings, Some(url), guard, false, false);
	let stop = tx.subscribe();
	let mut maintain = Box::pin(maintenance::run(config, stopped(stop)));
	tokio::select! {
		signal = &mut shutdown => {
			tx.send_replace(true);
			let (captured,maintained) = tokio::join!(capture,maintain);
			signal?;
			captured.and(maintained)
		}
		result = &mut capture => {
			tx.send_replace(true);
			result.and(maintain.await).and(Err(anyhow::anyhow!("EDDN capture ended")))
		}
		result = &mut maintain => {
			tx.send_replace(true);
			result.and(capture.await)
		}
	}
}
