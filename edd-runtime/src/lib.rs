//! Sets up the PostgreSQL database of the material catalog and of the commanders' indexes,
//! decides which login may do what there, and makes backups of it.
//!
//! This crate is for the person who looks after the database. Its functions are also the
//! commands of [`operator`], which `edd-catalog-cli` offers as
//! `eddington catalog --database NAME runtime ...`. The services of Eddington use only the
//! few functions that check their own login before they start.
//!
//! # Terms
//!
//! - *Operator*: a database user who may change everything here: a superuser, or a member
//!   of the role that owns the database. The services do not run as one.
//! - *Role*: an entry in PostgreSQL's list of users. A role that can log in is a *login*.
//!   Rights are given to a role, and the members of the role have them too.
//! - *Owner role*: owns some of the tables. Nobody logs in as one.
//! - *Capability*: one group of rights that a part of Eddington needs, and the role that
//!   has them. [`ServiceCapability`] lists those for the public data, and
//!   [`CommanderCapability`] those for the private data of a commander. Each service has
//!   a login of its own, which is a member of one capability role and of no other role.
//! - *Binding*: the names of all these roles, as the database has stored them. They
//!   cannot be changed after the first setup.
//! - *Commander*, *profile*, *archive*, *generation* and *authority*: see the terms of
//!   [`edd_commander`].
//!
//! # Which data
//!
//! The *material catalog* is public data about systems and bodies, with the jobs that
//! import and look after it. It is in the schemas `edda_catalog`, `edda_read`,
//! `edda_retention`, `edda_ingestion`, `edda_cache` and `edda_runtime`. A database can
//! also have the index of one or more commanders' journals, in the schema
//! `edda_commander`, and a copy of the journal lines, in `edda_private`, which
//! [`edd_private_journal`] describes. This crate handles no other schemas, such as
//! `galaxy` or that of the accounts. [`backup::backup`] refuses a database that has them.
//!
//! # Setting up a database
//!
//! 1. Create an empty database. Its name must begin with `edda` or `edd` and then `-` or
//!    `_`. The functions of steps 2 and 4 refuse others, so that nobody changes an
//!    unrelated database by mistake.
//! 2. [`configure_roles`] creates the tables and the roles.
//! 3. [`authorize_login`] prepares a login for each service. The operator then sets up
//!    how it authenticates.
//! 4. For each commander, [`configure_commander_profile`] stores the profile and creates
//!    the roles: three of the commander's own, and an owner role that all commanders
//!    share. The module [`commander_operator`] has the steps that follow, and
//!    [`authorize_commander_login`] prepares the logins.
//! 5. For imports into the catalog, store a resource policy: how much space they may use.
//!    Without one, the import worker cannot begin new work. The command
//!    `runtime resource-host` shows the facts about the computer that it needs, and
//!    `resource-configure` stores it from a JSON file with the fields of
//!    [`edd_ingestion::ResourcePolicy`]. `resource-observe` then measures the free space. A
//!    measurement counts for at most 5 minutes, so it is repeated while there are imports.
//!
//! [`migrate`] alone brings the tables of an existing database up to date.
//!
//! # The right to connect
//!
//! No function of this crate gives a login the right to connect to the database. In a new
//! database, PostgreSQL gives it to everybody, as `PUBLIC`. If it was taken away, as
//! [`backup::restore`] does, grant `CONNECT` to the capability roles. Their members then have
//! it too. Also grant it to [`RoleSet::ingestion_owner`], since a function that belongs to
//! this role reads the size of the database. Do not grant it to a login by name:
//! [`backup::backup`] refuses such a login, unless it is one of a commander's and is
//! [listed](backup::BackupOptions::service_connect).
//!
//! # When a function refuses the rights
//!
//! The functions do not repair rights that somebody has changed. The error tells which
//! kind of right is wrong, but not always which role or table has it. Undo the change with
//! `GRANT` or `REVOKE`, and call the function again. No function takes a capability away
//! from a login. For that, use `REVOKE role FROM login` in PostgreSQL.
//!
//! # Checks at the start of a service
//!
//! A service calls [`verify_cache_service`], [`verify_importer_service`] or
//! [`verify_commander_service`] with its own connection, and does not start if the
//! function returns an error. They refuse a login that has too few rights, and also one
//! that has too many, such as that of the operator.
//!
//! # Transactions
//!
//! The functions open a transaction of their own, so a connection without an open one
//! suits all of them. The functions of this page, except for [`storage`], also accept an
//! open [`sqlx::Transaction`], and then work inside it. Do not send `BEGIN` as plain SQL
//! before a call: the functions that change something refuse such a connection.
//!
//! # Reports as JSON
//!
//! Several functions return a [`serde_json::Value`]. It is a report to print for the
//! operator. It never contains a password.
//!
//! # Example
//!
//! The names of the roles can be checked before any database is involved:
//!
//! ```
//! use edd_runtime::RoleSet;
//!
//! let mut roles = RoleSet::default();
//! assert_eq!(roles.cache_runtime, "edda_cache_runtime");
//! roles.validate()?;
//!
//! // Two roles with the same name would mix up their rights.
//! roles.cache_runtime = roles.importer_runtime.clone();
//! assert!(roles.validate().is_err());
//! # Ok::<(), anyhow::Error>(())
//! ```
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
pub mod commander_operator;
pub mod commander_parser;
pub mod operator;
mod operator_file;
mod storage;
pub use storage::storage;
const MIGRATION: &str = include_str!("../../migrations/0015_runtime_role_binding.sql");

