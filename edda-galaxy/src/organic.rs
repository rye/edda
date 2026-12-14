//! Species reported on a body by public exobiology scans, from EDDN
//! `scanorganic/1`.
use crate::{ApplyMode, IngestReport, Patch, id, plausible, text};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::sync::Once;

/// Rows returned for one body. The game places at most one species of each genus
/// on a body, and it has about twenty genera.
const MAX_SPECIES: i64 = 100;

const READ: &str = "SELECT species,genus,variant,
		to_char(first_observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
		to_char(last_observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
	 FROM edda_galaxy.body_organic
	 WHERE system_address=$1 AND body_id=$2::text::numeric
	 ORDER BY species LIMIT $3";

/// One species on one body. `Log`, `Sample` and `Analyse` are steps of sampling
/// the same organism, so all three report the same fact.
struct Observation<'a> {
	body_id: String,
	species: &'a str,
	genus: &'a str,
	variant: Option<&'a str>,
}

impl<'a> Observation<'a> {
	fn read(message: &'a Value) -> Result<Self> {
		let scan = text(message, "ScanType")?;
		ensure!(
			["Log", "Sample", "Analyse"].contains(&scan),
			"unknown ScanType"
		);
		let symbol = |field| {
			let symbol = text(message, field)?;
			plausible::check_symbol(symbol)?;
			Ok::<_, anyhow::Error>(symbol)
		};
		Ok(Self {
			body_id: id(&message["BodyID"])?,
			species: symbol("Species")?,
			genus: symbol("Genus")?,
			// Older game versions do not report a variant.
			variant: match &message["Variant"] {
				Value::Null => None,
				_ => Some(symbol("Variant")?),
			},
		})
	}
}

/// Merge the system's name and position, and the species, in one transaction.
/// The caller has checked the world.
pub(crate) async fn ingest(
	db: &mut PgConnection,
	message: &Value,
	patches: &[Patch],
	source: &str,
	latest: &str,
) -> Result<IngestReport> {
	let observation = Observation::read(message)?;
	let system = patches.first().context("system identity missing")?;
	if !installed(db).await? {
		static WARNED: Once = Once::new();
		WARNED.call_once(|| {
			eprintln!(
				"warning: body organic: table missing; run migrate (migration 0067). Messages are held for replay"
			);
		});
		return Ok(IngestReport {
			classification: "deferred_unlocated_or_ambiguous",
			..crate::ignored()
		});
	}
	let mut tx = db.begin().await?;
	let mut report = crate::apply(
		&mut tx,
		"live",
		patches,
		source,
		latest,
		ApplyMode::Ingest(None),
	)
	.await?;
	// The system can be unchanged, or its receipt a duplicate, while the species is
	// new. Several species share one system observation.
	if !crate::beyond_tolerance(&system.time, latest)
		&& write(&mut tx, system, &observation).await?
	{
		report.classification = "applied";
		report.reason = None;
		report.applied += 1;
		report.duplicate = false;
		report.ignored = false;
	}
	tx.commit().await?;
	Ok(report)
}

async fn installed(db: &mut PgConnection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.body_organic') IS NOT NULL")
			.fetch_one(db)
			.await?,
	)
}

/// Returns whether the row was new or changed.
async fn write(
	db: &mut PgConnection,
	system: &Patch,
	observation: &Observation<'_>,
) -> Result<bool> {
	Ok(sqlx::query(include_str!("organic.sql"))
		.bind(&system.time)
		.bind(&system.key)
		.bind(&observation.body_id)
		.bind(observation.species)
		.bind(observation.genus)
		.bind(observation.variant)
		.execute(db)
		.await?
		.rows_affected()
		> 0)
}

/// A species that public scans reported on a body, with UTC times of the oldest
/// and newest report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReportedSpecies {
	/// Game symbols as reported, such as `$Codex_Ent_Bacterial_01_Name;`.
	pub species: String,
	pub genus: String,
	pub variant: Option<String>,
	pub first_observed_at: String,
	pub last_observed_at: String,
}

/// The species that public scans reported on one body, ordered by symbol. An
/// empty list means that no report is stored, not that the body has no life, and
/// a list says nothing about species that nobody reported.
///
/// # Errors
/// Returns an error if the database read fails.
pub async fn read_body_organic(
	db: &mut PgConnection,
	system_address: u64,
	body_id: u64,
) -> Result<Vec<ReportedSpecies>> {
	let rows: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(READ)
		.bind(system_address.to_string())
		.bind(body_id.to_string())
		.bind(MAX_SPECIES)
		.fetch_all(db)
		.await?;
	Ok(rows
		.into_iter()
		.map(
			|(species, genus, variant, first_observed_at, last_observed_at)| ReportedSpecies {
				species,
				genus,
				variant,
				first_observed_at,
				last_observed_at,
			},
		)
		.collect())
}

#[cfg(test)]
mod tests;
