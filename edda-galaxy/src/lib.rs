//! Permanent galaxy projections. No network, regional eviction, or receipt-time
//! freshness. All entity updates from one input commit together.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;
pub mod backfill;
mod chunks;
mod directory;
pub mod eddn_identity;
mod exploration_search;
pub mod explorer;
pub use directory::{DirectorySystem, directory_box, directory_prefix};
pub use exploration_search::{ExplorationSearchBudget, find_exploration_target};
#[cfg(test)]
extern crate self as edda_galaxy;
#[cfg(test)]
use edda_test_support::IsolatedPostgres;
#[cfg(test)]
use std::time::Duration;
mod body_values;
mod footfall;
mod nearest;
pub mod organic;
mod plausible;
pub use footfall::replay_footfall;
pub use organic::{ReportedSpecies, read_body_organic};
pub use plausible::Implausible;
mod signals;
mod station_search;
mod stations;
pub mod stock;
mod system_read;
pub use station_search::find_station;
mod storage_descriptions;
mod system_search;
pub use system_search::{SystemSearchBudget, find_system};
pub mod storage_limit;
mod system_signals;
pub use storage_descriptions::{index_description, table_description};
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../edda-galaxy-sync/tests/tiered_measurement/footprint.rs"]
pub(crate) mod test_footprint;
pub mod tiered;
mod unusable;
pub mod write_timing;
pub use chunks::{
	PreparedSpanshChunk, SpanshPreparationBatch, SpanshSourceBatch, compact_records,
	ingest_prepared_spansh_chunk, ingest_spansh_chunk, ingest_spansh_source_chunk,
	prepare_spansh_chunk, prepare_spansh_group, prepare_spansh_source_chunk,
	prepare_spansh_source_group,
};
use eddn_identity::Identity;
pub use system_read::changes::{FactTally, SpanshChanges, SystemTally, preview_spansh_changes};
use write_timing::{Phase, measure};

/// Open a transaction for [`read_system`] and [`read_body`], for callers that
/// also set local options. Reads of the retained layout share one snapshot; the
/// tiered layout keeps its own retry on concurrent updates.
///
/// # Errors
/// Returns an error if the layout setting is invalid or the transaction cannot start.
pub async fn begin_system_read(
	db: &mut PgConnection,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
	if tiered::enabled(db).await? {
		Ok(db.begin().await?)
	} else {
		system_read::begin(db).await
	}
}

/// Read everything retained about one system: its fields, bodies and stations,
/// each merged by field from the dump record and newer observations.
///
/// # Errors
/// Returns an error if a retained record, observation, or database read is invalid.
pub async fn read_system(db: &mut PgConnection, address: u64) -> Result<Option<Value>> {
	if tiered::enabled(db).await? {
		tiered::read(
			db,
			edda_galaxy_contract::SystemKey {
				world: edda_galaxy_contract::World::Live,
				address: edda_galaxy_contract::SystemAddress::new(address),
			},
		)
		.await?
		.as_ref()
		.map(tiered::system_projection)
		.transpose()
	} else {
		system_read::read_system(db, address).await
	}
}
/// Read one body exactly as [`read_system`] lists it.
///
/// # Errors
/// Returns an error if a retained record, observation, or database read is invalid.
pub async fn read_body(db: &mut PgConnection, address: u64, body_id: u64) -> Result<Option<Value>> {
	if tiered::enabled(db).await? {
		let read = tiered::read(
			db,
			edda_galaxy_contract::SystemKey {
				world: edda_galaxy_contract::World::Live,
				address: edda_galaxy_contract::SystemAddress::new(address),
			},
		)
		.await?;
		read.as_ref()
			.and_then(|r| r.details.as_ref())
			.and_then(|d| {
				d.bodies.iter().find(|b| {
					b.identity
						== edda_galaxy_contract::BodyIdentity::GameBodyId(
							edda_galaxy_contract::SystemAddress::new(body_id),
						)
				})
			})
			.map(tiered::body_projection)
			.transpose()
	} else {
		system_read::read_body(db, address, body_id).await
	}
}

#[derive(Debug, Serialize)]
pub struct IngestReport {
	pub classification: &'static str,
	/// Why an `ignored` observation changed nothing: `older_observation`,
	/// `future_observation`, `unchanged` or `station_not_loaded`. Absent for
	/// every other outcome.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub reason: Option<&'static str>,
	pub applied: u64,
	/// Projected entity patches beyond the 24-hour receipt-time tolerance.
	pub skipped_future_patches: u64,
	/// Strictly older fields, including values identical to the stored value.
	pub dropped_older_fields: u64,
	/// Invalid system attribute clock entries that caused a fallback to the system date.
	pub invalid_spansh_system_clocks: u64,
	/// Systems that fell back to their date because the oldest clock exceeded the lag limit.
	pub stale_spansh_system_clocks: u64,
	/// Addresses of route hops that disagree with the stored system name or
	/// coordinates. These hops were not applied.
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub identity_conflicts: Vec<String>,
	pub duplicate: bool,
	pub ignored: bool,
}
pub use edda_galaxy_contract::{CommodityQuery, CommoditySide};

use edda_domain::query::MAX_COMMODITY_AGE_SECONDS;

fn legacy_commodity_age(age: Option<u64>) -> Result<Option<i64>> {
	ensure!(
		age.is_none_or(|seconds| seconds <= MAX_COMMODITY_AGE_SECONDS),
		"max_age_seconds exceeds the supported commodity age"
	);
	Ok(age.map(i64::try_from).transpose()?)
}

#[cfg(test)]
#[test]
fn legacy_commodity_age_checks_supported_range() {
	assert_eq!(legacy_commodity_age(None).unwrap(), None);
	assert_eq!(
		legacy_commodity_age(Some(MAX_COMMODITY_AGE_SECONDS)).unwrap(),
		Some(3_153_600_000)
	);
	assert!(legacy_commodity_age(Some(MAX_COMMODITY_AGE_SECONDS + 1)).is_err());
}

mod migration;
pub use migration::{additive_migration_versions, migrate, migrate_online};
/// Explicit operator setup for standalone deployments. No credentials, role
/// creation, membership changes, write grants, or SECURITY DEFINER functions.
///
/// # Errors
/// Returns an error if the role has unsafe privileges or a database command fails.
pub async fn grant_reader(db: &mut PgConnection, role: &str) -> Result<()> {
	let safe: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1 AND NOT(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls))").bind(role).fetch_one(&mut *db).await?;
	ensure!(
		safe,
		"reader must be an existing restricted PostgreSQL role"
	);
	let quoted = format!("\"{}\"", role.replace('"', "\"\""));
	// Tables that a store does not have, or no longer has, need no grant.
	let tables: Vec<String> = sqlx::query_scalar(
		"SELECT c.oid::regclass::text FROM pg_class AS c JOIN pg_namespace AS n ON n.oid=c.relnamespace
		 WHERE c.relkind='r' AND (n.nspname='galaxy' OR n.nspname='edda_galaxy' AND c.relname IN
			('entity','system_record_chunk','system_record_location','body_signal','body_value','body_footfall','station_stock','body_organic','explorer_generation','explorer_tile'))",
	)
	.fetch_all(&mut *db)
	.await?;
	let schemas: Vec<String> = sqlx::query_scalar(
		"SELECT quote_ident(nspname) FROM pg_namespace WHERE nspname IN ('galaxy','edda_galaxy')",
	)
	.fetch_all(&mut *db)
	.await?;
	ensure!(!tables.is_empty(), "the database has no galaxy tables");
	sqlx::raw_sql(&format!(
		"GRANT USAGE ON SCHEMA {} TO {quoted}; GRANT SELECT ON {} TO {quoted};",
		schemas.join(","),
		tables.join(",")
	))
	.execute(db)
	.await?;
	Ok(())
}
/// Normalize an observation clock to canonical UTC with nanosecond precision.
///
/// # Errors
/// Returns an error when the value has no parseable timestamp.
pub fn timestamp(v: &Value) -> Result<String> {
	let raw = v.as_str().context("missing observation timestamp")?;
	// Spansh exports may use a UTC space separator without an offset.
	let parsed = DateTime::parse_from_rfc3339(raw)
		.or_else(|_| DateTime::parse_from_rfc3339(&format!("{}Z", raw.replace(' ', "T"))))?;
	Ok(parsed
		.with_timezone(&Utc)
		.to_rfc3339_opts(SecondsFormat::Nanos, true))
}
/// Return the system-level date used to start Spansh clock selection.
fn spansh_system_date(system: &Value) -> Result<String> {
	Ok(system
		.get("date")
		.filter(|v| !v.is_null())
		.map(timestamp)
		.transpose()?
		.unwrap_or_else(|| UNKNOWN_SPANSH_TIME.to_owned()))
}

pub const UNKNOWN_SPANSH_TIME: &str = "0001-01-01T00:00:00.000000000Z";

/// Return the system observation clock using the same selection as chunk ingestion.
///
/// # Errors
/// Returns an error when the system date is present but invalid.
pub fn spansh_system_observed_at(system: &Value) -> Result<String> {
	let date = spansh_system_date(system)?;
	let latest = latest_observation_time(Utc::now());
	Ok(spansh_system_time(system, &date, &latest).0)
}

const MAX_SPANSH_SYSTEM_CLOCK_LAG: TimeDelta = TimeDelta::hours(1);

