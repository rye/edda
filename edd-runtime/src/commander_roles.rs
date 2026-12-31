//! Optional commander profile; never changes the existing six-role binding or
//! implicitly creates a login/credential. Login enrollment is a separate explicit
//! operator action. No default application authority switch occurs.
use crate::{
	CommanderStatus, quote,
	roles::{
		RoleKind, ensure_database_name, finish, function_grants, is_operator, lock_public_data,
		metadata_scope, own_schema, public_roles, safe_role, verify_nondelegating,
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
	const ALL: [Self; 3] = [Self::Ingest, Self::Reader, Self::Interest];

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
	ensure!(
		is_operator(db).await?,
		"commander profile setup/audit requires current and session operator authority"
	);
	Ok(())
}

/// Checks that a role has the rights of one capability, and no others.
///
/// `role` is the capability role itself, or a login that is a member of it. PostgreSQL
/// answers for the rights that a role has in effect: its own, those of the roles that it
/// inherits from, and those of `PUBLIC`.
///
/// Each step is one rule with an error of its own, and the first broken rule decides which
/// error the operator sees.
async fn audit_capability(
	db: &mut PgConnection,
	role: &str,
	cap: CommanderCapability,
	roles: &CommanderRoles,
) -> Result<()> {
	let bound = cap.role(roles);
	require_no_login(db, bound).await?;
	refuse_elevated_role(db, role).await?;
	refuse_other_memberships(db, role, bound).await?;
	verify_nondelegating(db, role, bound).await?;
	verify_parameter_grants(db, role, bound).await?;
	refuse_creating_objects(db, role).await?;
	refuse_other_table_rights(db, role, cap).await?;
	refuse_sequence_rights(db, role).await?;
	require_view(db, role, cap).await?;
	refuse_other_functions(db, role, cap).await?;
	require_functions(db, role, cap).await?;
	refuse_other_schemas(db, role).await
}

/// Nobody may log in as the capability role itself, only as a member of it.
async fn require_no_login(db: &mut PgConnection, bound: &str) -> Result<()> {
	let no_login: bool =
		sqlx::query_scalar("SELECT NOT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1")
			.bind(bound)
			.fetch_one(db)
			.await?;
	ensure!(no_login, "commander capability must remain NOLOGIN");
	Ok(())
}

/// Attributes such as `SUPERUSER` or `CREATEROLE` would let a role go around its grants.
async fn refuse_elevated_role(db: &mut PgConnection, role: &str) -> Result<()> {
	let safe: bool = sqlx::query_scalar(
		"SELECT NOT bool_or(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR \
			rolbypassrls) \
		FROM pg_catalog.pg_roles WHERE rolname=$1",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(safe, "commander service role is elevated");
	Ok(())
}

/// The role may be a member of its own capability only, also not through another role.
async fn refuse_other_memberships(db: &mut PgConnection, role: &str, bound: &str) -> Result<()> {
	let related: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles r \
			WHERE r.rolname<>$1 AND r.rolname<>$2 \
			AND pg_catalog.pg_has_role($1,r.oid,'MEMBER'))",
	)
	.bind(role)
	.bind(bound)
	.fetch_one(db)
	.await?;
	ensure!(
		!related,
		"commander service has unrelated capabilities/owner inheritance"
	);
	Ok(())
}

/// The role may not create schemas in the database, or anything in a schema. Temporary
/// schemas and PostgreSQL's own do not count.
async fn refuse_creating_objects(db: &mut PgConnection, role: &str) -> Result<()> {
	let ddl: bool = sqlx::query_scalar(
		"SELECT pg_catalog.has_database_privilege($1,current_database(),'CREATE') \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n \
			WHERE n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
			AND n.nspname NOT IN ('pg_catalog','information_schema','pg_toast') \
			AND pg_catalog.has_schema_privilege($1,n.oid,'CREATE'))",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(!ddl, "commander service has database/schema DDL capability");
	Ok(())
}

