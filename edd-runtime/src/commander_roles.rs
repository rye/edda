//! Optional commander profile; never changes the existing six-role binding or
//! implicitly creates a login/credential. Login enrollment is a separate explicit
//! operator action. No default application authority switch occurs.
use crate::{
	CommanderStatus, quote,
	roles::{
		function_grants, metadata_scope, own_schema, safe_role, verify_nondelegating,
		verify_parameter_grants,
	},
};
use anyhow::{Result, ensure};
use edd_commander::{CommanderProfile, CommanderRoles};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row, types::Json};
/// They exist only once the database can hold several commanders.
const SEVERAL: &[&str] = &[
	"edda_commander.current_commander()",
	"edda_commander.lock_key(pg_catalog.int4)",
];
const INGEST: &[&str] = &[
	"edda_commander.current_commander()",
	"edda_commander.lock_key(pg_catalog.int4)",
	"edda_commander.configuration_status()",
	"edda_commander.ingest_profile()",
	"edda_commander.index_artifact(pg_catalog.jsonb,pg_catalog.jsonb)",
	"edda_commander.advance_receipt(pg_catalog.int4)",
	"edda_commander.raw_page(pg_catalog.numeric,pg_catalog.int4)",
	"edda_commander.receipt_status()",
	"edda_commander.receipt_outcome(pg_catalog.uuid)",
	"edda_commander.prepare_receipt(pg_catalog.uuid,pg_catalog.uuid,pg_catalog.jsonb,pg_catalog.jsonb)",
	"edda_commander.commit_receipt(pg_catalog.uuid,pg_catalog.uuid)",
	"edda_commander.abort_receipt(pg_catalog.uuid,pg_catalog.uuid)",
	"edda_commander.lookup_receipts(pg_catalog.jsonb)",
	"edda_commander.lookup_event_sequences(pg_catalog.jsonb)",
	"edda_commander.save_checkpoint(pg_catalog.uuid,pg_catalog.numeric,pg_catalog.numeric,pg_catalog.text,pg_catalog.bytea,pg_catalog.jsonb,pg_catalog.int4,pg_catalog.int4)",
];
const READ: &[&str] = &[
	"edda_commander.configuration_status()",
	"edda_commander.current_commander()",
];
const LEGACY_INGEST: &[&str] = &[
	"edda_commander.configuration_status()",
	"edda_commander.ingest_profile()",
	"edda_commander.index_artifact(pg_catalog.jsonb,pg_catalog.jsonb)",
	"edda_commander.advance_receipt(pg_catalog.int4)",
	"edda_commander.raw_page(pg_catalog.numeric,pg_catalog.int4)",
	"edda_commander.save_checkpoint(pg_catalog.uuid,pg_catalog.numeric,pg_catalog.numeric,pg_catalog.text,pg_catalog.bytea,pg_catalog.jsonb,pg_catalog.int4,pg_catalog.int4)",
];
/// What a login may do with the private data of one commander.
///
/// Each capability is one of the [`CommanderRoles`] of that commander.
/// [`authorize_commander_login`] makes a login a member of it. The server needs three logins
/// for a commander, one for each capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum CommanderCapability {
	/// Adds records to the index and moves the active checkpoint forward.
	Ingest,
	/// Reads the active checkpoint: the state of the commander.
	Reader,
	/// Reads only the commander's position, and when it was reported.
	Interest,
}
impl CommanderCapability {
	fn role(self, roles: &CommanderRoles) -> &str {
		match self {
			Self::Ingest => &roles.ingest,
			Self::Reader => &roles.reader,
			Self::Interest => &roles.interest,
		}
	}
	fn functions(self) -> &'static [&'static str] {
		if matches!(self, Self::Ingest) {
			INGEST
		} else {
			READ
		}
	}
	/// The functions of this capability in the present schema.
	async fn installed_functions(self, db: &mut PgConnection) -> Result<Vec<&'static str>> {
		let several = edd_commander::several_commanders(db).await?;
		Ok(self
			.functions()
			.iter()
			.copied()
			.filter(|function| several || !SEVERAL.contains(function))
			.collect())
	}
	fn view(self) -> &'static str {
		if matches!(self, Self::Interest) {
			"active_interest"
		} else {
			"active_context"
		}
	}
}
pub(crate) async fn operator(db: &mut PgConnection) -> Result<()> {
	let allowed: bool = sqlx::query_scalar(
		"SELECT pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,\
		'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r \
		WHERE r.rolname IN (current_user,session_user)",
	)
	.fetch_one(db)
	.await?;
	ensure!(
		allowed,
		"commander profile setup/audit requires current and session operator authority"
	);
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
async fn audit_capability(
	db: &mut PgConnection,
	role: &str,
	cap: CommanderCapability,
	roles: &CommanderRoles,
) -> Result<()> {
	let bound = cap.role(roles);
	let no_login: bool =
		sqlx::query_scalar("SELECT NOT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1")
			.bind(bound)
			.fetch_one(&mut *db)
			.await?;
	ensure!(no_login, "commander capability must remain NOLOGIN");
	let safe: bool = sqlx::query_scalar(
		"SELECT NOT bool_or(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR \
		rolbypassrls) FROM pg_catalog.pg_roles WHERE rolname=$1",
	)
	.bind(role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(safe, "commander service role is elevated");
	let related: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles r WHERE r.rolname<>$1 AND \
		r.rolname<>$2 AND pg_catalog.pg_has_role($1,r.oid,'MEMBER'))",
	)
	.bind(role)
	.bind(bound)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!related,
		"commander service has unrelated capabilities/owner inheritance"
	);
	verify_nondelegating(db, role, bound).await?;
	verify_parameter_grants(db, role, bound).await?;
	let ddl: bool = sqlx::query_scalar(
		"SELECT pg_catalog.has_database_privilege($1,current_database(),'CREATE') \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n WHERE \
		n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' AND n.nspname NOT IN ('pg_catalog',\
		'information_schema','pg_toast') AND pg_catalog.has_schema_privilege($1,n.oid,\
		'CREATE'))",
	)
	.bind(role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(!ddl, "commander service has database/schema DDL capability");
	let unsafe_tables: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n \
		ON n.oid=c.relnamespace WHERE c.relkind IN ('r','p','v','m','f') AND n.nspname \
		NOT IN ('pg_catalog','information_schema','pg_toast') AND \
		n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' AND \
		((pg_catalog.has_any_column_privilege($1,c.oid,'SELECT') AND \
		NOT(n.nspname='edda_commander' AND c.relname=$2 AND c.relkind='v')) OR \
		pg_catalog.has_table_privilege($1,c.oid,\
		'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') OR \
		pg_catalog.has_any_column_privilege($1,c.oid,'INSERT,UPDATE,REFERENCES')))",
	)
	.bind(role)
	.bind(cap.view())
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!unsafe_tables,
		"commander role has raw/other-scope table or mutation grants"
	);
	let sequence: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n \
		ON n.oid=c.relnamespace WHERE c.relkind='S' AND n.nspname NOT IN ('pg_catalog',\
		'information_schema','pg_toast') AND n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
		AND CASE WHEN c.relkind='S' THEN pg_catalog.has_sequence_privilege($1,c.oid,\
		'SELECT,USAGE,UPDATE') ELSE false END)",
	)
	.bind(role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!sequence,
		"commander service has unrelated persistent sequence grants"
	);
	let required_view = format!("edda_commander.{}", cap.view());
	let view: bool = sqlx::query_scalar("SELECT pg_catalog.has_table_privilege($1,$2,'SELECT')")
		.bind(role)
		.bind(required_view)
		.fetch_one(&mut *db)
		.await?;
	ensure!(view, "commander role lacks fixed projection view");
	let unsafe_function: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n \
		ON n.oid=p.pronamespace WHERE (n.nspname IN ('edda_catalog','edda_retention',\
		'edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander') OR \
		(n.nspname NOT IN ('pg_catalog','information_schema') AND (p.prosecdef OR \
		p.proowner IN (SELECT oid FROM pg_catalog.pg_roles WHERE rolname=$1)))) AND \
		pg_catalog.has_function_privilege($1,p.oid,'EXECUTE') AND \
		NOT(p.oid=ANY(ARRAY(SELECT pg_catalog.to_regprocedure(signature)::pg_catalog.oid \
		FROM pg_catalog.unnest($2::pg_catalog.text[]) signature WHERE \
		pg_catalog.to_regprocedure(signature) IS NOT NULL))))",
	)
	.bind(role)
	.bind(cap.functions())
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!unsafe_function,
		"commander role has a function outside its closed profile"
	);
	let online: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.pending_receipt') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	let required = if matches!(cap, CommanderCapability::Ingest) && !online {
		LEGACY_INGEST.to_vec()
	} else {
		cap.installed_functions(&mut *db).await?
	};
	for function in required {
		let granted: bool =
			sqlx::query_scalar("SELECT pg_catalog.has_function_privilege($1,$2,'EXECUTE')")
				.bind(role)
				.bind(function)
				.fetch_one(&mut *db)
				.await?;
		ensure!(granted, "commander role lacks a required closed port");
	}
	let usage: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname NOT IN \
		('pg_catalog','information_schema','pg_toast','public','edda_commander') AND \
		n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' AND \
		pg_catalog.has_schema_privilege($1,n.oid,'USAGE'))",
	)
	.bind(role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!usage,
		"commander service has another owner's private/public schema usage"
	);
	Ok(())
}
async fn owners(db: &mut PgConnection, roles: &CommanderRoles) -> Result<()> {
	let exists = safe_role(db, &roles.owner, true, false).await?;
	ensure!(exists, "commander owner missing");
	verify_parameter_grants(db, &roles.owner, &roles.owner).await?;
	let unsafe_owner: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n WHERE \
		n.nspname='edda_commander' AND pg_catalog.pg_get_userbyid(n.nspowner)::text<>$1) \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON \
		n.oid=c.relnamespace WHERE n.nspname='edda_commander' AND \
		pg_catalog.pg_get_userbyid(c.relowner)::text<>$1) \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON \
		n.oid=p.pronamespace WHERE n.nspname='edda_commander' AND \
		(pg_catalog.pg_get_userbyid(p.proowner)::text<>$1 OR (p.prosecdef AND NOT \
		EXISTS(SELECT 1 FROM pg_catalog.unnest(p.proconfig) v WHERE \
		v~'^search_path=pg_catalog, ?pg_temp$'))))",
	)
	.bind(&roles.owner)
	.fetch_one(db)
	.await?;
	ensure!(
		!unsafe_owner,
		"commander schema/object owner or definer path is unsafe"
	);
	Ok(())
}
/// The roles that are bound to this profile. Before the database can hold several
/// commanders, the roles that are bound to its only one.
async fn bound_roles(
	db: &mut PgConnection,
	profile_id: uuid::Uuid,
) -> Result<Option<CommanderRoles>> {
	let sql = if edd_commander::several_commanders(&mut *db).await? {
		"SELECT roles FROM edda_commander.role_binding_all \
		WHERE profile_id=$1::text::uuid"
	} else if sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.role_binding') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?
	{
		"SELECT roles FROM edda_commander.role_binding \
		WHERE singleton AND $1::text IS NOT NULL"
	} else {
		return Ok(None);
	};
	let roles: Option<Json<CommanderRoles>> = sqlx::query_scalar(sql)
		.bind(profile_id.to_string())
		.fetch_optional(db)
		.await?;
	Ok(roles.map(|Json(roles)| roles))
}
/// The roles that are bound to any commander.
pub(crate) async fn all_bound_roles(db: &mut PgConnection) -> Result<Vec<CommanderRoles>> {
	let sql = if edd_commander::several_commanders(&mut *db).await? {
		"SELECT roles FROM edda_commander.role_binding_all"
	} else {
		"SELECT roles FROM edda_commander.role_binding"
	};
	let roles: Vec<Json<CommanderRoles>> = sqlx::query_scalar(sql).fetch_all(db).await?;
	Ok(roles.into_iter().map(|Json(roles)| roles).collect())
}
/// The owner role that the commanders beside this profile use.
async fn schema_owner_of_others(
	db: &mut PgConnection,
	profile_id: uuid::Uuid,
) -> Result<Option<String>> {
	if !edd_commander::several_commanders(&mut *db).await? {
		return Ok(None);
	}
	Ok(sqlx::query_scalar(
		"SELECT roles->>'owner' FROM edda_commander.role_binding_all \
		WHERE profile_id<>$1::text::uuid LIMIT 1",
	)
	.bind(profile_id.to_string())
	.fetch_optional(db)
	.await?)
}
/// Chooses the names of a commander's roles, if the operator gives none.
///
/// The result is for [`configure_commander_profile`]. It has
///
/// - the standard names of [`CommanderRoles`], if the database is not set up for
///   [several commanders](edd_commander::setup_several_commanders),
/// - otherwise the roles that are bound to `profile_id`, if there are some,
/// - otherwise names made from those of the first commander, with
///   [`CommanderRoles::for_another`].
///
/// It creates nothing.
///
/// # Errors
///
/// Returns an error if the database cannot be read.
pub async fn default_commander_roles(
	db: &mut PgConnection,
	profile_id: uuid::Uuid,
) -> Result<CommanderRoles> {
	if !edd_commander::several_commanders(&mut *db).await? {
		return Ok(CommanderRoles::default());
	}
	if let Some(bound) = bound_roles(&mut *db, profile_id).await? {
		return Ok(bound);
	}
	let Json(first): Json<CommanderRoles> = sqlx::query_scalar(
		"SELECT b.roles FROM edda_commander.role_binding_all b \
		JOIN edda_commander.profile_all p ON p.id=b.profile_id \
		ORDER BY p.number LIMIT 1",
	)
	.fetch_one(db)
	.await?;
	Ok(first.for_another(profile_id))
}
/// Stores the profile of a commander, and creates the commander's tables and roles.
///
/// Only an operator can call it. The roles cannot log in, and
/// [`authorize_commander_login`] adds logins to them later. All commanders of a database
/// share the owner role. The other three roles must be new, or exist without any rights
/// or members.
///
/// Neither the profile nor the names of the roles can be changed afterwards. If it is
/// repeated with the same values, it checks the roles as [`audit_commander_profile`] does,
/// and brings the tables up to date. It does not repair rights that someone has changed.
///
/// The commander has no index yet. [`edd_commander`] describes the next steps.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the profile or a name of a role is invalid, or differs from the stored one,
/// - the name of the database does not begin with `edda` or `edd` and then `-` or `_`,
/// - there is a commander already, and the database was not set up for
///   [several](edd_commander::setup_several_commanders),
/// - a role is in use for something else, or has more or fewer rights than it should,
/// - the database user is not an operator.
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
pub async fn configure_commander_profile(
	db: &mut PgConnection,
	profile: &CommanderProfile,
	roles: &CommanderRoles,
) -> Result<Value> {
	profile.validate()?;
	roles.validate()?;
	let mut tx = metadata_scope(db).await?;
	let result = async {
		operator(&mut tx).await?;
		let name: String = sqlx::query_scalar("SELECT current_database()")
			.fetch_one(&mut *tx)
			.await?;
		ensure!(
			(name.starts_with("edda_") || name.starts_with("edd_"))
				|| (name.starts_with("edda-") || name.starts_with("edd-")),
			"the name of the database must begin with edda_, edda-, edd_ or edd-"
		);
		edd_commander::ensure_enrollable(&mut tx, profile.profile_id).await?;
		if let Some(existing) = bound_roles(&mut tx, profile.profile_id).await? {
			ensure!(
				existing == *roles,
				"commander capability identities are immutable"
			);
			owners(&mut tx, roles).await?;
			for cap in [
				CommanderCapability::Ingest,
				CommanderCapability::Reader,
				CommanderCapability::Interest,
			] {
				ensure!(
					safe_role(&mut tx, cap.role(roles), false, false).await?,
					"existing commander capability missing"
				);
				audit_capability(&mut tx, cap.role(roles), cap, roles).await?;
			}
		}
		edd_commander::migrate(&mut tx).await?;
		let shared_owner = schema_owner_of_others(&mut tx, profile.profile_id).await?;
		ensure!(
			shared_owner
				.as_ref()
				.is_none_or(|owner| *owner == roles.owner),
			"commanders in one database share their owner role; use the owner of the first \
			commander"
		);
		let old = bound_roles(&mut tx, profile.profile_id).await?;
		if let Some(old) = old {
			ensure!(
				old == *roles,
				"commander capability identities are immutable"
			);
			owners(&mut tx, roles).await?;
			for cap in [
				CommanderCapability::Ingest,
				CommanderCapability::Reader,
				CommanderCapability::Interest,
			] {
				audit_capability(&mut tx, cap.role(roles), cap, roles).await?;
			}
		} else {
			let old_binding: bool = sqlx::query_scalar(
				"SELECT pg_catalog.to_regclass('edda_runtime.role_binding') IS NOT NULL",
			)
			.fetch_one(&mut *tx)
			.await?;
			if old_binding {
				let bound: Option<Value> = sqlx::query_scalar(
					"SELECT roles FROM edda_runtime.role_binding WHERE singleton",
				)
				.fetch_optional(&mut *tx)
				.await?;
				if let Some(bound) = bound {
					let prior: crate::RoleSet = serde_json::from_value(bound)?;
					ensure!(
						roles
							.names()
							.iter()
							.all(|name| !prior.names().iter().any(|old| old == name)),
						"commander roles must not reuse existing public service identities"
					);
				}
			}
			for name in roles.names() {
				if shared_owner.as_deref() == Some(name) {
					continue;
				}
				if safe_role(&mut tx, name, name == roles.owner, false).await? {
					let inert: bool = sqlx::query_scalar(
						"SELECT NOT EXISTS(SELECT 1 FROM pg_catalog.pg_shdepend d JOIN \
						pg_catalog.pg_roles r ON r.oid=d.refobjid WHERE \
						d.refclassid='pg_catalog.pg_authid'::pg_catalog.regclass AND r.rolname=$1) \
						AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m JOIN \
						pg_catalog.pg_roles r ON r.oid=m.roleid OR r.oid=m.member WHERE r.rolname=$1)",
					)
					.bind(name)
					.fetch_one(&mut *tx)
					.await?;
					ensure!(
						inert,
						"new commander binding refuses preexisting effective role \
						capabilities/dependencies"
					);
				} else {
					sqlx::query(sqlx::AssertSqlSafe(format!(
						"CREATE ROLE {} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION \
						NOBYPASSRLS",
						quote(name)?
					)))
					.execute(&mut *tx)
					.await?;
				}
			}
		}
		edd_commander::configure_profile(&mut tx, profile).await?;
		if shared_owner.is_none() {
			own_schema(&mut tx, "edda_commander", &roles.owner).await?;
		}
		for cap in [
			CommanderCapability::Ingest,
			CommanderCapability::Reader,
			CommanderCapability::Interest,
		] {
			let role = quote(cap.role(roles))?;
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"GRANT USAGE ON SCHEMA edda_commander TO {role}"
			)))
			.execute(&mut *tx)
			.await?;
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"GRANT SELECT ON edda_commander.{} TO {role}",
				cap.view()
			)))
			.execute(&mut *tx)
			.await?;
			let functions = cap.installed_functions(&mut tx).await?;
			function_grants(&mut tx, cap.role(roles), &functions).await?;
		}
		sqlx::query(
			"INSERT INTO edda_commander.role_binding(singleton,version,profile_id,roles) \
			VALUES(true,1,$1::text::uuid,$2) ON CONFLICT DO NOTHING",
		)
		.bind(profile.profile_id.to_string())
		.bind(serde_json::to_value(roles)?)
		.execute(&mut *tx)
		.await?;
		owners(&mut tx, roles).await?;
		for cap in [
			CommanderCapability::Ingest,
			CommanderCapability::Reader,
			CommanderCapability::Interest,
		] {
			audit_capability(&mut tx, cap.role(roles), cap, roles).await?;
		}
		Ok::<_, anyhow::Error>(json!({
			"status":"commander_profile_configured",
			"profile_id":profile.profile_id,
			"roles":roles,
			"login_created":false,
			"default_api_activated":false
		}))
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
/// Checks that the roles of a commander have exactly the rights that they should have.
///
/// This is for an operator. It changes nothing, and returns how the commander is set up.
/// If the database holds several commanders, choose one before with
/// [`edd_commander::use_commander`] or [`edd_commander::choose_commander`].
///
/// # Errors
///
/// Returns an error if a role is missing, or has more or fewer rights than it should, if
/// no commander is set up, or if the database user is not an operator.
pub async fn audit_commander_profile(db: &mut PgConnection) -> Result<CommanderStatus> {
	let mut tx = metadata_scope(db).await?;
	let result = async {
		operator(&mut tx).await?;
		let status = CommanderStatus::read(&mut tx).await?;
		let roles = &status.roles;
		owners(&mut tx, roles).await?;
		for cap in [
			CommanderCapability::Ingest,
			CommanderCapability::Reader,
			CommanderCapability::Interest,
		] {
			ensure!(
				safe_role(&mut tx, cap.role(roles), false, false).await?,
				"commander capability missing"
			);
			audit_capability(&mut tx, cap.role(roles), cap, roles).await?;
		}
		Ok::<_, anyhow::Error>(status)
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
async fn login_context(
	db: &mut PgConnection,
	login: &str,
	expected_profile_id: uuid::Uuid,
) -> Result<CommanderRoles> {
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *db)
		.await?;
	operator(db).await?;
	// Keep the same public-runtime -> private-profile lock order as backup.
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *db)
		.await?;
	edd_commander::lock_commander_metadata(&mut *db).await?;
	let status = CommanderStatus::read(db).await?;
	let roles = &status.roles;
	ensure!(
		status.profile_id == expected_profile_id,
		"commander enrollment profile changed"
	);
	ensure!(
		status.physical_rebind_finished(db).await?,
		"commander enrollment refuses unfinished physical rebind"
	);
	ensure!(
		!roles.names().contains(&login),
		"commander login must be distinct from every private owner/capability"
	);
	let public_binding: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_runtime.role_binding') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	if public_binding {
		let public: Option<Value> =
			sqlx::query_scalar("SELECT roles FROM edda_runtime.role_binding WHERE singleton")
				.fetch_optional(&mut *db)
				.await?;
		if let Some(public) = public {
			let public: crate::RoleSet = serde_json::from_value(public)?;
			ensure!(
				!public.names().iter().any(|role| role == login),
				"commander login must be distinct from public service identities"
			);
		}
	}
	// Audit before any role mutation. Existing unsafe grants are refused,
	// rather than repaired by enrollment.
	owners(db, roles).await?;
	for capability in [
		CommanderCapability::Ingest,
		CommanderCapability::Reader,
		CommanderCapability::Interest,
	] {
		ensure!(
			safe_role(db, capability.role(roles), false, false).await?,
			"bound commander capability is missing"
		);
		audit_capability(db, capability.role(roles), capability, roles).await?;
	}
	Ok(status.roles)
}
async fn existing_login_identity(db: &mut PgConnection, login: &str) -> Result<bool> {
	let old = sqlx::query(
		"SELECT oid,rolcanlogin,rolinherit,rolsuper,rolcreatedb,rolcreaterole,\
		rolreplication,rolbypassrls FROM pg_catalog.pg_roles \
		WHERE rolname=$1",
	)
	.bind(login)
	.fetch_optional(&mut *db)
	.await?;
	if let Some(old) = old {
		ensure!(
			old.get::<bool, _>("rolcanlogin")
				&& old.get::<bool, _>("rolinherit")
				&& ![
					"rolsuper",
					"rolcreatedb",
					"rolcreaterole",
					"rolreplication",
					"rolbypassrls"
				]
				.iter()
				.any(|key| old.get::<bool, _>(*key)),
			"existing commander login is not a restricted inheriting login"
		);
		let oid = old.get::<sqlx::postgres::types::Oid, _>("oid");
		let incoming: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE roleid=$1)",
		)
		.bind(oid)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			!incoming,
			"commander login cannot itself be a shared capability"
		);
		// Shared database/tablespace ACL dependencies use dbid=0 too.
		// Permit only this database's ordinary ACL dependency; its exact
		// privileges are separately checked by the capability audit.
		let foreign: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_shdepend d WHERE \
			d.refclassid='pg_catalog.pg_authid'::pg_catalog.regclass AND d.refobjid=$1 AND \
			((d.dbid<>0 AND d.dbid<>(SELECT oid FROM pg_catalog.pg_database WHERE \
			datname=pg_catalog.current_database())) OR (d.dbid=0 AND \
			NOT(d.classid='pg_catalog.pg_database'::pg_catalog.regclass AND d.objid=(SELECT \
			oid FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()) AND \
			d.deptype='a'))))",
		)
		.bind(oid)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			!foreign,
			"commander login has capabilities or ownership outside this database"
		);
		Ok(true)
	} else {
		Ok(false)
	}
}
async fn login_defaults(db: &mut PgConnection, login: &str) -> Result<()> {
	// Cold connections apply persisted defaults before startup audits.
	// Include database-wide defaults for new logins, inspect names/contexts
	// only, and never print a configuration value.
	let unsafe_defaults: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_db_role_setting d CROSS JOIN LATERAL \
		pg_catalog.unnest(d.setconfig) AS config(value) LEFT JOIN pg_catalog.pg_settings \
		s ON \
		pg_catalog.lower(s.name)=pg_catalog.lower(pg_catalog.split_part(config.value,\
		'=',1)) WHERE d.setrole IN (0,(SELECT oid FROM pg_catalog.pg_roles WHERE \
		rolname=$1)) AND d.setdatabase IN (0,(SELECT oid FROM pg_catalog.pg_database \
		WHERE datname=pg_catalog.current_database())) AND s.context IS DISTINCT FROM \
		'user')",
	)
	.bind(login)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!unsafe_defaults,
		"commander login has privileged or unknown persisted configuration"
	);
	Ok(())
}

