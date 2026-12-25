//! Finish one full baseline and hand it to the existing leased maintenance loop.
use crate::{
	Artifact, MonthMode, Progress, ResourceGuard, atomic, budget, db, load, lock, maintenance,
	scope::Scope, spansh_chain, spool, storage, typed_import,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edd_galaxy::storage_limit::{CONFIG_FILE, StorageLimit};
use edd_galaxy_store::{Disk, Writer, baseline, finish_load};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{fs, path::Path};
use uuid::Uuid;

mod automatic;
pub(super) use automatic::run;

const PIN: &str = "full-sync.json";

#[derive(Serialize, Deserialize)]
struct Pin {
	id: Uuid,
	intake: String,
	manifest: Artifact,
	verified_batches: i64,
	created_at: DateTime<Utc>,
}

impl Pin {
	fn identity(&self) -> Result<String> {
		Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
	}

	fn validate(&self, intake: &str, manifest: &Artifact, batches: i64) -> Result<()> {
		ensure!(
			self.intake == intake
				&& self.manifest.id() == manifest.id()
				&& self.verified_batches == batches
				&& batches > 0,
			"full sync scope, manifest or verified batch count changed; keep the original pin"
		);
		Ok(())
	}
}

fn validate_source(a: &Artifact) -> Result<()> {
	a.validate(false)?;
	let url = reqwest::Url::parse(&a.url)?;
	ensure!(
		url.username().is_empty()
			&& url.password().is_none()
			&& url.query().is_none()
			&& url.fragment().is_none(),
		"expected a public snapshot URL without credentials or query parameters"
	);
	ensure!(
		a.kind == "full" && a.encoding == "gzip" && a.coverage_start == DateTime::UNIX_EPOCH,
		"expected a full gzip Spansh manifest"
	);
	Ok(())
}

fn require_listener(root: &Path) -> Result<()> {
	match lock(root, "capture.lock") {
		Err(error) if storage::contended(&error) => Ok(()),
		Err(error) => Err(error),
		Ok(_) => anyhow::bail!("handoff needs the existing EDDN listener on this root"),
	}
}

fn check_budget(guard: &ResourceGuard) -> Result<StorageLimit> {
	let requested = guard.storage_limit(None, true, Some(guard.reserve))?;
	if guard.root.join(CONFIG_FILE).try_exists()? {
		let existing = StorageLimit::load(&guard.root)?;
		let floor = existing
			.disk_floor
			.context("existing storage ceiling would change; use a dedicated full sync root")?;
		let wanted = requested
			.disk_floor
			.as_ref()
			.context("missing disk floor")?;
		ensure!(
			floor.database_volume == wanted.database_volume
				&& floor.reserve_bytes == wanted.reserve_bytes,
			"full sync volume or reserve differs from the configured disk floor"
		);
	}
	guard.check(&requested)?;
	Ok(requested)
}

async fn prepare_stdin(
	root: &Path,
	db: &mut PgConnection,
	intake: String,
	batches: i64,
) -> Result<Pin> {
	ensure!(
		!root.join(automatic::STREAM_PIN).try_exists()?,
		"this root belongs to automatic full sync"
	);
	let manifest: Artifact = load(&root.join("baseline-manifest.json"))
		.context("provide the verified full dump's baseline-manifest.json in the sync root")?;
	validate_source(&manifest)?;
	let created_at: DateTime<Utc> =
		sqlx::query_scalar("SELECT applied_at FROM galaxy.migration WHERE version = 69")
			.fetch_one(&mut *db)
			.await
			.context("expected a previously loaded typed galaxy schema")?;
	let path = root.join(PIN);
	let existing = path.try_exists()?;
	let pin = if existing {
		let pin: Pin = load(&path)?;
		pin.validate(&intake, &manifest, batches)?;
		ensure!(
			created_at == pin.created_at,
			"typed database has changed since handoff"
		);
		pin
	} else {
		ensure!(
			!spansh_chain::State::exists(root)? && storage::ack(root)? == 0,
			"cannot adopt a root with existing coverage or acknowledged messages"
		);
		Pin {
			id: Uuid::new_v4(),
			intake,
			manifest,
			verified_batches: batches,
			created_at,
		}
	};
	let claimed = sqlx::query_scalar::<_, bool>(
		"SELECT EXISTS (SELECT FROM galaxy.progress WHERE task LIKE 'full-sync %')",
	)
	.fetch_one(&mut *db)
	.await
	.context("load a full dump before handoff")?;
	ensure!(
		!claimed || existing,
		"database is already bound to another root"
	);
	if !claimed {
		baseline::check_stdin(db, batches).await?;
		atomic(&path, &pin)?;
	}
	baseline::bind(db, &pin.identity()?, !claimed).await?;
	Ok(pin)
}

async fn publish(
	mut db: PgConnection,
	root: &Path,
	pin: &Pin,
	observed: DateTime<Utc>,
) -> Result<()> {
	edd_galaxy::migrate(&mut db).await?;
	let mut writer = Writer::new(db).await?;
	typed_import::set_merged(&mut writer, &pin.manifest).await?;
	let progress = Progress {
		complete: true,
		scope_hash: pin.intake.clone(),
		observed_data_cutoff: Some(observed),
		observation_scan_start: Some(1),
		..Progress::default()
	};
	spansh_chain::record(root, &pin.manifest, &progress, MonthMode::Normal)?;
	Ok(())
}

enum Input<'a> {
	Stdin(i64),
	Stream(&'a maintenance::Settings),
}

async fn prepare(guard: &ResourceGuard, url: &str, input: Input<'_>) -> Result<()> {
	let root = &guard.root;
	let _locks = [
		"maintain.lock",
		"reconcile.lock",
		"import.lock",
		"worker.lock",
	]
	.map(|name| lock(root, name))
	.into_iter()
	.collect::<Result<Vec<_>>>()?;
	let limit = check_budget(guard)?;
	let mut db = db(Some(url)).await?;
	baseline::lock(&mut db).await?;
	// Notice a disconnected client during a long index build.
	sqlx::query("SET client_connection_check_interval = '5s'")
		.execute(&mut db)
		.await?;
	// Check the operations schema before committing to hours of indexing.
	let mut trial = db.begin().await?;
	edd_galaxy::migrate(&mut trial).await?;
	trial.rollback().await?;
	let intake = Scope::load(root)?.intake();
	let (pin, batches, measured) = match input {
		Input::Stdin(batches) => (
			prepare_stdin(root, &mut db, intake, batches).await?,
			batches,
			None,
		),
		Input::Stream(settings) => {
			automatic::baseline(&mut db, guard, url, settings, intake).await?
		}
	};
	let chain = spansh_chain::State::load(root, &pin.intake)?;
	let merged: Option<i64> =
		sqlx::query_scalar("SELECT position FROM galaxy.source_position WHERE source = $1")
			.bind(spansh_chain::source(&pin.manifest.id()))
			.fetch_optional(&mut db)
			.await?;
	let configure = || -> Result<()> {
		guard.check(&limit)?;
		if !root.join(CONFIG_FILE).try_exists()? {
			budget::configure(root, &pin.manifest, vec![], 0, None, limit)?;
		}
		Ok(())
	};
	if chain.generation(&pin.manifest).is_some_and(|g| g.complete) {
		ensure!(
			merged == Some(1) && edd_galaxy_store::is_ready(&mut db).await?,
			"completed baseline is missing from the database"
		);
		edd_galaxy::migrate(&mut db).await?;
		configure()?;
		return db.close().await.map_err(Into::into);
	}
	ensure!(
		chain.generations.is_empty() && merged != Some(0),
		"conflicting coverage history"
	);
	let volume = guard
		.database_volume
		.clone()
		.context("missing database volume")?;
	let disk = Disk::new(volume, guard.reserve);
	eprintln!("Finishing {batches} verified batches");
	finish_load(&mut db, batches, Some(&disk)).await?;
	// Legacy stdin has no measurement receipt. The newest stored system time
	// is a conservative lower bound on the source's newest observation.
	if let Some(observed) = measured {
		configure()?;
		return publish(db, root, &pin, observed).await;
	}
	eprintln!("Measuring the baseline cutoff from stored systems");
	let observed: Option<DateTime<Utc>> =
		sqlx::query_scalar("SELECT max(updated_at) FROM galaxy.system WHERE updated_at <= $1")
			.bind(pin.manifest.coverage_end)
			.fetch_one(&mut db)
			.await?;
	configure()?;
	publish(
		db,
		root,
		&pin,
		observed.context("no system timestamp within publication bounds")?,
	)
	.await
}

pub(super) async fn handoff(
	mut guard: ResourceGuard,
	url: Option<String>,
	batches: i64,
	once: bool,
	fill_gaps: bool,
) -> Result<()> {
	let url = url.context("--database-url or DATABASE_URL required")?;
	let root = &guard.root;
	ensure!(
		spool::exists(root)?,
		"handoff requires an initialized listener root"
	);
	let _owner = lock(root, "full-sync.lock").context("another full sync owns the root")?;
	require_listener(root)?;
	let volume = guard
		.database_volume
		.as_ref()
		.context("specify --database-volume for the PostgreSQL filesystem")?;
	guard.database_volume = Some(fs::canonicalize(volume)?);
	let mut shutdown = std::pin::pin!(crate::import_signals()?);
	tokio::select! {
		biased;
		signal = &mut shutdown => { signal?; return Err(crate::ImportInterrupted.into()); },
		result = Box::pin(prepare(&guard, &url, Input::Stdin(batches))) => result?,
	}
	require_listener(root)?;
	eprintln!(
		"Baseline finished. Starting live replay and rolling maintenance. Check status for gaps."
	);
	let settings = maintenance::Settings {
		root: root.clone(),
		reserve_bytes: guard.reserve,
		fill_gaps,
		..Default::default()
	};
	let config = maintenance::Config::cli(settings, Some(url), guard, once, false);
	Box::pin(maintenance::run(config, shutdown)).await
}

#[cfg(test)]
mod tests;