/// The names of the six database roles for the public data.
///
/// Three roles own the tables, and three have the rights that a service needs. None of
/// them is the login of a service. See the [crate documentation](crate#terms).
///
/// The [default](Self::default) has the standard names, which begin with `edda_`. Other
/// names are needed if two databases of one PostgreSQL server should have separate roles,
/// since roles belong to the whole server. As JSON, all six fields are required.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RoleSet {
	/// Owns the schemas `edda_catalog`, `edda_read` and `edda_retention`: the public data and
	/// the rules for keeping it. By default `edda_catalog_owner`.
	pub catalog_owner: String,
	/// Owns the schema `edda_ingestion`: the jobs that import data. By default
	/// `edda_ingestion_owner`.
	pub ingestion_owner: String,
	/// Owns the schema `edda_cache`: the state of the cache controller. By default
	/// `edda_cache_owner`.
	pub cache_owner: String,
	/// Has the rights of [`ServiceCapability::Cache`]. By default `edda_cache_runtime`.
	pub cache_runtime: String,
	/// Has the rights of [`ServiceCapability::Importer`]. By default `edda_importer_runtime`.
	pub importer_runtime: String,
	/// Has the rights of [`ServiceCapability::Reader`]. By default `edda_material_reader`.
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
	/// Makes six names that all begin with `prefix`, such as `edda_test_cat_owner`.
	///
	/// It does not check them, so call [`validate`](Self::validate) afterwards. It refuses
	/// a `prefix` such as `test`, since the names of the roles must begin with `edda_` or
	/// `edd_`.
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
	/// Lists the six names, in the order of the fields.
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
	/// Checks that the six names are valid and different.
	///
	/// # Errors
	///
	/// Returns an error if two names are equal, or if one does not begin with `edda_` or
	/// `edd_`, is longer than 63 bytes, or has other characters than lowercase ASCII
	/// letters, digits and underscores.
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
/// Creates the tables of the material catalog, or brings them up to date.
///
/// This includes the tables for imports, for the cache controller and for the binding of
/// the roles, but not those for a commander. If nothing is missing, it changes nothing.
/// It neither creates roles nor grants rights. [`configure_roles`] does both, and calls
/// this function itself.
///
/// The connection needs the rights to create the tables.
///
/// # Errors
///
/// Returns an error if the database cannot be changed, if an applied migration differs
/// from the one that this program has, or if `BEGIN` was sent on the connection as plain
/// SQL.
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
/// Reads the names of the roles that the database is bound to, as a report.
///
/// The report has `configured`. If it is `true`, there are also `version`, and `roles` in
/// the form of a [`RoleSet`]. If it is `false`, [`configure_roles`] was not done yet.
///
/// # Errors
///
/// Returns an error if the database cannot be read, for example because [`migrate`] was
/// not done.
pub async fn role_status(db: &mut PgConnection) -> Result<Value> {
	let row = sqlx::query("SELECT version,roles FROM edda_runtime.role_binding WHERE singleton")
		.fetch_optional(db)
		.await?;
	Ok(row.map_or_else(||json!({"configured":false}), |r|json!({"configured":true,"version":r.get::<i32,_>("version"),"roles":r.get::<Value,_>("roles")})))
}
