//! Dropping the retained tables once a root fills only the typed ones. This says
//! what is missing before they can go, and changes nothing without `apply`.
use crate::{
	download,
	old_galaxy::COPIED,
	scope::Scope,
	storage,
	store::{self, Store},
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use edda_galaxy::{RETAINED_TABLES, drop_retained, ensure_droppable, retained_tables};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	collections::BTreeMap,
	fs,
	path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub(crate) struct Options {
	/// Bundle that scripts/galaxy-backup.py made of this database after the last
	/// write to the retained tables.
	#[arg(long)]
	backup: Option<PathBuf>,
	/// Drop the tables. Without this, only show what would happen.
	#[arg(long, requires = "backup")]
	apply: bool,
}

/// What scripts/galaxy-backup.py says about a bundle. Older ones lack the last two.
#[derive(Deserialize)]
struct Manifest {
	format: u32,
	bytes: u64,
	sha256: String,
	tables: Option<Vec<String>>,
	source: Option<Origin>,
}

#[derive(Deserialize)]
struct Origin {
	started_at: DateTime<Utc>,
	system: String,
	database: i64,
	/// Row changes of each table so far, as the statistics count them.
	writes: BTreeMap<String, i64>,
}

pub(crate) async fn run(root: &Path, db: &mut PgConnection, options: &Options) -> Result<Value> {
	edda_galaxy::ensure_retained(db).await?;
	let backup = options.backup.as_deref();
	let (tables, missing) = examine(root, db, backup).await?;
	let bytes: i64 = tables
		.iter()
		.filter_map(|table| table["bytes"].as_i64())
		.sum();
	let mut report = json!({"tables":tables,"bytes":bytes,"missing":missing,"dropped":false});
	if !options.apply {
		return Ok(report);
	}
	ensure!(
		missing.is_empty(),
		"nothing was dropped: {}",
		missing.join("; ")
	);
	let backup = backup.context("--backup required")?;
	let manifest = manifest(backup)?;
	eprintln!("reading the backup, {} bytes", manifest.bytes);
	ensure!(
		download::checksum(&dump(backup), manifest.bytes)? == manifest.sha256,
		"nothing was dropped: the backup does not match its checksum"
	);
	// Reading a large backup takes long enough for something to change.
	let (_, missing) = examine(root, db, Some(backup)).await?;
	if !missing.is_empty() {
		bail!("nothing was dropped: {}", missing.join("; "));
	}
	let evidence = json!({"at":Utc::now(),"tables":report["tables"],
		"backup":{"bytes":manifest.bytes,"sha256":manifest.sha256}});
	drop_retained(db, &evidence).await?;
	report["dropped"] = json!(true);
	Ok(report)
}

fn dump(backup: &Path) -> PathBuf {
	backup.join("galaxy.dump")
}

fn manifest(backup: &Path) -> Result<Manifest> {
	let path = backup.join("manifest.json");
	storage::load(&path).with_context(|| format!("cannot read {}", path.display()))
}

/// The tables, and every reason to keep them.
async fn examine(
	root: &Path,
	db: &mut PgConnection,
	backup: Option<&Path>,
) -> Result<(Vec<Value>, Vec<String>)> {
	let tables = retained_tables(db).await?;
	let mut missing = Vec::new();
	let mut note = |result: Result<()>| {
		if let Err(error) = result {
			missing.push(format!("{error:#}"));
		}
	};
	let changed = changed_to_typed(root);
	let typed = typed_is_filled(db).await?;
	if let (Ok(changed), true) = (&changed, typed) {
		note(claims_are_copied(db, *changed).await);
	}
	note(if typed {
		Ok(())
	} else {
		Err(anyhow::anyhow!("the typed tables are not ready, or empty"))
	});
	note(ensure_droppable(db).await);
	note(no_writer(root, db).await);
	note(match backup {
		Some(backup) => match &changed {
			Ok(changed) => backup_has(backup, db, &tables, *changed).await,
			// There is nothing to compare it with yet.
			Err(_) => Ok(()),
		},
		None => Err(anyhow::anyhow!("no --backup is named")),
	});
	note(changed.map(|_| ()));
	Ok((tables, missing))
}

/// When the root began to fill only the typed tables.
fn changed_to_typed(root: &Path) -> Result<DateTime<Utc>> {
	ensure!(
		Store::load(root)? == Store::Typed,
		"this root still fills the retained tables; run configure-store typed first"
	);
	Ok(fs::metadata(root.join(store::FILE))?.modified()?.into())
}

async fn typed_is_filled(db: &mut PgConnection) -> Result<bool> {
	Ok(edda_galaxy_store::is_ready(db).await?
		&& sqlx::query_scalar("SELECT EXISTS (SELECT FROM galaxy.system)")
			.fetch_one(db)
			.await?)
}

/// No source can give the footfall and species reports again.
async fn claims_are_copied(db: &mut PgConnection, changed: DateTime<Utc>) -> Result<()> {
	let copied: Option<DateTime<Utc>> =
		sqlx::query_scalar("SELECT updated_at FROM galaxy.source_position WHERE source = $1")
			.bind(COPIED)
			.fetch_optional(db)
			.await?;
	ensure!(
		copied.is_some_and(|copied| copied > changed),
		"footfall and species were not copied since the change to the typed tables; run copy-to-galaxy"
	);
	Ok(())
}

/// Roots that still fill the retained tables report here, each with its scope.
async fn no_writer(root: &Path, db: &mut PgConnection) -> Result<()> {
	let intake = Store::Typed.intake(&Scope::load(root)?);
	let others: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy.eddn_worker_status
		WHERE scope_hash <> $1 AND updated_at > now() - interval '2 minutes'",
	)
	.bind(intake)
	.fetch_one(db)
	.await?;
	ensure!(
		others == 0,
		"a worker still fills the retained tables; stop it first"
	);
	Ok(())
}

async fn backup_has(
	backup: &Path,
	db: &mut PgConnection,
	tables: &[Value],
	changed: DateTime<Utc>,
) -> Result<()> {
	let manifest = manifest(backup)?;
	ensure!(manifest.format == 1, "the backup has an unknown format");
	let (Some(saved), Some(source)) = (&manifest.tables, &manifest.source) else {
		bail!("the backup doesn't say what it contains; make one with the current script");
	};
	let bytes = fs::metadata(dump(backup))
		.context("the backup has no dump")?
		.len();
	ensure!(
		bytes == manifest.bytes,
		"the backup does not have the size in its manifest"
	);
	for table in RETAINED_TABLES {
		ensure!(
			saved.contains(&format!("edda_galaxy.{table}")),
			"the backup has no rows of {table}"
		);
	}
	let (system, database): (String, i64) = sqlx::query_as(
		"SELECT (SELECT system_identifier::text FROM pg_control_system()),
			(SELECT oid::bigint FROM pg_database WHERE datname = current_database())",
	)
	.fetch_one(db)
	.await?;
	ensure!(
		(&source.system, source.database) == (&system, database),
		"the backup is of another database"
	);
	ensure!(
		source.started_at > changed,
		"the backup is older than the change to the typed tables"
	);
	for table in tables {
		let name = table["table"].as_str().unwrap_or_default();
		let name = name.trim_start_matches("edda_galaxy.");
		// The counts begin again at 0 after a crash of the server.
		ensure!(
			table["writes"].as_i64() <= source.writes.get(name).copied(),
			"{name} was written since the backup began"
		);
	}
	Ok(())
}