fn spansh_system_time(system: &Value, date: &str, latest: &str) -> (String, u64, u64) {
	let mut oldest = date.to_owned();
	let mut invalid = 0;
	if let Some(clocks) = system["timestamps"].as_object() {
		for clock in clocks.values().filter(|clock| !clock.is_null()) {
			match timestamp(clock) {
				Ok(at) if at.starts_with('+') => invalid += 1,
				Ok(at) if at.as_str() < oldest.as_str() => oldest = at,
				Ok(_) => {}
				Err(_) => invalid += 1,
			}
		}
	}
	if beyond_tolerance(date, latest) || invalid > 0 {
		return (date.to_owned(), invalid, 0);
	}
	if oldest != date
		&& let (Ok(date_at), Ok(oldest_at)) = (
			date.parse::<DateTime<Utc>>(),
			oldest.parse::<DateTime<Utc>>(),
		)
		&& date_at - oldest_at > MAX_SPANSH_SYSTEM_CLOCK_LAG
	{
		return (date.to_owned(), 0, 1);
	}
	(oldest, 0, 0)
}
fn latest_observation_time(received_at: DateTime<Utc>) -> String {
	(received_at + TimeDelta::days(1)).to_rfc3339_opts(SecondsFormat::Nanos, true)
}
fn beyond_tolerance(time: &str, latest: &str) -> bool {
	// Normalized four-digit UTC years sort chronologically. An offset at the
	// end of year 9999 can normalize to a signed, expanded positive year.
	time.starts_with('+') || time > latest
}
fn id(v: &Value) -> Result<String> {
	Ok(v.as_u64()
		.context("identity must be an unsigned 64-bit integer")?
		.to_string())
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
	v[key]
		.as_str()
		.filter(|s| !s.is_empty())
		.with_context(|| format!("missing {key}"))
}
/// Resolve the system identity field defined by the EDDN message contract.
/// Scope admission and projection must agree; dedicated discovery schemas use
/// `SystemName`, while journal/body schemas use `StarSystem` and Codex uses System.
///
/// # Errors
/// Returns an error if the envelope does not carry a supported, non-empty system name.
pub fn eddn_system_name(envelope: &Value) -> Result<&str> {
	let schema = envelope["$schemaRef"]
		.as_str()
		.unwrap_or("")
		.trim_end_matches('#');
	ensure!(
		!matches!(
			Identity::of(envelope),
			Some(Identity::Route | Identity::Docking | Identity::Materials)
		),
		"route, docking and materials messages do not name one system"
	);
	let m = &envelope["message"];
	let field = match schema {
		"https://eddn.edcd.io/schemas/commodity/3"
		| "https://eddn.edcd.io/schemas/outfitting/2"
		| "https://eddn.edcd.io/schemas/outfitting/3"
		| "https://eddn.edcd.io/schemas/shipyard/2" => "systemName",
		"https://eddn.edcd.io/schemas/fssallbodiesfound/1"
		| "https://eddn.edcd.io/schemas/fssdiscoveryscan/1" => "SystemName",
		"https://eddn.edcd.io/schemas/codexentry/1" => "System",
		// Preserve journal-envelope compatibility for events also represented by
		// dedicated schemas, without accepting arbitrary conflicting aliases.
		"https://eddn.edcd.io/schemas/journal/1" => match m["event"].as_str() {
			Some("CodexEntry") if m.get("System").is_some() => "System",
			Some("FSSAllBodiesFound" | "FSSDiscoveryScan") if m.get("SystemName").is_some() => {
				"SystemName"
			}
			_ => "StarSystem",
		},
		_ => "StarSystem",
	};
	text(m, field)
}
fn symbol(s: &str) -> String {
	s.trim()
		.trim_start_matches('$')
		.trim_end_matches(';')
		.trim_end_matches("_name")
		.chars()
		.filter(char::is_ascii_alphanumeric)
		.flat_map(char::to_lowercase)
		.collect()
}
fn hash(v: &Value) -> String {
	// Explicit recursive sort remains canonical with serde preserve_order enabled.
	fn canonical(v: &Value) -> Value {
		match v {
			Value::Object(m) => Value::Object(
				m.iter()
					.map(|(k, v)| (k.clone(), canonical(v)))
					.collect::<BTreeMap<_, _>>()
					.into_iter()
					.collect(),
			),
			Value::Array(a) => Value::Array(a.iter().map(canonical).collect()),
			_ => v.clone(),
		}
	}
	format!(
		"{:x}",
		Sha256::digest(serde_json::to_vec(&canonical(v)).expect("JSON serializes"))
	)
}
fn coords(v: &Value) -> Result<Value> {
	let a = if v.is_object() {
		json!([v["x"], v["y"], v["z"]])
	} else {
		v.clone()
	};
	ensure!(
		a.as_array().is_some_and(
			|a| a.len() == 3 && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite))
		),
		"invalid coordinates"
	);
	Ok(a)
}
#[derive(Clone, Debug)]
struct Patch {
	kind: &'static str,
	key: String,
	time: String,
	data: Value,
	source: Option<String>,
}
fn patch(kind: &'static str, key: String, time: &str, data: Value) -> Patch {
	Patch {
		kind,
		key,
		time: time.into(),
		data,
		source: None,
	}
}
fn fields(v: &Value, mappings: &[(&str, &str)]) -> Value {
	let mut m = Map::new();
	for (from, to) in mappings {
		if let Some(v) = v.get(*from).filter(|v| !v.is_null()) {
			m.insert((*to).into(), v.clone());
		}
	}
	Value::Object(m)
}
fn commodities(v: &Value) -> Result<Value> {
	let a = v.as_array().context("commodities must be an array")?;
	let mut m = Map::new();
	for c in a {
		let name = c
			.get("symbol")
			.and_then(Value::as_str)
			.unwrap_or(text(c, "name")?);
		let key = symbol(name);
		ensure!(!key.is_empty(), "empty commodity symbol");
		let mut item = fields(
			c,
			&[
				("name", "name"),
				("buyPrice", "buyPrice"),
				("sellPrice", "sellPrice"),
				("demand", "demand"),
				("meanPrice", "meanPrice"),
				("statusFlags", "statusFlags"),
			],
		);
		let stock = c
			.get("stock")
			.or_else(|| c.get("supply"))
			.context("commodity missing stock/supply")?;
		ensure!(stock.as_u64().is_some(), "invalid commodity stock");
		item["stock"] = stock.clone();
		ensure!(m.insert(key, item).is_none(), "duplicate commodity symbol");
	}
	Ok(Value::Object(m))
}
fn market(system: &str, list: &Value) -> Result<Value> {
	Ok(json!({"system":system,"commodities":commodities(list)?}))
}
fn world(envelope: &Value) -> &'static str {
	let version = envelope["header"]["gameversion"].as_str().unwrap_or("");
	if version.starts_with("CAPI-Live-")
		|| version
			.split('.')
			.next()
			.and_then(|s| s.parse::<u32>().ok())
			.is_some_and(|n| n >= 4)
	{
		"live"
	} else if version.starts_with("CAPI-Legacy-") || version.starts_with("3.") {
		"legacy"
	} else {
		"unknown"
	}
}
/// # Errors
/// Returns an error if schema, identity, or observation fields are invalid, or the database
/// write fails.
pub async fn ingest_eddn(
	db: &mut PgConnection,
	envelope: &Value,
	source: &str,
) -> Result<IngestReport> {
	measure(
		Phase::Apply,
		ingest_eddn_inner(db, envelope, source),
		|report| u64::from(!report.ignored),
	)
	.await
}

async fn ingest_eddn_inner(
	db: &mut PgConnection,
	envelope: &Value,
	source: &str,
) -> Result<IngestReport> {
	if let Some(reason) = unusable::reason(envelope) {
		return Ok(IngestReport {
			reason: Some(reason),
			..ignored()
		});
	}
	let now = SystemTime::now().into();
	let latest = latest_observation_time(now);
	// Header/uploader/gateway/source are deliberately absent from identity.
	let mut patches = eddn_patches(envelope)?;
	let world = world(envelope);
	if let Some(identity) = Identity::of(envelope) {
		if let Some(lists) = stock::lists(identity, &envelope["message"])? {
			return Box::pin(stock::ingest(
				db, identity, world, lists, patches, source, &latest,
			))
			.await;
		}
		return Box::pin(eddn_identity::ingest(
			db, identity, world, patches, source, &latest,
		))
		.await;
	}
	let event = envelope["message"]["event"].as_str();
	if world == "live" && event == Some("ScanOrganic") && !patches.is_empty() {
		let message = &envelope["message"];
		return Box::pin(organic::ingest(db, message, &patches, source, &latest)).await;
	}
	if world != "live" || !matches!(event, Some("FSSBodySignals" | "SAASignalsFound" | "Scan")) {
		return apply(
			db,
			world,
			&patches,
			source,
			&latest,
			ApplyMode::Ingest(None),
		)
		.await;
	}
	let mut project_value = false;
	if event == Some("Scan")
		&& let [system, body, ..] = patches.as_mut_slice()
		&& body.kind == "body"
		&& let Some(snapshot) =
			body_values::scan_snapshot(&envelope["message"], &system.data["coords"], &body.time)
		&& !beyond_tolerance(&body.time, &latest)
	{
		body.data[body_values::SCAN_FIELD] = snapshot;
		project_value = true;
	}
	let mut tx = db.begin().await?;
	if project_value {
		sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
			.bind(chunks::RECORD_WRITE_LOCK)
			.execute(&mut *tx)
			.await?;
	}
	let report = apply(
		&mut tx,
		world,
		&patches,
		source,
		&latest,
		ApplyMode::Ingest(None),
	)
	.await?;
	// Archive replays may already have an entity receipt from a pre-facet build.
	// A scan refreshes the facts of a body whose signals arrived first.
	signals::project_eddn(&mut tx, &patches, &latest).await?;
	if project_value {
		body_values::project_eddn(&mut tx, &patches, &latest).await?;
	}
	if event == Some("Scan") {
		footfall::project_eddn(&mut tx, &envelope["message"], &patches, now).await?;
	}
	tx.commit().await?;
	Ok(report)
}

