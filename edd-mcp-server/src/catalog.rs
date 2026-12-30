//! Bounded catalog read port. No migrations, importer or source-provider calls.
use anyhow::{Context, Result, ensure};
use edd_catalog::read::{LookupOutcome, SystemLookup, SystemMatch};
use edd_domain::PositionLy;
use edd_domain::confirmed_location::{self, DecodeError};
use edd_search::{PublicCenterAlternative, PublicCenterLookup, PublicCenterMatch};
use serde_json::{Value, json};
use sqlx::{Connection, PgPool, postgres::PgConnectOptions};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) use crate::catalog_args::{BodyArgs, CoverageArgs, LookupArgs, SearchArgs};
fn center_alternative(system: SystemMatch) -> PublicCenterAlternative {
	PublicCenterAlternative {
		system_address: system.system_address,
		name: system.name,
		position_ly: system.position_ly,
	}
}

/// What a center needs of the catalog's answer. The sources of an unresolved system stay out.
fn center_lookup(lookup: SystemLookup) -> PublicCenterLookup {
	PublicCenterLookup {
		catalog_generation: lookup.catalog_generation,
		found: match lookup.outcome {
			LookupOutcome::Resolved(system) => {
				PublicCenterMatch::Resolved(center_alternative(system))
			}
			LookupOutcome::Ambiguous {
				alternatives,
				has_more,
			} => PublicCenterMatch::Ambiguous {
				alternatives: alternatives.into_iter().map(center_alternative).collect(),
				has_more,
			},
			LookupOutcome::NotFound => PublicCenterMatch::NotFound,
			LookupOutcome::Unresolved { .. } => PublicCenterMatch::Unresolved,
		},
	}
}

#[derive(Clone)]
pub(crate) struct Catalog {
	pool: PgPool,
}
impl Catalog {
	/// Fixed bounded dependency probe; never imports, scans or admits demand.
	pub(crate) async fn ready(&self) -> Result<()> {
		tokio::time::timeout(Duration::from_millis(750), async {
			let mut db = self
				.pool
				.acquire()
				.await
				.context("catalog reader unavailable")?;
			let mut tx = db.begin().await?;
			sqlx::query("SET TRANSACTION READ ONLY")
				.execute(&mut *tx)
				.await?;
			sqlx::query("SET LOCAL statement_timeout='250ms'")
				.execute(&mut *tx)
				.await?;
			sqlx::query("SET LOCAL lock_timeout='100ms'")
				.execute(&mut *tx)
				.await?;
			let generation: Option<i64> = sqlx::query_scalar(
				"SELECT generation FROM edda_catalog.catalog_state WHERE singleton",
			)
			.fetch_optional(&mut *tx)
			.await?;
			ensure!(
				generation.is_some_and(|generation| generation >= 0),
				"catalog readiness state unavailable"
			);
			tx.commit().await?;
			Ok::<_, anyhow::Error>(())
		})
		.await
		.context("catalog readiness deadline exceeded")?
	}
	pub(crate) async fn resolve_center(
		&self,
		selector: &edd_search::PublicCenterSelector,
	) -> Result<edd_search::PublicCenterResolution> {
		selector.validate()?;
		let lookup_selector = match selector {
			edd_search::PublicCenterSelector::SystemAddress { system_address } => {
				edd_catalog::read::SystemSelector::Address {
					system_address: *system_address,
				}
			}
			edd_search::PublicCenterSelector::SystemName { name } => {
				edd_catalog::read::SystemSelector::Name { name: name.clone() }
			}
		};
		let mut db = self
			.pool
			.acquire()
			.await
			.context("catalog reader unavailable")?;
		let lookup = edd_catalog::read::resolve_system(
			&mut db,
			&lookup_selector,
			edd_search::MAX_CENTER_ALTERNATIVES,
		)
		.await
		.context("public center lookup failed")?;
		edd_search::resolve_public_center(selector, center_lookup(lookup))
	}
	pub(crate) async fn system(&self, args: &LookupArgs) -> Result<Value> {
		let selector = args.selector()?;
		let mut db = self
			.pool
			.acquire()
			.await
			.context("catalog reader unavailable")?;
		edd_catalog::read::read_system(&mut db, &selector, args.limit).await
	}
	pub(crate) async fn route_body_lists(
		&self,
		addresses: &[edd_domain::SystemAddress],
	) -> Result<
		std::collections::HashMap<edd_domain::SystemAddress, edd_catalog::read::RouteBodyList>,
	> {
		let mut db = self
			.pool
			.acquire()
			.await
			.context("catalog reader unavailable")?;
		edd_catalog::read::read_route_body_lists(&mut db, addresses).await
	}
	pub(crate) async fn body(&self, args: &BodyArgs) -> Result<Value> {
		let selector = edd_catalog::read::SystemSelector::Address {
			system_address: args.system_address.parse()?,
		};
		let mut db = self
			.pool
			.acquire()
			.await
			.context("catalog reader unavailable")?;
		edd_catalog::read::read_body(
			&mut db,
			&selector,
			edd_domain::GameBodyId(args.game_body_id),
		)
		.await
	}
	pub(crate) async fn coverage(&self, args: &CoverageArgs) -> Result<Value> {
		let address = args.system_address.parse()?;
		let mut db = self
			.pool
			.acquire()
			.await
			.context("catalog reader unavailable")?;
		edd_catalog::coverage_for_system(&mut db, address, args.limit).await
	}
	pub(crate) fn new(database: &str, user: &str) -> Result<Self> {
		ensure!(
			!database.is_empty() && !["postgres", "template0", "template1"].contains(&database),
			"use a dedicated Eddington catalog database"
		);
		ensure!(!user.is_empty(), "catalog reader user is required");
		let options = PgConnectOptions::new()
			.database(database)
			.username(user)
			.application_name("edd-mcp-catalog");
		let pool = edd_catalog::reader_scope::public_reader_pool(
			options,
			"catalog requires a restricted read-only role; unsafe reachable capabilities refused",
			None,
		);
		Ok(Self { pool })
	}