/// Checks a login that [`authorize_commander_login`] has prepared before.
///
/// This is for an operator. It changes and repairs nothing. `cap` is the capability that
/// the login should have, and `expected_profile_id` is the commander's
/// [`profile_id`](CommanderStatus::profile_id). The result is a report.
///
/// # Errors
///
/// Returns an error, for example, if the login does not exist, has another capability or
/// more rights than it should, or if the commander has another profile ID.
pub async fn audit_commander_login(
	db: &mut PgConnection,
	login: &str,
	cap: CommanderCapability,
	expected_profile_id: uuid::Uuid,
) -> Result<Value> {
	crate::identifier(login)?;
	let mut tx = metadata_scope(db).await?;
	let result = async {
		let roles = login_context(&mut tx, login, expected_profile_id).await?;
		ensure!(
			existing_login_identity(&mut tx, login).await?,
			"existing commander login required; audit never creates enrollment"
		);
		login_defaults(&mut tx, login).await?;
		audit_capability(&mut tx, login, cap, &roles).await?;
		ensure!(
			inherits(&mut tx, login, cap.role(&roles)).await?,
			"commander login must already inherit its selected capability"
		);
		Ok::<_, anyhow::Error>(json!({
			"status": "commander_login_audited",
			"login": login,
			"capability": cap,
			"profile_id": expected_profile_id,
			"mutations_performed": false,
			"connect_grants_changed": false,
			"credentials_read": false,
			"services_started": false,
		}))
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}

/// Whether a login has the rights of a role without `SET ROLE`.
async fn inherits(db: &mut PgConnection, login: &str, role: &str) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT pg_catalog.pg_has_role($1,$2,'USAGE')")
			.bind(login)
			.bind(role)
			.fetch_one(db)
			.await?,
	)
}