const PROJECTED_EDDN: &[(&str, Option<&str>, &str)] = &[
	("commodity/3", None, "Commodity"),
	("journal/1", Some("Scan"), "Journal.Scan"),
	("journal/1", Some("Docked"), "Journal.Docked"),
	("journal/1", Some("FSDJump"), "Journal.FSDJump"),
	(
		"fssbodysignals/1",
		Some("FSSBodySignals"),
		"Journal.FSSBodySignals",
	),
	(
		"fssallbodiesfound/1",
		Some("FSSAllBodiesFound"),
		"Journal.FSSAllBodiesFound",
	),
	(
		"fssdiscoveryscan/1",
		Some("FSSDiscoveryScan"),
		"Journal.FSSDiscoveryScan",
	),
	(
		"scanbarycentre/1",
		Some("ScanBaryCentre"),
		"Journal.ScanBaryCentre",
	),
	("codexentry/1", Some("CodexEntry"), "Journal.CodexEntry"),
	("journal/1", Some("Location"), "Journal.Location"),
	(
		"journal/1",
		Some("SAASignalsFound"),
		"Journal.SAASignalsFound",
	),
	("journal/1", Some("CarrierJump"), "Journal.CarrierJump"),
	(
		"fsssignaldiscovered/1",
		Some("FSSSignalDiscovered"),
		"Journal.FSSSignalDiscovered",
	),
	(
		"approachsettlement/1",
		Some("ApproachSettlement"),
		"Journal.ApproachSettlement",
	),
	(
		"navbeaconscan/1",
		Some("NavBeaconScan"),
		"Journal.NavBeaconScan",
	),
	("navroute/1", Some("NavRoute"), "Journal.NavRoute"),
	(
		"dockinggranted/1",
		Some("DockingGranted"),
		"Journal.DockingGranted",
	),
	(
		"dockingdenied/1",
		Some("DockingDenied"),
		"Journal.DockingDenied",
	),
	("scanorganic/1", Some("ScanOrganic"), "Journal.ScanOrganic"),
	("outfitting/2", None, "Outfitting"),
	("outfitting/3", None, "Outfitting"),
	("shipyard/2", None, "Shipyard"),
	(
		"fcmaterials_capi/1",
		Some("FCMaterials"),
		"CAPI.FCMaterials",
	),
	(
		"fcmaterials_journal/1",
		Some("FCMaterials"),
		"Journal.FCMaterials",
	),
];

const EDDN_SCHEMAS: &str = "https://eddn.edcd.io/schemas/";

/// Whether the projector consumes an EDDN message, decided from its schema and
/// event alone. `PROJECTED_EDDN` is the only list of supported messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EddnSupport {
	Supported,
	/// A `*/test` schema, including the test form of a supported schema.
	Test,
	UnsupportedSchema,
	/// A `journal/1` event without a projector.
	UnsupportedEvent,
}

/// The schema without the EDDN host and trailing `#`, such as `journal/1`.
/// References on any other host are returned whole.
#[must_use]
pub fn eddn_short_schema(schema_ref: &str) -> &str {
	let schema = schema_ref.trim_end_matches('#');
	schema.strip_prefix(EDDN_SCHEMAS).unwrap_or(schema)
}

#[must_use]
pub fn eddn_support(envelope: &Value) -> EddnSupport {
	eddn_schema_support(
		envelope["$schemaRef"].as_str().unwrap_or(""),
		envelope["message"]["event"].as_str(),
	)
}

/// [`eddn_support`] for a caller that read only these two fields.
#[must_use]
pub fn eddn_schema_support(schema_ref: &str, event: Option<&str>) -> EddnSupport {
	let Some(schema) = schema_ref.trim_end_matches('#').strip_prefix(EDDN_SCHEMAS) else {
		return EddnSupport::UnsupportedSchema;
	};
	if schema.ends_with("/test") {
		return EddnSupport::Test;
	}
	if !PROJECTED_EDDN.iter().any(|(value, _, _)| *value == schema) {
		return EddnSupport::UnsupportedSchema;
	}
	// A journal envelope may carry any projected event except routes, docking
	// and carrier materials, which have no journal form. A dedicated schema with another
	// event, or a message without one, is malformed rather than unsupported,
	// so projection rejects it.
	if schema == "journal/1"
		&& let Some(event) = event
		&& !PROJECTED_EDDN.iter().any(|(schema, projected, _)| {
			*projected == Some(event) && Identity::of_schema(schema).is_none()
		}) {
		return EddnSupport::UnsupportedEvent;
	}
	EddnSupport::Supported
}

/// The EDDN schemas projected for a journal event, such as `journal/1`.
pub fn projected_schemas(event: &str) -> impl Iterator<Item = &'static str> {
	PROJECTED_EDDN
		.iter()
		.filter(move |(_, projected, _)| *projected == Some(event))
		.map(|(schema, _, _)| *schema)
}

/// Archive families consumed by the EDDN projector. Versions of one schema share
/// a family.
pub fn projected_archive_families() -> impl Iterator<Item = &'static str> {
	let family = |(_, _, family): &(_, _, &'static str)| *family;
	PROJECTED_EDDN
		.iter()
		.enumerate()
		.filter(move |(i, row)| {
			!PROJECTED_EDDN[..*i]
				.iter()
				.any(|r| family(r) == family(row))
		})
		.map(move |(_, row)| family(row))
}

/// The schema and event of the messages in an archive family.
pub fn archive_messages(
	family: &str,
) -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
	PROJECTED_EDDN
		.iter()
		.filter(move |row| row.2 == family)
		.map(|(schema, event, _)| (*schema, *event))
}

/// What another message or a dump must have stored before the messages of an
/// archive family can be projected. Until then they are deferred. Families import
/// in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArchiveNeeds {
	Nothing,
	/// They name their system without its position.
	Systems,
	/// They name a fleet carrier without its system. Commodity, outfitting and
	/// shipyard messages can store that carrier.
	Carriers,
}

#[must_use]
pub fn archive_family_needs(family: &str) -> ArchiveNeeds {
	let rows = PROJECTED_EDDN.iter().filter(|row| row.2 == family);
	rows.map(|(schema, event, _)| {
		if Identity::of_schema(schema) == Some(Identity::Materials) {
			ArchiveNeeds::Carriers
		} else if event.is_none() {
			ArchiveNeeds::Systems
		} else {
			ArchiveNeeds::Nothing
		}
	})
	.max()
	.unwrap_or(ArchiveNeeds::Nothing)
}