	pub(crate) async fn search(
		&self,
		args: &SearchArgs,
		center: PositionLy,
		metadata: Value,
	) -> Result<Value> {
		self.search_at_generation(args, center, metadata, None)
			.await
	}
	pub(crate) async fn search_at_generation(
		&self,
		args: &SearchArgs,
		center: PositionLy,
		metadata: Value,
		center_generation: Option<i64>,
	) -> Result<Value> {
		let mut db = self
			.pool
			.acquire()
			.await
			.context("catalog reader unavailable; check database and restricted query role")?;
		let mut query =
			edd_search::MaterialQuery::new(center, args.radius_ly, &args.material, args.limit);
		query.filters = args.filters();
		query.cursor = args.cursor.clone();
		query.resolved_center_generation = center_generation;
		let page = edd_search::search_material(&mut db, &query)
			.await
			.map_err(|error| {
				if let Some(error) = error.downcast_ref::<edd_search::QueryError>() {
					anyhow::anyhow!(*error)
				} else {
					anyhow::anyhow!("catalog search failed")
				}
			})?;
		let mut result = serde_json::to_value(page)?;
		result["center_context"] = metadata;
		result["query_executed"] = json!(true);
		Ok(result)
	}
}

pub(crate) fn confirmed_center(value: &Value) -> Result<(PositionLy, Value)> {
	let now = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs();
	confirmed_center_at(value, now)
}