/// The role may read the one view of its capability. It may read no other table or view,
/// not even a single column, and change none.
async fn refuse_other_table_rights(
	db: &mut PgConnection,
	role: &str,
	cap: CommanderCapability,
) -> Result<()> {
	let unsafe_tables: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE c.relkind IN ('r','p','v','m','f') \
			AND n.nspname NOT IN ('pg_catalog','information_schema','pg_toast') \
			AND n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
			AND ((pg_catalog.has_any_column_privilege($1,c.oid,'SELECT') \
					AND NOT(n.nspname='edda_commander' AND c.relname=$2 AND c.relkind='v')) \
				OR pg_catalog.has_table_privilege($1,c.oid,\
					'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') \
				OR pg_catalog.has_any_column_privilege($1,c.oid,'INSERT,UPDATE,REFERENCES')))",
	)
	.bind(role)
	.bind(cap.view())
	.fetch_one(db)
	.await?;
	ensure!(
		!unsafe_tables,
		"commander role has raw/other-scope table or mutation grants"
	);
	Ok(())
}

/// No capability needs a sequence.
async fn refuse_sequence_rights(db: &mut PgConnection, role: &str) -> Result<()> {
	let sequence: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE c.relkind='S' \
			AND n.nspname NOT IN ('pg_catalog','information_schema','pg_toast') \
			AND n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
			AND CASE WHEN c.relkind='S' \
				THEN pg_catalog.has_sequence_privilege($1,c.oid,'SELECT,USAGE,UPDATE') \
				ELSE false END)",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(
		!sequence,
		"commander service has unrelated persistent sequence grants"
	);
	Ok(())
}

/// The role must be able to read the view of its capability.
async fn require_view(db: &mut PgConnection, role: &str, cap: CommanderCapability) -> Result<()> {
	let required_view = format!("edda_commander.{}", cap.view());
	let view: bool = sqlx::query_scalar("SELECT pg_catalog.has_table_privilege($1,$2,'SELECT')")
		.bind(role)
		.bind(required_view)
		.fetch_one(db)
		.await?;
	ensure!(view, "commander role lacks fixed projection view");
	Ok(())
}

/// The role may call no other function of Eddington than those of its capability.
///
/// In other schemas, it may not call functions that run with the rights of their owner, or
/// that belong to the role. A function of the capability that is not installed yet is
/// left out of the comparison: its ID would be `NULL`, and a comparison with `NULL` would
/// hide a function that should be refused.
async fn refuse_other_functions(
	db: &mut PgConnection,
	role: &str,
	cap: CommanderCapability,
) -> Result<()> {
	let unsafe_function: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p \
			JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace \
			WHERE (n.nspname IN ('edda_catalog','edda_retention','edda_ingestion',\
					'edda_cache','edda_runtime','edda_private','edda_commander') \
				OR (n.nspname NOT IN ('pg_catalog','information_schema') \
					AND (p.prosecdef OR p.proowner IN (\
						SELECT oid FROM pg_catalog.pg_roles WHERE rolname=$1)))) \
			AND pg_catalog.has_function_privilege($1,p.oid,'EXECUTE') \
			AND NOT(p.oid=ANY(ARRAY(\
				SELECT pg_catalog.to_regprocedure(signature)::pg_catalog.oid \
				FROM pg_catalog.unnest($2::pg_catalog.text[]) signature \
				WHERE pg_catalog.to_regprocedure(signature) IS NOT NULL))))",
	)
	.bind(role)
	.bind(cap.functions())
	.fetch_one(db)
	.await?;
	ensure!(
		!unsafe_function,
		"commander role has a function outside its closed profile"
	);
	Ok(())
}

/// The role must be able to call each function of its capability that the present tables
/// have.
async fn require_functions(
	db: &mut PgConnection,
	role: &str,
	cap: CommanderCapability,
) -> Result<()> {
	let online = has_online_receipts(db).await?;
	let required = if matches!(cap, CommanderCapability::Ingest) && !online {
		LEGACY_INGEST.to_vec()
	} else {
		cap.installed_functions(db).await?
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
	Ok(())
}

/// The role may use the schemas `edda_commander` and `public`, but no other one that is
/// not PostgreSQL's own.
async fn refuse_other_schemas(db: &mut PgConnection, role: &str) -> Result<()> {
	let usage: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n \
			WHERE n.nspname NOT IN \
				('pg_catalog','information_schema','pg_toast','public','edda_commander') \
			AND n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
			AND pg_catalog.has_schema_privilege($1,n.oid,'USAGE'))",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(
		!usage,
		"commander service has another owner's private/public schema usage"
	);
	Ok(())
}