fn eddn_patches(envelope: &Value) -> Result<Vec<Patch>> {
	if eddn_support(envelope) != EddnSupport::Supported {
		return Ok(Vec::new());
	}
	let schema = eddn_short_schema(envelope["$schemaRef"].as_str().unwrap_or(""));
	let Some((_, expected_event, _)) = PROJECTED_EDDN.iter().find(|(value, _, _)| *value == schema)
	else {
		return Ok(Vec::new());
	};
	let m = &envelope["message"];
	if schema != "journal/1"
		&& let Some(expected) = expected_event
	{
		ensure!(m["event"] == *expected, "schema/event mismatch");
	}
	plausible::check_message(m)?;
	let time = timestamp(&m["timestamp"])?;
	if let Some(identity) = Identity::of_schema(schema) {
		return eddn_identity::patches(identity, m, &time);
	}
	let mut patches = vec![];
	if expected_event.is_none() {
		patches.push(eddn_commodity_patch(envelope, m, &time)?);
	} else {
		let event = text(m, "event")?;
		let system = eddn_system_name(envelope)?;
		let address = id(&m["SystemAddress"])?;
		let mut data = fields(
			m,
			&[
				("StarSystem", "name"),
				("SystemAllegiance", "allegiance"),
				("SystemEconomy", "primaryEconomy"),
				("SystemSecondEconomy", "secondaryEconomy"),
				("SystemGovernment", "government"),
				("SystemSecurity", "security"),
				("Population", "population"),
				("Factions", "factions"),
				("SystemFaction", "controllingFaction"),
			],
		);
		data["name"] = json!(system);
		for (from, to) in [
			("BodyCount", "bodyCount"),
			("NumBodies", "navBeaconBodyCount"),
			("NonBodyCount", "nonBodyCount"),
			("signals", "signals"),
		] {
			if let Some(v) = m.get(from).filter(|v| !v.is_null()) {
				data[to] = v.clone();
			}
		}
		if event == "FSSAllBodiesFound"
			&& let Some(count) = m.get("Count").filter(|v| !v.is_null())
		{
			data["bodyCount"] = count.clone();
		}
		data["coords"] = coords(&m["StarPos"])?;
		plausible::check_coordinates(&data["coords"])?;
		patches.push(patch("system", address.clone(), &time, data));
		patches.extend(eddn_body_patch(m, event, &address, &time)?);
		patches.extend(eddn_station_patch(m, event, system, &address, &time)?);
	}
	Ok(patches)
}
fn eddn_commodity_patch(envelope: &Value, m: &Value, time: &str) -> Result<Patch> {
	let system = eddn_system_name(envelope)?;
	let mut data = fields(
		m,
		&[
			("stationName", "name"),
			("stationType", "type"),
			("carrierDockingAccess", "carrierDockingAccess"),
		],
	);
	data["position"] = json!({"system":system});
	// Missing/null list is unknown: never synthesize an empty market.
	if let Some(list) = m.get("commodities").filter(|v| !v.is_null()) {
		data["market"] = market(system, list)?;
	}
	Ok(patch("station", id(&m["marketId"])?, time, data))
}
fn eddn_body_patch(m: &Value, event: &str, address: &str, time: &str) -> Result<Option<Patch>> {
	if m.get("BodyID").is_some()
		&& [
			"Scan",
			"SAASignalsFound",
			"FSSBodySignals",
			"ScanBaryCentre",
			"CodexEntry",
			"ApproachSettlement",
		]
		.contains(&event)
	{
		let mut data = fields(
			m,
			&[
				("BodyName", "name"),
				("BodyID", "bodyId"),
				("PlanetClass", "subType"),
				("StarType", "starType"),
				("Landable", "isLandable"),
				("SurfaceTemperature", "surfaceTemperature"),
				("DistanceFromArrivalLS", "distanceToArrivalLs"),
				("Parents", "parents"),
				("Signals", "signals"),
				("Genuses", "genuses"),
				("ReserveLevel", "reserveLevel"),
				("Atmosphere", "atmosphere"),
				("AtmosphereComposition", "atmosphereComposition"),
				("Volcanism", "volcanism"),
				("MassEM", "earthMasses"),
				("Radius", "radiusMetres"),
				("SurfaceGravity", "surfaceGravity"),
				("Rings", "rings"),
			],
		);
		for field in [
			"SemiMajorAxis",
			"Eccentricity",
			"OrbitalInclination",
			"Periapsis",
			"OrbitalPeriod",
			"AscendingNode",
			"MeanAnomaly",
		] {
			if let Some(v) = m.get(field).filter(|v| !v.is_null()) {
				data[field] = v.clone();
			}
		}
		if event == "CodexEntry" {
			data["codexEntry"] = fields(
				m,
				&[
					("EntryID", "entryId"),
					("Name", "name"),
					("Category", "category"),
					("SubCategory", "subCategory"),
					("Traits", "traits"),
				],
			);
		}
		if let Some(a) = m["Materials"].as_array() {
			let mut materials = Map::new();
			for x in a {
				materials.insert(text(x, "Name")?.to_ascii_lowercase(), x["Percent"].clone());
			}
			data["materials"] = materials.into();
		}
		// Store the dump's reserve vocabulary, such as `Pristine`.
		if let Some(level) = data["reserveLevel"]
			.as_str()
			.and_then(|level| level.strip_suffix("Resources"))
		{
			data["reserveLevel"] = json!(level);
		}
		data["systemAddress"] = json!(address);
		return Ok(Some(patch(
			"body",
			format!("{address}:{}", id(&m["BodyID"])?),
			time,
			data,
		)));
	}
	Ok(None)
}
fn eddn_station_patch(
	m: &Value,
	event: &str,
	system: &str,
	address: &str,
	time: &str,
) -> Result<Option<Patch>> {
	if let Some(mid) = m.get("MarketID").filter(|v| !v.is_null()) {
		let mut data = fields(
			m,
			&[
				("StationName", "name"),
				("StationType", "type"),
				("StationEconomies", "economies"),
				("StationGovernment", "government"),
				("StationAllegiance", "allegiance"),
				("CarrierDockingAccess", "carrierDockingAccess"),
			],
		);
		for (from, to) in [
			("StationServices", "services"),
			("LandingPads", "landingPads"),
			("DistFromStarLS", "distanceToArrival"),
		] {
			if let Some(value) = stations::capability(to, &m[from]) {
				data[to] = value;
			}
		}
		if event == "ApproachSettlement" {
			data["name"] = json!(text(m, "Name")?);
		}
		data["position"] = json!({"system":system,"systemAddress":address});
		return Ok(Some(patch("station", id(mid)?, time, data)));
	}
	Ok(None)
}
#[cfg(test)]
#[test]
fn projected_schema_events_have_archive_families() -> Result<()> {
	let mut families = std::collections::HashSet::new();
	for family in projected_archive_families() {
		assert!(families.insert(family), "duplicate archive family {family}");
	}
	for (schema, event, family) in PROJECTED_EDDN {
		assert!(families.contains(family));
		let (name, _) = schema.split_once('/').unwrap();
		let (expected, needs) = match (name, event) {
			("fcmaterials_capi", _) => ("capi.fcmaterials".to_owned(), ArchiveNeeds::Carriers),
			("fcmaterials_journal", _) => {
				("journal.fcmaterials".to_owned(), ArchiveNeeds::Carriers)
			}
			(_, Some(event)) => (
				format!("journal.{}", event.to_ascii_lowercase()),
				ArchiveNeeds::Nothing,
			),
			(_, None) => (name.to_owned(), ArchiveNeeds::Systems),
		};
		assert_eq!(family.to_ascii_lowercase(), expected);
		assert_eq!(archive_family_needs(family), needs);
		let fixture = json!({
			"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
			"message": {
				"event": event,
				"timestamp": "2026-12-01T00:00:00Z",
				"systemName": "Sol",
				"SystemName": "Sol",
				"StarSystem": "Sol",
				"System": "Sol",
				"SystemAddress": 1,
				"StarPos": [0, 0, 0],
				"marketId": 2,
				"MarketID": 2,
				"StationName": "Port",
				"stationName": "Port",
				"Name": "Settlement",
				"Route": [{"StarSystem": "Sol", "SystemAddress": 1, "StarPos": [0, 0, 0], "StarClass": "G"}]
			}
		});
		assert!(!eddn_patches(&fixture)?.is_empty(), "{family}");
		assert_eq!(eddn_support(&fixture), EddnSupport::Supported, "{family}");
		let test = format!("https://eddn.edcd.io/schemas/{schema}/test");
		assert_eq!(eddn_schema_support(&test, *event), EddnSupport::Test);
	}
	Ok(())
}
#[cfg(test)]
#[test]
fn eddn_support_separates_test_schema_and_event_gaps() {
	use EddnSupport::{Supported, Test, UnsupportedEvent, UnsupportedSchema};
	for (schema, event, expected) in [
		(
			"https://eddn.edcd.io/schemas/journal/1#",
			Some("Scan"),
			Supported,
		),
		(
			"https://eddn.edcd.io/schemas/journal/1",
			Some("CodexEntry"),
			Supported,
		),
		(
			"https://eddn.edcd.io/schemas/journal/1",
			Some("Died"),
			UnsupportedEvent,
		),
		(
			"https://eddn.edcd.io/schemas/journal/1",
			Some("NavRoute"),
			UnsupportedEvent,
		),
		(
			"https://eddn.edcd.io/schemas/journal/1",
			Some("FCMaterials"),
			UnsupportedEvent,
		),
		(
			"https://eddn.edcd.io/schemas/navroute/1",
			Some("NavRoute"),
			Supported,
		),
		// Malformed rather than unsupported: projection rejects these.
		("https://eddn.edcd.io/schemas/journal/1", None, Supported),
		(
			"https://eddn.edcd.io/schemas/codexentry/1",
			Some("Scan"),
			Supported,
		),
		(
			"https://eddn.edcd.io/schemas/fixture/9",
			None,
			UnsupportedSchema,
		),
		("https://eddn.edcd.io/schemas/fixture/9/test", None, Test),
		(
			"https://example.invalid/schemas/journal/1",
			Some("Scan"),
			UnsupportedSchema,
		),
		(
			"https://example.invalid/schemas/journal/1/test",
			None,
			UnsupportedSchema,
		),
		("", None, UnsupportedSchema),
	] {
		assert_eq!(
			eddn_schema_support(schema, event),
			expected,
			"{schema} {event:?}"
		);
	}
	assert_eq!(
		eddn_short_schema("https://eddn.edcd.io/schemas/journal/1#"),
		"journal/1"
	);
	assert_eq!(
		eddn_short_schema("https://example.invalid/x/1"),
		"https://example.invalid/x/1"
	);
}

/// The reason an observation with no applied field was ignored. Any strictly
/// older field outranks a skipped future patch.
fn ignored_reason(dropped_older_fields: u64, skipped_future_patches: u64) -> &'static str {
	if dropped_older_fields > 0 {
		"older_observation"
	} else if skipped_future_patches > 0 {
		"future_observation"
	} else {
		"unchanged"
	}
}
fn ignored() -> IngestReport {
	IngestReport {
		classification: "ignored",
		reason: None,
		applied: 0,
		skipped_future_patches: 0,
		dropped_older_fields: 0,
		invalid_spansh_system_clocks: 0,
		stale_spansh_system_clocks: 0,
		identity_conflicts: Vec::new(),
		duplicate: false,
		ignored: true,
	}
}
/// # Errors
/// Returns an error if the system record is not admissible or the database write fails.
pub async fn ingest_spansh_system(
	db: &mut PgConnection,
	system: &Value,
	artifact: &str,
) -> Result<IngestReport> {
	ingest_spansh_chunk(db, std::slice::from_ref(system), artifact).await
}
// Bump this version whenever Spansh projection, reconciliation, or observation
// precedence changes. Older replay proofs cannot certify a new projection.
// Version 4 covers body signal and body value projections from record chunks.
const SPANSH_PROJECTION_VERSION: u32 = 4;

fn spansh_patches(system: &Value) -> Result<Vec<Patch>> {
	let address = id(&system["id64"])?;
	let name = text(system, "name")?;
	// An absent source time is explicitly oldest; never substitute download time.
	let unknown = UNKNOWN_SPANSH_TIME.to_owned();
	let time = spansh_system_date(system)?;
	let mut data = fields(system, &[("name", "name"), ("bodyCount", "bodyCount")]);
	if let Some(bodies) = system["bodies"].as_array() {
		let mut main_stars = bodies
			.iter()
			.filter(|body| body["mainStar"].as_bool() == Some(true));
		if let (Some(star), None) = (main_stars.next(), main_stars.next())
			&& let Some(class) = star["spectralClass"]
				.as_str()
				.filter(|class| !class.is_empty())
		{
			data["mainStarClass"] = json!(class);
		}
	}
	if let Some(c) = system.get("coords").filter(|v| !v.is_null()) {
		data["coords"] = coords(c)?;
	}
	let mut patches = vec![patch("system", address.clone(), &time, data)];
	for (_, station) in chunks::stations(system)? {
		let key = id(&station["id"])?;
		let st = station
			.get("updateTime")
			.filter(|v| !v.is_null())
			.map(timestamp)
			.transpose()?
			.unwrap_or(unknown.clone());
		let mut data = fields(
			station,
			&[
				("name", "name"),
				("type", "type"),
				("carrierDockingAccess", "carrierDockingAccess"),
			],
		);
		for field in ["landingPads", "services", "distanceToArrival"] {
			if let Some(value) = stations::capability(field, &station[field]) {
				data[field] = value;
			}
		}
		data["position"] = json!({"system":name,"systemAddress":address});
		patches.push(patch("station", key.clone(), &st, data));
		if let Some(list) = station["market"]
			.get("commodities")
			.filter(|v| !v.is_null())
		{
			let mt = timestamp(&station["market"]["updateTime"])?;
			patches.push(patch(
				"station",
				key,
				&mt,
				json!({"market":market(name,list)?}),
			));
		}
	}
	Ok(patches)
}