/// Limits how long the statements of a login may run and wait for locks in this database.
async fn limit_login(db: &mut PgConnection, login: &str) -> Result<()> {
	let database: String = sqlx::query_scalar("SELECT pg_catalog.current_database()")
		.fetch_one(&mut *db)
		.await?;
	let database = database.replace('"', "\"\"");
	let login = quote(login)?;
	let limits = format!(
		"ALTER ROLE {login} IN DATABASE \"{database}\" SET statement_timeout='5s';\
		ALTER ROLE {login} IN DATABASE \"{database}\" SET lock_timeout='500ms'"
	);
	sqlx::raw_sql(sqlx::AssertSqlSafe(limits))
		.execute(db)
		.await?;
	Ok(())
}

/// Gives a login one capability for a commander, and creates the login if it is missing.
///
/// This is for an operator. A login can have only one capability, and only for one
/// commander. `expected_profile_id` is the commander's
/// [`profile_id`](CommanderStatus::profile_id), which guards against the wrong database.
/// Repeating the call changes nothing. The result is a report.
///
/// A new login gets no password. The operator sets up how it authenticates, and cares for
/// its [right to connect](crate#the-right-to-connect). If the function creates the login, it
/// also sets two limits for it in this database: 5 seconds for a statement and 500
/// milliseconds for waiting for a lock. A login that existed keeps its own.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the name does not follow the rules of [`RoleSet::validate`](crate::RoleSet::validate),
///   or is that of one of Eddington's roles,
/// - the login has another capability or other rights already. The right to connect to
///   another database, granted by name, is one of these,
/// - a rebind of the commander was started and not finished,
/// - the commander has another profile ID, or the database user is not an operator.
pub async fn authorize_commander_login(
	db: &mut PgConnection,
	login: &str,
	cap: CommanderCapability,
	expected_profile_id: uuid::Uuid,
) -> Result<Value> {
	crate::identifier(login)?;
	let mut tx = metadata_scope(db).await?;
	let result = async {
		let roles = login_context(&mut tx, login, expected_profile_id).await?;
		let created = !existing_login_identity(&mut tx, login).await?;
		if created {
			let create = format!(
				"CREATE ROLE {} LOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE \
				NOREPLICATION NOBYPASSRLS",
				quote(login)?
			);
			sqlx::query(sqlx::AssertSqlSafe(create))
				.execute(&mut *tx)
				.await?;
		}
		login_defaults(&mut tx, login).await?;
		let bound = cap.role(&roles);
		let grant = format!("GRANT {} TO {}", quote(bound)?, quote(login)?);
		sqlx::query(sqlx::AssertSqlSafe(grant))
			.execute(&mut *tx)
			.await?;
		audit_capability(&mut tx, login, cap, &roles).await?;
		ensure!(
			inherits(&mut tx, login, bound).await?,
			"commander login must inherit its selected capability without SET ROLE"
		);
		if created {
			limit_login(&mut tx, login).await?;
		}
		Ok::<_, anyhow::Error>(json!({
			"status": "commander_login_authorized",
			"login": login,
			"capability": cap,
			"profile_id": expected_profile_id,
			"login_created": created,
			"connect_grants_changed": false,
			"authority_changed": false,
			"services_started": false,
			"credentials": "use separately managed PostgreSQL authentication; \
				no password was created or exposed",
		}))
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
/// Checks the login of this connection, and that the commander is ready for a service.
///
/// A service calls it before it starts, once with the login of each capability. The
/// result tells how the commander is set up. The function changes nothing.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the login does not have the capability `cap`, or has more rights than it should,
/// - the tables are too old for the server,
/// - a rebind or a parser upgrade was started and not finished,
/// - this program does not support the parser or reducer version of the active generation.
pub async fn verify_commander_service(
	db: &mut PgConnection,
	cap: CommanderCapability,
) -> Result<CommanderStatus> {
	let mut tx = metadata_scope(db).await?;
	let result = async {
		let online: bool = sqlx::query_scalar(
			"SELECT pg_catalog.to_regclass('edda_commander.pending_receipt') IS NOT NULL",
		)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			online,
			"the tables for the commander's index are missing, or too old for the server (they need migration 27); \"eddington catalog runtime commander configure\" with the commander's files creates or updates them"
		);
		let status = CommanderStatus::read(&mut tx).await?;
		ensure!(
			status.physical_rebind_finished(&mut tx).await?,
			"the restored copy of this commander is not ready; run \"eddington catalog runtime commander rebind-physical\" again before you start the server"
		);
		ensure!(
			status.authority_upgrade_finished(&mut tx).await?,
			"the parser upgrade of this commander is not finished; run \"eddington catalog runtime commander parser upgrade\" again with the same plan before you start the server"
		);
		let roles = &status.roles;
		owners(&mut tx, roles).await?;
		let bound = cap.role(roles);
		ensure!(
			safe_role(&mut tx, bound, false, false).await?,
			"selected commander capability is missing or unsafe"
		);
		audit_capability(&mut tx, bound, cap, roles).await?;
		let identities =
			sqlx::query("SELECT current_user::text AS current,session_user::text AS session")
				.fetch_one(&mut *tx)
				.await?;
		for identity in [
			identities.get::<String, _>("current"),
			identities.get::<String, _>("session"),
		] {
			ensure!(
				identity != bound && !roles.names().contains(&identity.as_str()),
				"commander runtime must use a distinct restricted login"
			);
			let member: bool = sqlx::query_scalar("SELECT pg_catalog.pg_has_role($1,$2,'MEMBER')")
				.bind(&identity)
				.bind(bound)
				.fetch_one(&mut *tx)
				.await?;
			ensure!(member, "login lacks bound commander capability");
			audit_capability(&mut tx, &identity, cap, roles).await?;
		}
		status.require_supported_generation()?;
		Ok::<_, anyhow::Error>(status)
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