fn confirmed_center_at(value: &Value, now: u64) -> Result<(PositionLy, Value)> {
	let location = confirmed_location::decode(value, now).map_err(|error| match error {
		DecodeError::MissingLocation | DecodeError::InvalidLocation => anyhow::anyhow!(
			"center_unavailable: no confirmed commander location; no target or default substituted"
		),
		DecodeError::MissingCoordinates | DecodeError::WrongCoordinateCount => {
			anyhow::anyhow!("center_unavailable: confirmed coordinates missing")
		}
		DecodeError::InvalidCoordinate(_) | DecodeError::NonFiniteCoordinates => error.into(),
	})?;
	Ok((
		location.position,
		json!({
			"kind":"commander_api",
			"system_name":location.fields.get("system_name"),
			"system_address":location.fields.get("system_address"),
			"observed_at":location.observed_at,
			"source_age_seconds":location.source_age.seconds(),
			"source_age_status":location.source_age.status(),
			"received_at_unix":location.received_at_unix,
			"receipt_age_seconds":location.receipt_age.seconds(),
			"receipt_age_status":location.receipt_age.status(),
			"location_sequence":location.fields.get("sequence"),
			"transport_gap":value.get("transport_gap"),
			"policy":"last confirmed position accepted regardless of age; no live collector update required"
		}),
	))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn catalog_uses_the_lazy_public_reader_baseline() {
		let catalog = Catalog::new("fixture_catalog", "fixture_reader").unwrap();
		let options = catalog.pool.connect_options();
		assert_eq!(options.get_database(), Some("fixture_catalog"));
		assert_eq!(options.get_username(), "fixture_reader");
		assert_eq!(options.get_application_name(), Some("edd-mcp-catalog"));
		assert_eq!(
			options.get_options(),
			Some(
				"-c default_transaction_read_only=on -c statement_timeout=5000 -c idle_in_transaction_session_timeout=10000 -c search_path=pg_catalog,public"
			)
		);
		assert_eq!(catalog.pool.options().get_max_connections(), 2);
		assert_eq!(
			catalog.pool.options().get_acquire_timeout(),
			Duration::from_secs(3)
		);
		assert_eq!(catalog.pool.size(), 0);
	}

	#[test]
	fn catalog_requires_a_dedicated_database_and_user() {
		for database in ["", "postgres", "template0", "template1"] {
			assert_eq!(
				Catalog::new(database, "fixture_reader")
					.err()
					.unwrap()
					.to_string(),
				"use a dedicated Eddington catalog database"
			);
		}
		assert_eq!(
			Catalog::new("fixture_catalog", "")
				.err()
				.unwrap()
				.to_string(),
			"catalog reader user is required"
		);
	}

	#[test]
	fn missing_confirmed_location_never_uses_target_or_explicit_coordinates() {
		for context in [
			json!({"target":{"star_pos_ly":[1,2,3]}}),
			json!({"confirmed_location":null, "coords":{"x":0,"y":0,"z":0}}),
		] {
			assert_eq!(
				confirmed_center(&context).unwrap_err().to_string(),
				"center_unavailable: no confirmed commander location; no target or default substituted"
			);
		}
		assert_eq!(
			confirmed_center(&json!({"confirmed_location":{"star_pos_ly":[]}}))
				.unwrap_err()
				.to_string(),
			"center_unavailable: confirmed coordinates missing"
		);
	}

	#[test]
	fn confirmed_center_retains_metadata_and_independent_ages() {
		let context = json!({
			"confirmed_location":{
				"star_pos_ly":[1,-2,3],
				"system_name":"Synthetic last location",
				"system_address":"18446744073709551615",
				"observed_at":"1970-01-01T00:16:41Z",
				"received_at_unix":110,
				"sequence":40
			},
			"transport_gap":false,
			"warnings":[]
		});
		let (center, metadata) = confirmed_center_at(&context, 1000).unwrap();
		assert_eq!((center.x, center.y, center.z), (1.0, -2.0, 3.0));
		assert_eq!(
			metadata,
			json!({
				"kind":"commander_api",
				"system_name":"Synthetic last location",
				"system_address":"18446744073709551615",
				"observed_at":"1970-01-01T00:16:41Z",
				"source_age_seconds":null,
				"source_age_status":"future_timestamp",
				"received_at_unix":110,
				"receipt_age_seconds":890,
				"receipt_age_status":"known",
				"location_sequence":40,
				"transport_gap":false,
				"policy":"last confirmed position accepted regardless of age; no live collector update required"
			})
		);
	}
}