/// Expand stored provenance using entity field names. The dominant revision
/// applies to every field except explicitly indexed exceptions.
///
/// # Errors
/// Returns an error if compacted provenance cannot be expanded against the stored data.
pub fn expand_provenance(p: &Value, data: &Value) -> Result<Value> {
	let versions = p["v"]
		.as_array()
		.context("invalid provenance revision dictionary")?;
	let exceptions = p["x"]
		.as_object()
		.context("invalid provenance exception map")?;
	let mut expanded = Map::new();
	for field in data.as_object().context("invalid entity data")?.keys() {
		let index = match exceptions.get(field) {
			Some(v) => usize::try_from(v.as_u64().context("invalid provenance index")?)?,
			None => 0,
		};
		let stamp = versions
			.get(index)
			.context("provenance index out of range")?;
		ensure!(
			stamp
				.as_array()
				.is_some_and(|a| a.len() == 3 && a.iter().all(Value::is_string)),
			"invalid provenance stamp"
		);
		expanded.insert(field.clone(), stamp.clone());
	}
	Ok(expanded.into())
}
fn compact_provenance(p: &Value) -> Value {
	let fields = p.as_object().expect("expanded provenance object");
	let mut unique: BTreeMap<String, (Value, usize)> = BTreeMap::new();
	for stamp in fields.values() {
		unique
			.entry(stamp.to_string())
			.or_insert_with(|| (stamp.clone(), 0))
			.1 += 1;
	}
	let base = unique
		.iter()
		.max_by(|a, b| a.1.1.cmp(&b.1.1).then_with(|| b.0.cmp(a.0)))
		.map(|(k, _)| k.clone());
	let mut ordered: Vec<(String, Value)> = vec![];
	if let Some(base) = base {
		let (value, _) = unique.remove(&base).unwrap();
		ordered.push((base, value));
	}
	ordered.extend(unique.into_iter().map(|(k, (v, _))| (k, v)));
	let indices: BTreeMap<String, usize> = ordered
		.iter()
		.enumerate()
		.map(|(i, (k, _))| (k.clone(), i))
		.collect();
	let versions: Vec<Value> = ordered.into_iter().map(|(_, v)| v).collect();
	let exceptions: Map<String, Value> = fields
		.iter()
		.filter_map(|(field, stamp)| {
			let i = indices[&stamp.to_string()];
			(i != 0).then(|| (field.clone(), json!(i)))
		})
		.collect();
	json!({"v":versions,"x":exceptions})
}
fn refs(p: &Value) -> BTreeSet<String> {
	p.as_object()
		.into_iter()
		.flat_map(|m| m.values())
		.filter_map(|v| v[1].as_str().map(str::to_owned))
		.collect()
}
#[derive(Debug, PartialEq, Eq)]
enum Precedence {
	Incoming,
	Older,
	Keep,
}

// Bump SPANSH_PROJECTION_VERSION when these ordering rules change.
fn observation_precedence(
	time: &str,
	value: &Value,
	stored_time: &str,
	stored_value: &Value,
) -> Precedence {
	use std::cmp::Ordering;
	match time.cmp(stored_time) {
		Ordering::Greater => Precedence::Incoming,
		Ordering::Less => Precedence::Older,
		Ordering::Equal if value == stored_value => Precedence::Keep,
		Ordering::Equal if hash(value) > hash(stored_value) => Precedence::Incoming,
		Ordering::Equal => Precedence::Keep,
	}
}

/// Merge unit: non-null top-level field; atomic composites include coordinates,
/// position, arrays, material maps and entire commodity snapshots. Ties use the
/// canonical field value hash so equivalent Spansh/EDDN values deduplicate.
/// Signal lists of a system that share a time are united instead, and values from
/// a plotted route lose to every other source; see [`eddn_identity`].
fn merge(
	kind: &str,
	data: &mut Value,
	provenance: &mut Value,
	incoming: &Value,
	time: &str,
	evidence: &str,
	source: &str,
) -> (u64, u64) {
	let route = eddn_identity::is_route(source);
	// Checked again here because another writer can store the system after the
	// route was compared with it.
	if route && eddn_identity::contradicts(data, incoming) {
		return (0, 0);
	}
	let routed = (!route)
		.then(|| eddn_identity::routed(data, provenance))
		.flatten();
	let mut changed = 0;
	let mut dropped = 0;
	let backfilled = source.starts_with(backfill::SOURCE_PREFIX);
	for (field, value) in incoming.as_object().expect("patch object") {
		if value.is_null() {
			continue;
		}
		let previous_time = provenance[field][0].as_str().unwrap_or("");
		let stored_backfilled = provenance[field][2]
			.as_str()
			.is_some_and(|s| s.starts_with(backfill::SOURCE_PREFIX));
		let mut united = None;
		let precedence = if let Some(precedence) =
			eddn_identity::precedence(source, value, &provenance[field], &data[field])
		{
			precedence
		} else if system_signals::is_list(kind, field) {
			let (precedence, list) =
				system_signals::reconcile(time, value, previous_time, &data[field]);
			united = Some(list);
			precedence
		} else if time == previous_time && backfilled != stored_backfilled {
			if backfilled {
				Precedence::Keep
			} else {
				Precedence::Incoming
			}
		} else {
			observation_precedence(time, value, previous_time, &data[field])
		};
		match precedence {
			Precedence::Incoming => {
				data[field] = united.unwrap_or_else(|| value.clone());
				provenance[field] = json!([time, evidence, source]);
				changed += 1;
			}
			Precedence::Older => dropped += 1,
			Precedence::Keep => {}
		}
	}
	if let Some(before) = routed {
		changed += eddn_identity::drop_contradicted(&before, data, provenance);
	}
	(changed, dropped)
}
fn skip_future_patches(patches: &mut Vec<impl std::borrow::Borrow<Patch>>, latest: &str) -> u64 {
	let count = patches.len();
	patches.retain(|p| !beyond_tolerance(&p.borrow().time, latest));
	(count - patches.len()) as u64
}
// The row-wise path read its own JSONB writes between patches. PostgreSQL
// expands numeric exponents and removes the sign on zero. Preserve those
// spellings when another patch for the same entity follows. Equal-time patches
// hash the stored spelling to break ties.
fn normalize_jsonb(value: &mut Value) -> Result<()> {
	match value {
		Value::Array(items) => items.iter_mut().try_for_each(normalize_jsonb),
		Value::Object(fields) => fields.iter_mut().try_for_each(|(key, value)| {
			ensure!(!key.contains('\0'), "NUL in entity field name");
			normalize_jsonb(value)
		}),
		Value::String(value) => {
			ensure!(!value.contains('\0'), "NUL in entity field value");
			Ok(())
		}
		Value::Number(number) => {
			let raw = number.as_str();
			let (mantissa, exponent) = match raw.split_once(['e', 'E']) {
				Some((mantissa, exponent)) => (mantissa, i64::from(exponent.parse::<i32>()?)),
				None => (raw, 0),
			};
			let unsigned = mantissa.trim_start_matches('-');
			let (integer, fractional) = unsigned.split_once('.').unwrap_or((unsigned, ""));
			let point = i64::try_from(integer.len())? + exponent;
			let scale = (i64::try_from(fractional.len())? - exponent).max(0);
			let first_nonzero = integer
				.bytes()
				.chain(fractional.bytes())
				.position(|b| b != b'0')
				.map(i64::try_from)
				.transpose()?;
			ensure!(
				scale <= 16_383 && first_nonzero.is_none_or(|i| point - i <= 131_072),
				"entity number exceeds PostgreSQL numeric bounds"
			);
			if first_nonzero.is_none() {
				if scale == 0 {
					*number = 0.into();
				} else if exponent != 0 || mantissa.starts_with('-') {
					*number =
						format!("0.{:0<width$}", "", width = usize::try_from(scale)?).parse()?;
				}
			} else if exponent != 0 || raw != mantissa {
				let digits = format!("{integer}{fractional}");
				let mut decimal = if point <= 0 {
					format!(
						"0.{:0<width$}{digits}",
						"",
						width = usize::try_from(-point)?
					)
				} else {
					let point = usize::try_from(point)?;
					if point >= digits.len() {
						format!("{digits:0<point$}")
					} else {
						let (whole, fraction) = digits.split_at(point);
						format!("{whole}.{fraction}")
					}
				};
				let trimmed = decimal.trim_start_matches('0');
				let zeros = decimal.len() - trimmed.len() - usize::from(trimmed.starts_with('.'));
				decimal.drain(..zeros);
				if mantissa.starts_with('-') {
					decimal.insert(0, '-');
				}
				*number = decimal.parse()?;
			}
			Ok(())
		}
		Value::Null | Value::Bool(_) => Ok(()),
	}
}
#[derive(Clone, Copy)]
enum ApplyMode<'a> {
	Ingest(Option<&'a Receipt>),
	Backfill,
	Repack,
}