/// Whether the tables can take journal records one after another, as the server needs it.
/// Older ones, from before migration 27, have only some of the functions in [`INGEST`].
async fn has_online_receipts(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.pending_receipt') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}

/// Checks the owner role, and that everything in the schema `edda_commander` belongs to it.
///
/// A function that runs with the rights of its owner must also have a fixed search path.
/// Otherwise its caller could make it use other tables or functions than it was written for.
async fn audit_owner(db: &mut PgConnection, roles: &CommanderRoles) -> Result<()> {
	let exists = safe_role(db, &roles.owner, RoleKind::Owner).await?;
	ensure!(exists, "commander owner missing");
	verify_parameter_grants(db, &roles.owner, &roles.owner).await?;
	let unsafe_owner: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n \
			WHERE n.nspname='edda_commander' \
			AND pg_catalog.pg_get_userbyid(n.nspowner)::text<>$1) \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE n.nspname='edda_commander' \
			AND pg_catalog.pg_get_userbyid(c.relowner)::text<>$1) \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_proc p \
			JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace \
			WHERE n.nspname='edda_commander' \
			AND (pg_catalog.pg_get_userbyid(p.proowner)::text<>$1 \
				OR (p.prosecdef AND NOT EXISTS(\
					SELECT 1 FROM pg_catalog.unnest(p.proconfig) v \
					WHERE v~'^search_path=pg_catalog, ?pg_temp$'))))",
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

/// Checks the owner role and the rights of the three capability roles.
async fn audit_roles(db: &mut PgConnection, roles: &CommanderRoles) -> Result<()> {
	audit_owner(db, roles).await?;
	for cap in CommanderCapability::ALL {
		audit_capability(db, cap.role(roles), cap, roles).await?;
	}
	Ok(())
}

/// Checks the roles as [`audit_roles`] does, and each capability role with [`safe_role`]
/// before its rights.
///
/// This is for roles that were set up earlier, since somebody can have dropped one or made
/// it a member of another role. `missing` is the error if a capability role does not exist.
async fn audit_existing_roles(
	db: &mut PgConnection,
	roles: &CommanderRoles,
	missing: &'static str,
) -> Result<()> {
	audit_owner(db, roles).await?;
	for cap in CommanderCapability::ALL {
		let role = cap.role(roles);
		ensure!(safe_role(db, role, RoleKind::Capability).await?, missing);
		audit_capability(db, role, cap, roles).await?;
	}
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
pub async fn configure_commander_profile(
	db: &mut PgConnection,
	profile: &CommanderProfile,
	roles: &CommanderRoles,
) -> Result<Value> {
	profile.validate()?;
	roles.validate()?;
	let mut tx = metadata_scope(db).await?;
	let result = configure_in_transaction(&mut tx, profile, roles).await;
	finish(tx, result).await
}

/// The steps of [`configure_commander_profile`]. If one fails, the caller must undo all.
async fn configure_in_transaction(
	db: &mut PgConnection,
	profile: &CommanderProfile,
	roles: &CommanderRoles,
) -> Result<Value> {
	operator(db).await?;
	let database: String = sqlx::query_scalar("SELECT current_database()")
		.fetch_one(&mut *db)
		.await?;
	ensure_database_name(&database)?;
	edd_commander::ensure_enrollable(db, profile.profile_id).await?;

	// Look at existing roles before the migration, so that it does not work on tables
	// whose rights somebody has changed.
	if let Some(bound) = bound_roles(db, profile.profile_id).await? {
		ensure_same_roles(&bound, roles)?;
		audit_existing_roles(db, roles, "existing commander capability missing").await?;
	}
	edd_commander::migrate(db).await?;

	let shared_owner = schema_owner_of_others(db, profile.profile_id).await?;
	ensure!(
		shared_owner
			.as_ref()
			.is_none_or(|owner| *owner == roles.owner),
		"commanders in one database share their owner role; use the owner of the first \
		commander"
	);
	// The migration can have changed the tables and functions, so check the roles again.
	if let Some(bound) = bound_roles(db, profile.profile_id).await? {
		ensure_same_roles(&bound, roles)?;
		audit_roles(db, roles).await?;
	} else {
		refuse_public_service_roles(db, roles).await?;
		create_roles(db, roles, shared_owner.as_deref()).await?;
	}

	edd_commander::configure_profile(db, profile).await?;
	if shared_owner.is_none() {
		own_schema(db, "edda_commander", &roles.owner).await?;
	}
	grant_capabilities(db, roles).await?;
	sqlx::query(
		"INSERT INTO edda_commander.role_binding(singleton,version,profile_id,roles) \
		VALUES(true,1,$1::text::uuid,$2) ON CONFLICT DO NOTHING",
	)
	.bind(profile.profile_id.to_string())
	.bind(serde_json::to_value(roles)?)
	.execute(&mut *db)
	.await?;
	audit_roles(db, roles).await?;
	Ok(json!({
		"status":"commander_profile_configured",
		"profile_id":profile.profile_id,
		"roles":roles,
		"login_created":false,
		"default_api_activated":false
	}))
}

fn ensure_same_roles(bound: &CommanderRoles, requested: &CommanderRoles) -> Result<()> {
	ensure!(
		bound == requested,
		"commander capability identities are immutable"
	);
	Ok(())
}

/// A role of the public services, used for a commander too, would give them private data.
async fn refuse_public_service_roles(db: &mut PgConnection, roles: &CommanderRoles) -> Result<()> {
	if let Some(public) = public_roles(db).await? {
		ensure!(
			roles
				.names()
				.iter()
				.all(|name| !public.names().iter().any(|used| used == name)),
			"commander roles must not reuse existing public service identities"
		);
	}
	Ok(())
}

/// Creates the roles of a new commander. A role that exists already must be unused.
///
/// `shared_owner` is the owner role of the commanders that the database has already. It is
/// in use, and stays as it is.
async fn create_roles(
	db: &mut PgConnection,
	roles: &CommanderRoles,
	shared_owner: Option<&str>,
) -> Result<()> {
	for name in roles.names() {
		if shared_owner == Some(name) {
			continue;
		}
		let kind = if name == roles.owner {
			RoleKind::Owner
		} else {
			RoleKind::Capability
		};
		if safe_role(db, name, kind).await? {
			refuse_used_role(db, name).await?;
		} else {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"CREATE ROLE {} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION \
				NOBYPASSRLS",
				quote(name)?
			)))
			.execute(&mut *db)
			.await?;
		}
	}
	Ok(())
}

