//! Species reported on a body by public exobiology scans, from EDDN
//! `scanorganic/1`.
use crate::{ApplyMode, Implausible, IngestReport, Patch, id, plausible};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::sync::Once;

/// Rows returned for one body. The game places at most one species of each genus
/// on a body, and it has about twenty genera.
const MAX_SPECIES: i64 = 100;
/// The Odyssey release, in the form of a normalized observation time. Nobody
/// could walk on a body before, and a wrong first time would never be corrected.
const EARLIEST: &str = "2021-05-19T00:00:00.000000000Z";
pub const SCHEMA: &str = "scanorganic/1";
pub const ARCHIVE_FAMILY: &str = "Journal.ScanOrganic";
/// Outcome of a message that cannot be stored because the table is missing.
pub const UNSUPPORTED: &str = "unsupported_schema";
pub const MISSING: &str = "the body organic table is missing; run migrate (migration 0067)";

const READ: &str = "SELECT species,genus,variant,
		to_char(first_observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
		to_char(last_observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
	 FROM edda_galaxy.body_organic
	 WHERE system_address=$1 AND body_id=$2::text::numeric
	 ORDER BY species LIMIT $3";

/// One species on one body. `Log` and `Sample` are steps of sampling the same
/// organism, so both report the same fact.
struct Observation<'a> {
	body_id: String,
	species: &'a str,
	genus: &'a str,
	variant: Option<&'a str>,
}

impl<'a> Observation<'a> {
	/// Every fault is [`Implausible`], so one bad record does not stop an archive.
	fn read(message: &'a Value, time: &str) -> Result<Self, Implausible> {
		// The schema excludes `Analyse`, whose location can be wrong. A `Log` and
		// a `Sample` of the same organism always come before it.
		if !matches!(message["ScanType"].as_str(), Some("Log" | "Sample")) {
			return Err(Implausible("scan type"));
		}
		if time < EARLIEST {
			return Err(Implausible("observation time"));
		}
		let symbol = |field: &str| {
			let symbol = message[field]
				.as_str()
				.filter(|symbol| !symbol.is_empty() && !symbol.contains('\0'))
				.ok_or(Implausible("symbol"))?;
			plausible::check_symbol(symbol)?;
			Ok(symbol)
		};
		Ok(Self {
			body_id: id(&message["BodyID"]).map_err(|_| Implausible("body ID"))?,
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
/// The caller has checked the world. Without the table nothing is merged, and the
/// message has the outcome of an unsupported schema, so that it stays held.
pub(crate) async fn ingest(
	db: &mut PgConnection,
	message: &Value,
	patches: &[Patch],
	source: &str,
	latest: &str,
) -> Result<IngestReport> {
	let system = patches.first().context("system identity missing")?;
	let observation = Observation::read(message, &system.time)?;
	if !installed(db).await? {
		static WARNED: Once = Once::new();
		WARNED.call_once(|| eprintln!("warning: {MISSING}. Its messages stay held"));
		return Ok(IngestReport {
			classification: UNSUPPORTED,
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

/// Whether the table exists, which migration 0067 creates.
///
/// # Errors
/// Returns an error if the database read fails.
pub async fn installed(db: &mut PgConnection) -> Result<bool> {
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