#[derive(Clone)]
struct Receipt {
	digest: String,
	time: String,
}

impl Receipt {
	fn new<'a>(
		world: &str,
		patches: impl Iterator<Item = &'a Patch>,
		namespace: Option<&str>,
	) -> Result<Self> {
		let mut time = None;
		let fields: Vec<_> = patches
			.map(|p| {
				time = time.max(Some(p.time.as_str()));
				json!([p.kind, p.key, p.time, p.data])
			})
			.collect();
		let mut identity = json!({"world":world,"patches":fields});
		if let Some(namespace) = namespace {
			identity["extractor"] = json!(namespace);
		}
		Ok(Self {
			digest: hash(&identity),
			time: time.context("empty observation")?.to_owned(),
		})
	}

	async fn insert(&self, db: &mut PgConnection, source: &str) -> Result<u64> {
		Ok(measure(
			Phase::EvidenceInsert,
			sqlx::query("INSERT INTO edda_galaxy.evidence(hash,observed_at,source) VALUES($1,$2::text::timestamptz,$3) ON CONFLICT DO NOTHING")
				.bind(&self.digest).bind(&self.time).bind(eddn_identity::evidence_source(source)).execute(db),
			sqlx::postgres::PgQueryResult::rows_affected,
		).await?.rows_affected())
	}
}

const RETAINED_STATION_EVIDENCE: &str = "retained-stations";

fn receipts(
	world: &str,
	patches: &[&Patch],
	source: &str,
	mode: ApplyMode<'_>,
) -> Result<(Receipt, Option<Receipt>)> {
	let observed = patches.iter().any(|p| p.source.is_none());
	let has_retained = matches!(mode, ApplyMode::Ingest(_))
		&& observed
		&& patches.iter().any(|p| p.source.is_some());
	// Backfill and repack receipts never share an identity with an input batch.
	// Neither does an ingestion whose own patches were all beyond tolerance.
	let namespace = match mode {
		ApplyMode::Backfill | ApplyMode::Repack => Some(source),
		ApplyMode::Ingest(_) if !observed => Some(RETAINED_STATION_EVIDENCE),
		// A visit with the same facts and time must still replace route values.
		ApplyMode::Ingest(_) if eddn_identity::is_route(source) => Some("route"),
		ApplyMode::Ingest(_) => None,
	};
	// A certifiable Spansh batch already computed its admitted input receipt
	// so the membership proof can be written before retained patches are added.
	let raw = if let ApplyMode::Ingest(Some(receipt)) = mode {
		receipt.clone()
	} else {
		Receipt::new(
			world,
			patches
				.iter()
				.copied()
				.filter(|patch| !has_retained || patch.source.is_none()),
			namespace,
		)?
	};
	let retained = has_retained
		.then(|| {
			Receipt::new(
				world,
				patches
					.iter()
					.copied()
					.filter(|patch| patch.source.is_some()),
				Some(RETAINED_STATION_EVIDENCE),
			)
		})
		.transpose()?;
	Ok((raw, retained))
}

// Stable ordering preserves time order for repeated station entries in nested exports.
fn order_patches(patches: &mut [&Patch]) {
	patches.sort_by(|a, b| (a.kind, &a.key, &a.time).cmp(&(b.kind, &b.key, &b.time)));
}

#[expect(
	clippy::too_many_lines,
	reason = "ordered entity winners and evidence references share one batch transaction"
)]
async fn apply(
	db: &mut PgConnection,
	world: &str,
	patches: &[Patch],
	source: &str,
	latest: &str,
	mode: ApplyMode<'_>,
) -> Result<IngestReport> {
	let mut patches: Vec<_> = patches.iter().collect();
	let skipped_future_patches = skip_future_patches(&mut patches, latest);
	if patches.is_empty() {
		return Ok(IngestReport {
			reason: (skipped_future_patches > 0).then_some("future_observation"),
			skipped_future_patches,
			..ignored()
		});
	}
	order_patches(&mut patches);
	let (receipt, retained) = receipts(world, &patches, source, mode)?;
	let mut tx = db.begin().await?;
	let mut duplicate = receipt.insert(&mut tx, source).await? == 0;
	if duplicate && system_signals::missing(&mut tx, world, &patches).await? {
		// The signals will reference this receipt again, so keep a concurrent
		// cleanup from deleting it, or replace it if one just did.
		let kept = sqlx::query("SELECT FROM edda_galaxy.evidence WHERE hash=$1 FOR KEY SHARE")
			.bind(&receipt.digest)
			.fetch_optional(&mut *tx)
			.await?;
		if kept.is_none() {
			receipt.insert(&mut tx, source).await?;
		}
		duplicate = false;
	}
	if duplicate && retained.is_some() {
		patches.retain(|patch| patch.source.is_some());
	}
	if duplicate && retained.is_none() {
		measure(Phase::Commit, tx.commit(), |()| 0).await?;
		return Ok(IngestReport {
			classification: "duplicate",
			reason: None,
			applied: 0,
			skipped_future_patches,
			dropped_older_fields: 0,
			invalid_spansh_system_clocks: 0,
			stale_spansh_system_clocks: 0,
			identity_conflicts: Vec::new(),
			duplicate: true,
			ignored: false,
		});
	}
	let same_entity = |a: &&Patch, b: &&Patch| a.kind == b.kind && a.key == b.key;
	let (kinds, keys): (Vec<_>, Vec<_>) = patches
		.chunk_by(same_entity)
		.map(|group| (group[0].kind, group[0].key.as_str()))
		.unzip();
	measure(
		Phase::EntityUpsert,
		sqlx::query(
			"INSERT INTO edda_galaxy.entity(world,kind,key)
			 SELECT $1,k.kind,k.key FROM unnest($2::text[],$3::text[]) k(kind,key)
			 WHERE NOT EXISTS (
				SELECT 1 FROM edda_galaxy.entity e WHERE e.world=$1 AND e.kind=k.kind AND e.key=k.key
			 )
			 ORDER BY k.kind COLLATE \"C\",k.key COLLATE \"C\" ON CONFLICT DO NOTHING",
		)
		.bind(world)
		.bind(&kinds)
		.bind(&keys)
		.execute(&mut *tx),
		sqlx::postgres::PgQueryResult::rows_affected,
	)
	.await?;
	// Each statement uses Rust's bytewise key order. The INSERT claims missing
	// keys first, then SELECT locks all keys. Across apply calls in an outer
	// transaction, held locks can still form a cycle with a concurrent writer.
	let locked: Vec<(String, String, Value, Value)> = measure(
		Phase::EntityLock,
		sqlx::query_as(
			"SELECT e.kind,e.key,e.data,e.provenance
			 FROM unnest($2::text[],$3::text[]) k(kind,key)
			 JOIN edda_galaxy.entity e ON e.world=$1 AND e.kind=k.kind AND e.key=k.key
			 ORDER BY e.kind COLLATE \"C\",e.key COLLATE \"C\" FOR UPDATE OF e",
		)
		.bind(world)
		.bind(&kinds)
		.bind(&keys)
		.fetch_all(&mut *tx),
		|rows| rows.len() as u64,
	)
	.await?;
	ensure!(
		locked.len() == keys.len(),
		"missing entity rows after insert"
	);

	let mut applied = 0;
	let mut dropped_older_fields = 0;
	let mut ref_deltas = BTreeMap::<String, i64>::new();
	let mut changed_kinds = Vec::new();
	let mut changed_keys = Vec::new();
	let mut changed_data = Vec::new();
	let mut changed_provenance = Vec::new();
	for (group, (kind, key, mut data, provenance)) in patches.chunk_by(same_entity).zip(locked) {
		ensure!(
			group[0].kind == kind && group[0].key == key,
			"locked entity {kind}/{key} does not match patch group {}/{}",
			group[0].kind,
			group[0].key
		);
		let mut provenance = expand_provenance(&provenance, &data)?;
		let old_refs = refs(&provenance);
		let pads = data.get(stations::INFERRED_PAD).cloned();
		let mut same_values = group.iter().all(|p| {
			p.data.as_object().is_some_and(|fields| {
				fields.iter().all(|(field, value)| {
					// The stored form of a signal list can differ from the reported one.
					value.is_null()
						|| (!system_signals::is_list(p.kind, field)
							&& data.get(field) == Some(value))
				})
			})
		});
		let mut changed = if kind == "station" {
			stations::normalize_services(&mut data)
		} else {
			0
		};
		let normalized = changed > 0;
		for (i, p) in group.iter().enumerate() {
			let evidence = retained
				.as_ref()
				.filter(|_| p.source.is_some())
				.unwrap_or(&receipt);
			let (fields, dropped) = merge(
				p.kind,
				&mut data,
				&mut provenance,
				&p.data,
				&p.time,
				&evidence.digest,
				p.source.as_deref().unwrap_or(source),
			);
			if fields > 0 && i + 1 < group.len() {
				normalize_jsonb(&mut data)?;
			}
			changed += fields;
			dropped_older_fields += dropped;
		}
		if kind == "station" {
			changed += stations::refresh_inference(&mut data, &mut provenance);
		}
		if changed > 0 {
			same_values &= !normalized && data.get(stations::INFERRED_PAD) == pads.as_ref();
			let new_refs = refs(&provenance);
			for h in old_refs.difference(&new_refs) {
				*ref_deltas.entry(h.clone()).or_default() -= 1;
			}
			for h in new_refs.difference(&old_refs) {
				*ref_deltas.entry(h.clone()).or_default() += 1;
			}
			changed_kinds.push(group[0].kind);
			changed_keys.push(group[0].key.as_str());
			// Newer stamps on unchanged values must not rewrite a station's market.
			changed_data.push((!same_values).then_some(data));
			changed_provenance.push(compact_provenance(&provenance));
			applied += changed;
		}
	}
	if !changed_keys.is_empty() {
		measure(
			Phase::EntityUpsert,
			sqlx::query(
				"UPDATE edda_galaxy.entity e SET data=coalesce(k.data,e.data),provenance=k.provenance
				 FROM unnest($2::text[],$3::text[],$4::jsonb[],$5::jsonb[]) k(kind,key,data,provenance)
				 WHERE e.world=$1 AND e.kind=k.kind AND e.key=k.key",
			)
			.bind(world)
			.bind(&changed_kinds)
			.bind(&changed_keys)
			.bind(&changed_data)
			.bind(&changed_provenance)
			.execute(&mut *tx),
			sqlx::postgres::PgQueryResult::rows_affected,
		)
		.await?;
	}

	// Retained fields have their own evidence. Only publish it when a winning
	// field references it, so repacking alone does not change input receipts.
	if let Some(retained) = retained
		&& ref_deltas
			.get(&retained.digest)
			.is_some_and(|delta| *delta > 0)
	{
		retained.insert(&mut tx, RETAINED_STATION_EVIDENCE).await?;
	}

	// An UPDATE's join plan does not guarantee row lock order. Lock shared
	// evidence explicitly in hash order after all entity locks.
	let (hashes, deltas): (Vec<_>, Vec<_>) = ref_deltas
		.into_iter()
		.filter(|(_, delta)| *delta != 0)
		.unzip();
	if !hashes.is_empty() {
		measure(
			Phase::EvidenceRefs,
			sqlx::query(
				"WITH locked AS MATERIALIZED (
					SELECT e.hash,d.delta
					FROM unnest($1::text[],$2::bigint[]) d(hash,delta)
					JOIN edda_galaxy.evidence e ON e.hash=d.hash
					ORDER BY e.hash COLLATE \"C\" FOR NO KEY UPDATE OF e
				)
				UPDATE edda_galaxy.evidence e SET refs=e.refs+locked.delta FROM locked
				WHERE e.hash=locked.hash",
			)
			.bind(&hashes)
			.bind(&deltas)
			.execute(&mut *tx),
			sqlx::postgres::PgQueryResult::rows_affected,
		)
		.await?;
	}
	if matches!(mode, ApplyMode::Ingest(_)) {
		// Keep superseded evidence bounded in age with bounded work per ingestion.
		// SKIP LOCKED cannot remove evidence another writer is about to reference.
		measure(Phase::EvidencePrune, sqlx::query("DELETE FROM edda_galaxy.evidence WHERE hash IN (SELECT hash FROM edda_galaxy.evidence WHERE refs=0 AND received_at < now()-interval '30 days' ORDER BY received_at,hash LIMIT 100 FOR UPDATE SKIP LOCKED)").execute(&mut *tx), sqlx::postgres::PgQueryResult::rows_affected).await?;
	}
	measure(Phase::Commit, tx.commit(), |()| 0).await?;
	Ok(IngestReport {
		classification: if applied > 0 { "applied" } else { "ignored" },
		reason: (applied == 0)
			.then(|| ignored_reason(dropped_older_fields, skipped_future_patches)),
		applied,
		skipped_future_patches,
		dropped_older_fields,
		invalid_spansh_system_clocks: 0,
		stale_spansh_system_clocks: 0,
		identity_conflicts: Vec::new(),
		duplicate: false,
		ignored: applied == 0,
	})
}

