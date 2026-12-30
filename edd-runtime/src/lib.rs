//! Shared migration/credential boundaries. No source, journal or policy SQL.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
mod commander_roles;
mod commander_status;
mod roles;
mod service_capability;
pub use commander_roles::{
	CommanderCapability, audit_commander_login, audit_commander_profile, authorize_commander_login,
	configure_commander_profile, default_commander_roles, verify_commander_service,
};
pub use commander_status::CommanderStatus;
pub use roles::{
	BoundConfiguration, authorize_login, configure_roles, verify_bound_configuration,
	verify_cache_service, verify_importer_service,
};
pub use service_capability::ServiceCapability;
pub mod backup;
pub mod commander_lifecycle;
pub use commander_lifecycle::{
	commander_abort_building_generations, commander_configure_generation_policy,
	commander_generation_lifecycle_status, commander_plan_generation_abort,
	commander_plan_generation_reclaim, commander_reclaim_generation_checkpoints,
	commander_setup_generation_abort, commander_setup_generation_lifecycle,
};
pub mod commander_operator;
pub mod commander_parser;
pub use commander_operator::{rebind_commander_physical, rebind_commander_physical_with_hook};
pub use commander_parser::{
	commander_plan_parser_upgrade, commander_setup_parser_upgrade, commander_upgrade_parser,
	commander_upgrade_parser_with_hook,
};
pub mod operator;
mod storage;
pub use storage::storage;
const MIGRATION: &str = include_str!("../../migrations/0015_runtime_role_binding.sql");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RoleSet {
	pub catalog_owner: String,
	pub ingestion_owner: String,
	pub cache_owner: String,
	pub cache_runtime: String,
	pub importer_runtime: String,
	pub public_reader: String,
}
impl Default for RoleSet {
	fn default() -> Self {
		Self {
			catalog_owner: "edda_catalog_owner".into(),
			ingestion_owner: "edda_ingestion_owner".into(),
			cache_owner: "edda_cache_owner".into(),
			cache_runtime: "edda_cache_runtime".into(),
			importer_runtime: "edda_importer_runtime".into(),
			public_reader: "edda_material_reader".into(),
		}
	}
}
impl RoleSet {
	#[must_use]
	pub fn with_prefix(prefix: &str) -> Self {
		Self {
			catalog_owner: format!("{prefix}_cat_owner"),
			ingestion_owner: format!("{prefix}_ing_owner"),
			cache_owner: format!("{prefix}_cache_owner"),
			cache_runtime: format!("{prefix}_cache"),
			importer_runtime: format!("{prefix}_importer"),
			public_reader: format!("{prefix}_reader"),
		}
	}
	#[must_use]
	pub fn names(&self) -> Vec<String> {
		vec![
			self.catalog_owner.clone(),
			self.ingestion_owner.clone(),
			self.cache_owner.clone(),
			self.cache_runtime.clone(),
			self.importer_runtime.clone(),
			self.public_reader.clone(),
		]
	}
	/// Checks that the roles have valid and different names.
	///
	/// # Errors
	/// Returns an error if role identifiers are invalid or alias one another.
	pub fn validate(&self) -> Result<()> {
		let names = self.names();
		for name in &names {
			identifier(name)?;
		}
		ensure!(
			names
				.iter()
				.collect::<std::collections::BTreeSet<_>>()
				.len()
				== names.len(),
			"capability and owner role names must be distinct"
		);
		Ok(())
	}
}
fn identifier(name: &str) -> Result<()> {
	ensure!(
		(name.starts_with("edda_") || name.starts_with("edd_"))
			&& name.len() <= 63
			&& name
				.bytes()
				.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
		"managed SQL identifiers require a bounded edd_ prefix"
	);
	Ok(())
}
fn quote(name: &str) -> Result<String> {
	identifier(name)?;
	Ok(format!("\"{name}\""))
}
/// Brings the schema of the runtime roles up to date, after the cache schema that it needs.
///
/// # Errors
/// Returns an error if schema migration or migration preflight fails.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	edd_pg_session::ensure_typed_or_idle_connection(db)
		.await
		.context("runtime migration requires an idle connection or SQLx-owned transaction")?;
	edd_cache::migrate(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *tx)
		.await?;
	let hash = format!("{:x}", Sha256::digest(MIGRATION.as_bytes()));
	let old: Option<String> =
		sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=15")
			.fetch_optional(&mut *tx)
			.await?;
	if let Some(old) = old {
		ensure!(
			old == hash,
			"runtime role migration differs from applied source"
		);
	} else {
		sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
		sqlx::query("INSERT INTO edda_catalog.schema_migration VALUES(15,$1)")
			.bind(hash)
			.execute(&mut *tx)
			.await?;
	}
	tx.commit().await?;
	Ok(())
}
/// Reads which roles the database is set up with.
///
/// # Errors
/// Returns an error if the database cannot report the current role configuration.
pub async fn role_status(db: &mut PgConnection) -> Result<Value> {
	let row = sqlx::query("SELECT version,roles FROM edda_runtime.role_binding WHERE singleton")
		.fetch_optional(db)
		.await?;
	Ok(row.map_or_else(||json!({"configured":false}), |r|json!({"configured":true,"version":r.get::<i32,_>("version"),"roles":r.get::<Value,_>("roles")})))
}