/// The role may own nothing, have no rights and be in no membership, in any database of
/// the server. Otherwise the commander's data would be open to whoever uses it already.
async fn refuse_used_role(db: &mut PgConnection, name: &str) -> Result<()> {
	let inert: bool = sqlx::query_scalar(
		"SELECT NOT EXISTS(SELECT 1 FROM pg_catalog.pg_shdepend d \
			JOIN pg_catalog.pg_roles r ON r.oid=d.refobjid \
			WHERE d.refclassid='pg_catalog.pg_authid'::pg_catalog.regclass \
			AND r.rolname=$1) \
		AND NOT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m \
			JOIN pg_catalog.pg_roles r ON r.oid=m.roleid OR r.oid=m.member \
			WHERE r.rolname=$1)",
	)
	.bind(name)
	.fetch_one(db)
	.await?;
	ensure!(
		inert,
		"new commander binding refuses preexisting effective role \
		capabilities/dependencies"
	);
	Ok(())
}

/// Gives each capability role the right to use the schema, to read its one view, and to
/// call its functions.
async fn grant_capabilities(db: &mut PgConnection, roles: &CommanderRoles) -> Result<()> {
	for cap in CommanderCapability::ALL {
		let role = quote(cap.role(roles))?;
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"GRANT USAGE ON SCHEMA edda_commander TO {role}"
		)))
		.execute(&mut *db)
		.await?;
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"GRANT SELECT ON edda_commander.{} TO {role}",
			cap.view()
		)))
		.execute(&mut *db)
		.await?;
		let functions = cap.installed_functions(db).await?;
		function_grants(db, cap.role(roles), &functions).await?;
	}
	Ok(())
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
		audit_existing_roles(&mut tx, &status.roles, "commander capability missing").await?;
		Ok(status)
	}
	.await;
	finish(tx, result).await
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
	lock_public_data(db).await?;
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
	if let Some(public) = public_roles(db).await? {
		ensure!(
			!public.names().iter().any(|role| role == login),
			"commander login must be distinct from public service identities"
		);
	}
	// Audit before any role mutation. Existing unsafe grants are refused,
	// rather than repaired by enrollment.
	audit_existing_roles(db, roles, "bound commander capability is missing").await?;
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
	finish(tx, result).await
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
	finish(tx, result).await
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
		ensure!(
			has_online_receipts(&mut tx).await?,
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
		audit_owner(&mut tx, roles).await?;
		let bound = cap.role(roles);
		ensure!(
			safe_role(&mut tx, bound, RoleKind::Capability).await?,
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
	finish(tx, result).await
}