/// # Errors
/// Returns an error if the query is invalid or the database read fails.
pub async fn find_commodity(db: &mut PgConnection, q: &CommodityQuery) -> Result<Value> {
	ensure!(
		edda_domain::query::valid_arrival_distance(q.max_arrival_ls),
		"invalid maximum arrival distance"
	);
	ensure!(
		edda_domain::query::side_options_match(q.side, q.min_stock, q.min_demand, q.quantity),
		"commodity stock, demand and quantity options must match the requested side"
	);
	let sell = !q.side.is_buy();
	if tiered::enabled(db).await? {
		ensure!(
			!sell,
			"commodity sell search requires the legacy galaxy layout"
		);
		// Capabilities are projected only into the legacy entity rows.
		ensure!(
			q.min_pad.is_none() && q.max_arrival_ls.is_none() && !q.allow_inferred_pads,
			"commodity station capability filters require the legacy galaxy layout"
		);
		let ledger: Option<String> =
			sqlx::query_scalar("SELECT current_setting('edda.market_ledger',true)")
				.fetch_one(&mut *db)
				.await?;
		let ledger = ledger
			.filter(|s| !s.is_empty())
			.context("tiered query requires the measured external market ledger")?;
		ensure!(ledger.len() <= 65536, "market ledger exceeds bound");
		let charges = serde_json::from_str(&ledger)?;
		return tiered::markets::find_commodity(db, q, &charges).await;
	}
	ensure!(
		q.center_ly.iter().all(|n| n.is_finite() && n.abs() <= 1e7)
			&& q.radius_ly.is_finite()
			&& (0.0..=100_000.0).contains(&q.radius_ly),
		"invalid spatial query"
	);
	ensure!((1..=1000).contains(&q.limit), "limit must be 1..1000");
	let commodity = symbol(&q.commodity);
	ensure!(!commodity.is_empty(), "empty commodity");
	let age = legacy_commodity_age(q.max_age_seconds)?;
	// A bounded indexed probe identifies genuinely sparse commodities. The cap
	// only chooses a complete search strategy; it never truncates the result set.
	let sparse_keys: Vec<String> = sqlx::query_scalar(
		"SELECT key FROM edda_galaxy.entity WHERE world='live' AND kind='station' AND jsonb_path_query_array(data, '$.market.commodities ? (@.type() == \"object\").keyvalue().key'::jsonpath) ? $1 LIMIT 129"
	).bind(&commodity).fetch_all(&mut *db).await?;
	let sparse = sparse_keys.len() <= 128;
	// A full-radius scan reads every regional market even when the nearest
	// results are a few light years away. Each expansion searches the complete
	// sphere: once it contains `limit` matches, no omitted point can rank first.
	// Sell price is independent of distance, so search the full requested radius once.
	let mut radius = if sparse || sell {
		q.radius_ly
	} else {
		q.radius_ly.min(16.0)
	};
	let template = if sparse {
		include_str!("search_sparse.sql")
	} else {
		include_str!("search.sql")
	};
	let sql = station_search::with_station_capabilities(template).replace(
		"/* sell result fields */",
		include_str!("commodity_sell_fields.sql"),
	);
	let minimum = if sell { q.min_demand } else { q.min_stock }.to_string();
	let quantity = q.quantity.map(|n| n.to_string());
	let rows = loop {
		let query = sqlx::query(&sql)
			.bind(&commodity)
			.bind(q.center_ly[0])
			.bind(q.center_ly[1])
			.bind(q.center_ly[2])
			.bind(radius)
			.bind(i64::from(q.limit))
			.bind(q.min_pad.map(edda_domain::query::PadSize::as_str))
			.bind(q.allow_inferred_pads)
			.bind(q.max_arrival_ls)
			.bind(&minimum)
			.bind(age)
			.bind(q.include_carriers)
			.bind(sell)
			.bind(&quantity);
		let rows = query.fetch_all(&mut *db).await?;
		if rows.len() >= q.limit as usize || radius >= q.radius_ly {
			break rows;
		}
		radius = (radius * 2.0).min(q.radius_ly);
	};
	let results: Vec<Value> = rows.iter().map(|r| r.get::<Value, _>(0)).collect();
	Ok(
		json!({"results":results,"world":"live","coverage":"partial","limitations":["Observed public markets only; missing or omitted commodities do not establish availability or illegality.","Unknown/Legacy clients and unresolved or ambiguous exact system names are excluded.","Carrier markets require position confirmation no newer than the market snapshot.","Retained system records remain queryable regardless of age; timestamps describe observations, not guarantees."],"query":q}),
	)
}
/// # Errors
/// Returns an error if the database cannot report galaxy storage status.
pub async fn status(db: &mut PgConnection) -> Result<Value> {
	let rows = sqlx::query("SELECT world,kind,count(*) AS count FROM edda_galaxy.entity GROUP BY world,kind ORDER BY world,kind").fetch_all(&mut *db).await?;
	let counts: Vec<Value> = rows
		.iter()
		.map(
			|r| json!({"world":r.get::<String,_>(0),"kind":r.get::<String,_>(1),"count":r.get::<i64,_>(2)}),
		)
		.collect();
	Ok(
		json!({"entities":counts,"coverage":"partial","retention":"Permanent entity winners; superseded evidence eligible after 30 days; bounded automatic cleanup and explicit maintenance.","record_storage":sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('chunks',count(*),'gzip_payload_bytes',coalesce(sum(octet_length(payload)),0),'decoded_with_stamps_bytes',coalesce(sum(raw_bytes),0),'raw_system_bytes',coalesce(sum(raw_system_bytes),0),'system_index_rows',(SELECT count(*) FROM edda_galaxy.system_record_location),'system_index_bytes',pg_total_relation_size('edda_galaxy.system_record_location'),'all_index_bytes',(SELECT coalesce(sum(pg_relation_size(indexrelid)),0) FROM pg_index i JOIN pg_class c ON c.oid=i.indrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy')) FROM edda_galaxy.system_record_chunk").fetch_one(&mut *db).await?,"storage_bytes":sqlx::query_scalar::<_,i64>("SELECT coalesce(sum(pg_total_relation_size(c.oid)),0)::bigint FROM pg_class c JOIN pg_namespace n ON c.relnamespace=n.oid WHERE n.nspname='edda_galaxy' AND c.relkind='r'").fetch_one(&mut *db).await?}),
	)
}
/// # Errors
/// Returns an error if the retention cutoff or limit is invalid or a database operation fails.
pub async fn purge_superseded(
	db: &mut PgConnection,
	before: &str,
	limit: i64,
	dry_run: bool,
) -> Result<Value> {
	ensure!(
		(1..=100_000).contains(&limit),
		"cleanup limit must be 1..100000"
	);
	let before = timestamp(&json!(before))?;
	let record_cleanup = compact_records(db, limit.min(100), dry_run).await?;
	let mut result = purge_evidence(db, before.as_str(), limit, dry_run).await?;
	result["record_cleanup"] = record_cleanup;
	Ok(result)
}

/// Bounded removal of unreferenced evidence only; current entity winners survive.
/// Kept separate from chunk compaction so operator previews match their action.
///
/// # Errors
/// Returns an error if the retention cutoff or limit is invalid or a database operation fails.
pub async fn purge_evidence(
	db: &mut PgConnection,
	before: &str,
	limit: i64,
	dry_run: bool,
) -> Result<Value> {
	ensure!(
		(1..=100_000).contains(&limit),
		"cleanup limit must be 1..100000"
	);
	let before = timestamp(&json!(before))?;
	let mut tx = db.begin().await?;
	let candidates: Vec<String> = sqlx::query_scalar("SELECT hash FROM edda_galaxy.evidence WHERE refs=0 AND received_at<$1::text::timestamptz ORDER BY received_at,hash LIMIT $2 FOR UPDATE SKIP LOCKED").bind(&before).bind(limit).fetch_all(&mut *tx).await?;
	let deleted = if dry_run {
		0
	} else {
		sqlx::query("DELETE FROM edda_galaxy.evidence WHERE hash=ANY($1) AND refs=0")
			.bind(&candidates)
			.execute(&mut *tx)
			.await?
			.rows_affected()
	};
	tx.commit().await?;
	Ok(
		json!({"eligible":candidates.len(),"deleted":deleted,"dry_run":dry_run,"before":before,"limit":limit,"winners_preserved":true}),
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn future_patches_do_not_freeze_fields() -> Result<()> {
		let latest = latest_observation_time("2026-11-01T00:00:00Z".parse()?);
		let station = |time, name| -> Result<Patch> {
			Ok(patch(
				"station",
				"42".into(),
				&timestamp(&json!(time))?,
				json!({"name":name}),
			))
		};
		let mut data = json!({});
		let mut provenance = json!({});
		let mut ingest = |mut patches: Vec<Patch>| {
			let skipped = skip_future_patches(&mut patches, &latest);
			for p in patches {
				merge(
					p.kind,
					&mut data,
					&mut provenance,
					&p.data,
					&p.time,
					"hash",
					"source",
				);
			}
			(skipped, data.clone(), provenance.clone())
		};
		let initial = ingest(vec![station("2026-10-31T00:00:00Z", "old")?]);
		let rejected = ingest(vec![station("2198-01-01T00:00:00Z", "future")?]);
		assert_eq!(rejected, (1, initial.1, initial.2));
		let accepted = ingest(vec![
			station("2198-01-01T00:00:00Z", "still future")?,
			station("2026-11-01T01:05:00+01:00", "new")?,
		]);
		assert_eq!(accepted.0, 1);
		assert_eq!(accepted.1["name"], "new");
		assert_eq!(accepted.2["name"][0], "2026-11-01T00:05:00.000000000Z");
		Ok(())
	}
	#[test]
	fn future_patch_cutoff_is_inclusive_to_the_nanosecond() -> Result<()> {
		let latest = latest_observation_time("2026-11-01T00:00:00Z".parse()?);
		assert!(!beyond_tolerance(&latest, &latest));
		assert!(beyond_tolerance("2026-11-02T00:00:00.000000001Z", &latest));
		let expanded_year = timestamp(&json!("9999-12-31T23:59:59-01:00"))?;
		assert!(beyond_tolerance(&expanded_year, &latest));
		Ok(())
	}
	#[test]
	fn deterministic_field_merge_and_null_semantics() {
		let observations = [
			(
				"2026-01-01T00:00:00.000000000Z",
				json!({"name":"old","materials":{"iron":2},"landable":true}),
			),
			(
				"2026-02-01T00:00:00.000000000Z",
				json!({"name":"new","materials":null}),
			),
			(
				"2026-02-01T00:00:00.000000000Z",
				json!({"name":"tie","landable":false}),
			),
		];
		let mut outputs = vec![];
		for order in [
			[0, 1, 2],
			[2, 1, 0],
			[1, 0, 2],
			[1, 2, 0],
			[0, 2, 1],
			[2, 0, 1],
		] {
			let (mut data, mut provenance) = (json!({}), json!({}));
			for i in order {
				let (t, v) = &observations[i];
				merge("body", &mut data, &mut provenance, v, t, &hash(v), "test");
			}
			assert_eq!(data["materials"], json!({"iron":2}));
			assert_eq!(data["landable"], false);
			outputs.push((data, provenance));
		}
		assert!(outputs.windows(2).all(|p| p[0] == p[1]));
	}
	#[test]
	fn compact_provenance_shares_base_preserves_exceptions_and_prunes_revisions() {
		let old = json!(["2026-01-01T00:00:00.000000000Z", "old-hash", "artifact"]);
		let new = json!(["2026-02-01T00:00:00.000000000Z", "new-hash", "eddn"]);
		let mut data = json!({});
		let mut expanded = json!({});
		for i in 0..100 {
			let key = format!("field{i}");
			data[&key] = json!(i);
			expanded[&key] = old.clone();
		}
		let packed = compact_provenance(&expanded);
		assert_eq!(packed["v"].as_array().unwrap().len(), 1);
		assert_eq!(packed["x"], json!({}));
		assert!(packed.to_string().len() * 20 < expanded.to_string().len());
		assert_eq!(expand_provenance(&packed, &data).unwrap(), expanded);
		expanded["field0"] = new.clone();
		let packed = compact_provenance(&expanded);
		assert_eq!(packed["v"].as_array().unwrap().len(), 2);
		assert_eq!(packed["x"].as_object().unwrap().len(), 1);
		assert_eq!(expand_provenance(&packed, &data).unwrap(), expanded);
		for stamp in expanded.as_object_mut().unwrap().values_mut() {
			*stamp = new.clone();
		}
		let packed = compact_provenance(&expanded);
		assert_eq!(packed["v"], json!([new]));
		assert_eq!(packed["x"], json!({}));
		assert_eq!(expand_provenance(&packed, &data).unwrap(), expanded);
		assert!(expand_provenance(&json!({"v":[],"x":{}}), &data).is_err());
	}
	#[test]
	fn time_versions_and_commodity_contract() {
		assert_eq!(
			timestamp(&json!("2026-01-01T01:00:00+01:00")).unwrap(),
			timestamp(&json!("2026-01-01 00:00:00")).unwrap()
		);
		assert!(timestamp(&Value::Null).is_err());
		for (v, w) in [
			("4.0.0.1475", "live"),
			("3.8.0.1400", "legacy"),
			("CAPI-Legacy-market", "legacy"),
			("CAPI-Live-market", "live"),
			("CAPI-market", "unknown"),
			("", "unknown"),
		] {
			assert_eq!(world(&json!({"header":{"gameversion":v}})), w);
		}
		assert_eq!(symbol("$gold_name;"), "gold");
		assert_eq!(commodities(&json!([])).unwrap(), json!({}));
		assert!(commodities(&Value::Null).is_err());
		assert!(commodities(&json!([{"name":"Gold","stock":-1}])).is_err());
	}
	#[test]
	fn system_name_is_selected_by_the_eddn_schema_contract() {
		for (schema, field) in [
			("commodity/3", "systemName"),
			("journal/1", "StarSystem"),
			("fssallbodiesfound/1", "SystemName"),
			("fssdiscoveryscan/1", "SystemName"),
			("codexentry/1", "System"),
			("fssbodysignals/1", "StarSystem"),
			("fsssignaldiscovered/1", "StarSystem"),
			("scanbarycentre/1", "StarSystem"),
			("approachsettlement/1", "StarSystem"),
			("navbeaconscan/1", "StarSystem"),
		] {
			let mut v = json!({"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}#"),"message":{}});
			assert!(eddn_system_name(&v).is_err());
			v["message"][field] = json!("Canonical System");
			assert_eq!(eddn_system_name(&v).unwrap(), "Canonical System");
			for alias in ["systemName", "SystemName", "System", "StarSystem"] {
				if alias != field {
					v["message"][alias] = json!("Conflicting Alias");
				}
			}
			assert_eq!(eddn_system_name(&v).unwrap(), "Canonical System");
		}
	}
	#[test]
	fn journal_system_name_compatibility_keeps_the_event_specific_field() {
		for (event, names, expected) in [
			(
				"CodexEntry",
				json!({"System":"Codex System","StarSystem":"Other"}),
				"Codex System",
			),
			(
				"CodexEntry",
				json!({"StarSystem":"Legacy Codex"}),
				"Legacy Codex",
			),
			(
				"FSSDiscoveryScan",
				json!({"SystemName":"Discovery System","StarSystem":"Other"}),
				"Discovery System",
			),
			(
				"FSSAllBodiesFound",
				json!({"SystemName":"Found System","StarSystem":"Other"}),
				"Found System",
			),
			(
				"FSSDiscoveryScan",
				json!({"StarSystem":"Legacy Discovery"}),
				"Legacy Discovery",
			),
			(
				"FSSAllBodiesFound",
				json!({"StarSystem":"Legacy Found"}),
				"Legacy Found",
			),
		] {
			let mut envelope =
				json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","message":names});
			envelope["message"]["event"] = json!(event);
			assert_eq!(eddn_system_name(&envelope).unwrap(), expected);
		}
	}
}
