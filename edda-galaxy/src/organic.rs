//! Species reported on a body by public exobiology scans, from EDDN
//! `scanorganic/1`.
use crate::{ApplyMode, Implausible, IngestReport, Patch, footfall, id, plausible};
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

/// Qualified names keep the numeric order: a bare `body_id` would be the text one.
const VISITED: &str = "SELECT o.system_address,o.body_id::text,
		to_char(max(last_observed_at) AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
	 FROM edda_galaxy.body_organic o
	 WHERE (o.system_address,o.body_id) > ($1,$2::text::numeric)
	 GROUP BY o.system_address,o.body_id ORDER BY o.system_address,o.body_id LIMIT $3";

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
	if !crate::beyond_tolerance(&system.time, latest) {
		// The system can be unchanged, or its receipt a duplicate, while the species
		// is new. Several species share one system observation.
		if write(&mut tx, system, &observation).await? {
			report.classification = "applied";
			report.reason = None;
			report.applied += 1;
			report.duplicate = false;
			report.ignored = false;
		}
		// A known species is still evidence of a visit: the footfall row can be older
		// or missing. As for a Scan, the report does not count that row.
		let observed_at = system
			.time
			.parse()
			.context("invalid exobiology scan observation time")?;
		footfall::mark_footfall(&mut tx, &system.key, &observation.body_id, observed_at).await?;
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

/// Text system address and numeric body ID, in the order of the primary key.
pub type BodyKey = (String, String);

/// What one page of [`mark_footfalls`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MarkedPage {
	/// Bodies read. Fewer than the limit means that none are left.
	pub bodies: u64,
	/// Footfall rows that are new or changed.
	pub marked: u64,
	pub last: Option<BodyKey>,
}

/// Mark up to `limit` bodies after the key `after` as footfalled, by the newest
/// scan of any species on them. This covers species that were stored before their
/// messages were footfall evidence, and follows the rules of those messages. An
/// `after` of `None` starts at the first body.
///
/// Each body commits by itself, so this never holds the rows of two bodies and
/// can run beside every other writer.
///
/// # Errors
/// Returns an error if the database read or a write fails. Earlier bodies stay
/// marked, and repeating the page changes nothing for them.
pub async fn mark_footfalls(
	db: &mut PgConnection,
	after: Option<&BodyKey>,
	limit: u32,
) -> Result<MarkedPage> {
	// Every stored address sorts after an empty one.
	let (address, body) = after.map_or(("", "0"), |(address, body)| (address, body));
	let rows: Vec<(String, String, String)> = sqlx::query_as(VISITED)
		.bind(address)
		.bind(body)
		.bind(i64::from(limit))
		.fetch_all(&mut *db)
		.await?;
	let mut page = MarkedPage::default();
	for (system_address, body_id, observed_at) in rows {
		let observed_at = observed_at.parse().context("stored observation time")?;
		let marked = footfall::mark_footfall(db, &system_address, &body_id, observed_at).await?;
		page.bodies += 1;
		page.marked += u64::from(marked);
		page.last = Some((system_address, body_id));
	}
	Ok(page)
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
