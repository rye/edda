use crate::{RoleSet, ServiceCapability, identifier, migrate, quote};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};

const PUBLIC_READS: &str = "edda_catalog.system_catalog,edda_catalog.system_positions,edda_catalog.system_source,edda_catalog.source_artifact,edda_catalog.body_catalog,edda_catalog.body_observation,edda_catalog.body_material_observation,edda_read.latest_body_observation,edda_catalog.catalog_state,edda_catalog.source_system_coverage,edda_catalog.system_name_alias,edda_catalog.system_provider_alias,edda_catalog.system_identity_observation,edda_catalog.position_selection,edda_catalog.body_identity_observation,edda_catalog.body_provider_alias,edda_catalog.material_definition,edda_catalog.unresolved_material_observation,edda_read.active_system_identity_observation,edda_read.active_body_identity_observation,edda_catalog.source_projection_activation,edda_read.unresolved_public_summary";
const CACHE_TABLE_READS: &str = "edda_cache.policy,edda_cache.interest,edda_cache.pin,edda_cache.demand,edda_cache.demand_key,edda_cache.demand_work";
const CACHE_RUNTIME_FUNCTIONS: &[&str] = &[
	"edda_cache.accept_interest(pg_catalog.jsonb)",
	"edda_cache.consume_rate(pg_catalog.text)",
	"edda_cache.queue_demand_work(pg_catalog.uuid,pg_catalog.numeric)",
	"edda_cache.withdraw_demand_interests(pg_catalog.text[])",
	"edda_cache.set_background_work(pg_catalog.numeric[])",
	"edda_cache.refresh_protection()",
	"edda_cache.execute_saved_plan(pg_catalog.uuid,pg_catalog.int8)",
	"edda_cache.select_watermark_plan(pg_catalog.text,pg_catalog.int8,pg_catalog.int4,pg_catalog.int4,pg_catalog.int4,pg_catalog.int4,pg_catalog.int8,pg_catalog.int4)",
	"edda_retention.plan_eviction(pg_catalog.int8[],pg_catalog.text,pg_catalog.int4,pg_catalog.int4)",
	"edda_retention.guard_status()",
	"edda_ingestion.work_states(pg_catalog.text[])",
	"edda_ingestion.resource_admission(pg_catalog.int8,pg_catalog.int8,pg_catalog.int8)",
];
const IMPORTER_RUNTIME_FUNCTIONS: &[&str] = &[
	"edda_catalog.begin_leased_import(pg_catalog.text,pg_catalog.int8,pg_catalog.text,pg_catalog.text,pg_catalog.text)",
	"edda_catalog.apply_leased_record(pg_catalog.uuid,pg_catalog.text,pg_catalog.text)",
	"edda_catalog.finish_leased_import(pg_catalog.uuid,pg_catalog.text)",
	"edda_retention.invalidate_guards()",
	"edda_ingestion.work_key(pg_catalog.text[],pg_catalog.text)",
	"edda_ingestion.choose_source(pg_catalog.text)",
	"edda_ingestion.refresh_work_interests()",
	"edda_ingestion.enqueue_interest(pg_catalog.jsonb,pg_catalog.text,pg_catalog.int4,pg_catalog.timestamptz)",
	"edda_ingestion.withdraw_interests(pg_catalog.text[])",
	"edda_ingestion.retain_interest_jobs(pg_catalog.text,pg_catalog.text[])",
	"edda_ingestion.work_states(pg_catalog.text[])",
	"edda_ingestion.active_lease_systems()",
	"edda_ingestion.resource_admission(pg_catalog.int8,pg_catalog.int8,pg_catalog.int8)",
	"edda_ingestion.reserve_resources(pg_catalog.int8,pg_catalog.int4)",
	"edda_ingestion.release_resources(pg_catalog.uuid)",
	"edda_ingestion.validate_resource_reservation(pg_catalog.uuid)",
];
/// What the owner of the cache needs from the other two owners: to protect data that is in
/// use, to remove data, and to ask for imports.
const CACHE_OWNER_FUNCTIONS: &[&str] = &[
	"edda_retention.replace_guards(bigint,bigint,text,integer,bigint[],text[])",
	"edda_retention.guard_status()",
	"edda_retention.execute_eviction(uuid,bigint)",
	"edda_retention.completed_eviction(pg_catalog.uuid,pg_catalog.int8)",
	"edda_retention.invalidate_guards()",
	"edda_retention.select_watermark_plan(\
		pg_catalog.text,pg_catalog.int8,pg_catalog.int4,pg_catalog.int4,pg_catalog.int4,\
		pg_catalog.int4,pg_catalog.int8,pg_catalog.int8,pg_catalog.int4,pg_catalog.float8[],\
		pg_catalog.int8,pg_catalog.int8,pg_catalog.text)",
	"edda_ingestion.enqueue_interest(jsonb,text,integer,timestamp with time zone)",
	"edda_ingestion.withdraw_interests(text[])",
	"edda_ingestion.retain_interest_jobs(text,text[])",
	"edda_ingestion.work_states(text[])",
	"edda_ingestion.active_lease_systems()",
	"edda_ingestion.resource_admission(pg_catalog.int8,pg_catalog.int8,pg_catalog.int8)",
	"edda_ingestion.watermark_resource_snapshot()",
];
/// What the owner of the catalog needs from that of the jobs, to import for a job.
const CATALOG_OWNER_FUNCTIONS: &[&str] = &[
	"edda_ingestion.catalog_import_claim(\
		pg_catalog.text,pg_catalog.int8,pg_catalog.text,pg_catalog.text)",
	"edda_ingestion.catalog_import_commit(pg_catalog.jsonb,pg_catalog.jsonb)",
];
/// What the owner of the jobs needs from that of the catalog, to finish a job.
const INGESTION_OWNER_FUNCTIONS: &[&str] = &[
	"edda_catalog.import_completion_ready(\
		pg_catalog.text,pg_catalog.int8,pg_catalog.text,pg_catalog.jsonb)",
	"edda_catalog.prepared_manifest_usable(pg_catalog.jsonb)",
];

/// What one of the managed roles is for. [`safe_role`] accepts different things for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoleKind {
	/// Owns tables and functions. It may have no members, since they would have all its
	/// rights.
	Owner,
	/// Has the rights of a service, whose login is a member of it.
	Capability,
	/// As [`Capability`](Self::Capability), for the role that reads the public data. Only
	/// this one may log in itself.
	Reader,
}

/// The six roles, in the order in which they are checked and created.
fn managed_roles(roles: &RoleSet) -> [(&str, RoleKind); 6] {
	[
		(&roles.catalog_owner, RoleKind::Owner),
		(&roles.ingestion_owner, RoleKind::Owner),
		(&roles.cache_owner, RoleKind::Owner),
		(&roles.cache_runtime, RoleKind::Capability),
		(&roles.importer_runtime, RoleKind::Capability),
		(&roles.public_reader, RoleKind::Reader),
	]
}

/// The schemas that the owner roles own, each with its owner.
fn managed_schemas(roles: &RoleSet) -> [(&'static str, &str); 5] {
	[
		("edda_catalog", &roles.catalog_owner),
		("edda_read", &roles.catalog_owner),
		("edda_retention", &roles.catalog_owner),
		("edda_ingestion", &roles.ingestion_owner),
		("edda_cache", &roles.cache_owner),
	]
}

pub(crate) async fn verify_parameter_grants(
	db: &mut PgConnection,
	role: &str,
	bound_role: &str,
) -> Result<()> {
	// Parameter ACLs were added in PostgreSQL15. Older servers cannot grant
	// these superuser-only settings to ordinary service roles at all.
	let supported: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('pg_catalog.pg_parameter_acl') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	if !supported {
		return Ok(());
	}
	// Inspect explicit grants, not has_parameter_privilege(SET) for every GUC:
	// ordinary USERSET defaults are intentionally available to unprivileged
	// users. Unknown extension GUCs with explicit grants fail closed. PUBLIC
	// is grantee0; the sole permitted inherited capability is checked as well.
	let dangerous: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_parameter_acl p CROSS JOIN LATERAL \
		pg_catalog.aclexplode(p.paracl) a LEFT JOIN pg_catalog.pg_settings s ON \
		pg_catalog.lower(s.name)=pg_catalog.lower(p.parname) WHERE (a.grantee=0 OR \
		a.grantee IN (SELECT oid FROM pg_catalog.pg_roles WHERE rolname IN ($1,$2))) AND \
		(a.privilege_type='ALTER SYSTEM' OR (a.privilege_type='SET' AND s.context IS \
		DISTINCT FROM 'user') OR a.is_grantable))",
	)
	.bind(role)
	.bind(bound_role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!dangerous,
		"service role has privileged, unknown or delegating parameter grants"
	);
	Ok(())
}

pub(crate) async fn verify_nondelegating(
	db: &mut PgConnection,
	role: &str,
	bound_role: &str,
) -> Result<()> {
	let admin_option: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m JOIN \
		pg_catalog.pg_roles member ON member.oid=m.member JOIN pg_catalog.pg_roles \
		capability ON capability.oid=m.roleid WHERE m.admin_option AND \
		(member.rolname=$1 OR capability.rolname=$2))",
	)
	.bind(role)
	.bind(bound_role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!admin_option,
		"service capability or login can delegate SQL role membership"
	);
	// Check the login and its sole allowed capability explicitly: grant options
	// need not be inherited to be usable after SET ROLE to that capability.
	for grantee in [role, bound_role] {
		let tables: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n \
			ON n.oid=c.relnamespace WHERE n.nspname NOT IN ('pg_catalog',\
			'information_schema','pg_toast') AND n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
			AND CASE WHEN c.relkind IN ('r','p','v','m','f') THEN \
			(pg_catalog.has_table_privilege($1,c.oid,'SELECT WITH GRANT OPTION,INSERT WITH \
			GRANT OPTION,UPDATE WITH GRANT OPTION,DELETE WITH GRANT OPTION,TRUNCATE WITH \
			GRANT OPTION,REFERENCES WITH GRANT OPTION,TRIGGER WITH GRANT \
			OPTION') OR pg_catalog.has_any_column_privilege($1,c.oid,'SELECT WITH GRANT \
			OPTION,INSERT WITH GRANT OPTION,UPDATE WITH GRANT OPTION,REFERENCES WITH GRANT \
			OPTION')) WHEN c.relkind='S' THEN pg_catalog.has_sequence_privilege($1,c.oid,'SELECT \
			WITH GRANT OPTION,UPDATE WITH GRANT OPTION,USAGE WITH GRANT OPTION') ELSE false \
			END)",
		)
		.bind(grantee)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			!tables,
			"service role can delegate table/column/sequence privileges"
		);
		let functions: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n \
			ON n.oid=p.pronamespace WHERE n.nspname NOT IN ('pg_catalog',\
			'information_schema','pg_toast') AND n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' \
			AND pg_catalog.has_function_privilege($1,p.oid,'EXECUTE WITH GRANT OPTION'))",
		)
		.bind(grantee)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			!functions,
			"service role can delegate function capabilities"
		);
		let namespaces: bool = sqlx::query_scalar(
			"SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),\
			'CREATE WITH GRANT OPTION,CONNECT WITH GRANT OPTION,TEMPORARY WITH GRANT \
			OPTION') \
			OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname NOT IN \
			('pg_catalog','information_schema','pg_toast') AND \
			n.nspname!~'^pg_(temp|toast_temp)_[0-9]+$' AND \
			pg_catalog.has_schema_privilege($1,n.oid,\
			'CREATE WITH GRANT OPTION,USAGE WITH GRANT OPTION'))",
		)
		.bind(grantee)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			!namespaces,
			"service role can delegate schema/database privileges"
		);
	}
	Ok(())
}

/// Checks that a role has the rights of one capability, and no others.
///
/// `role` is `bound_role`, which is the role of the capability, or a login that is a member
/// of it. All functions of the capability must be installed.
///
/// Evaluate effective grants, including column-only and inherited grants,
/// without relying on current schema USAGE. Dormant private grants must not
/// become active merely because later enrollment supplies schema access.
async fn verify_capability_grants(
	db: &mut PgConnection,
	role: &str,
	capability: ServiceCapability,
	bound_role: &str,
) -> Result<()> {
	verify_capability_grants_mode(db, role, capability, bound_role, MissingFunctions::Refuse).await
}

/// What a check does if the database does not have all functions of a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingFunctions {
	/// Startup and post-migrate verification require the complete current set.
	Refuse,
	/// An old bound profile is audited before installing new migrations. Only
	/// that preflight permits not-yet-installed ports.
	Accept,
}

struct CapabilityRestrictions {
	/// Schemas whose tables the role must not read.
	unreadable: &'static [&'static str],
	/// Schemas whose tables the role must not change.
	unwritable: &'static [&'static str],
	/// Schemas the role must not use at all.
	unusable: &'static [&'static str],
	/// The only functions the role can run, all of them required.
	functions: &'static [&'static str],
}

fn capability_restrictions(capability: ServiceCapability) -> CapabilityRestrictions {
	match capability {
		ServiceCapability::Cache => CapabilityRestrictions {
			unreadable: &[
				"edda_ingestion",
				"edda_retention",
				"edda_private",
				"edda_commander",
			],
			unwritable: &[
				"edda_catalog",
				"edda_read",
				"edda_retention",
				"edda_ingestion",
				"edda_runtime",
				"edda_private",
				"edda_commander",
			],
			unusable: &["edda_private", "edda_commander"],
			functions: CACHE_RUNTIME_FUNCTIONS,
		},
		ServiceCapability::Importer => CapabilityRestrictions {
			unreadable: &[
				"edda_cache",
				"edda_retention",
				"edda_private",
				"edda_commander",
			],
			unwritable: &[
				"edda_catalog",
				"edda_read",
				"edda_retention",
				"edda_runtime",
				"edda_cache",
				"edda_private",
				"edda_commander",
			],
			unusable: &["edda_cache", "edda_private", "edda_commander"],
			functions: IMPORTER_RUNTIME_FUNCTIONS,
		},
		ServiceCapability::Reader => CapabilityRestrictions {
			unreadable: &[
				"edda_ingestion",
				"edda_cache",
				"edda_retention",
				"edda_runtime",
				"edda_private",
				"edda_commander",
			],
			unwritable: &[
				"edda_catalog",
				"edda_read",
				"edda_retention",
				"edda_ingestion",
				"edda_runtime",
				"edda_cache",
				"edda_private",
				"edda_commander",
			],
			unusable: &[
				"edda_ingestion",
				"edda_cache",
				"edda_retention",
				"edda_runtime",
				"edda_private",
				"edda_commander",
			],
			functions: &[],
		},
	}
}

/// The steps of [`verify_capability_grants`].
///
/// Each step is one rule with an error of its own, and the first broken rule decides which
/// error the operator sees.
async fn verify_capability_grants_mode(
	db: &mut PgConnection,
	role: &str,
	capability: ServiceCapability,
	bound_role: &str,
	missing: MissingFunctions,
) -> Result<()> {
	if capability != ServiceCapability::Reader {
		require_no_login(db, bound_role).await?;
	}
	let CapabilityRestrictions {
		unreadable,
		unwritable,
		unusable,
		functions,
	} = capability_restrictions(capability);
	let functions = installed_functions(db, functions, missing).await?;
	refuse_other_memberships(db, role, bound_role).await?;
	verify_nondelegating(db, role, bound_role).await?;
	verify_parameter_grants(db, role, bound_role).await?;
	refuse_private_reads(db, role, capability, unreadable).await?;
	refuse_private_schemas(db, role, unusable).await?;
	refuse_table_changes(db, role, unwritable).await?;
	match capability {
		ServiceCapability::Importer => refuse_resource_changes(db, role).await?,
		ServiceCapability::Cache => refuse_cache_administration(db, role).await?,
		ServiceCapability::Reader => {}
	}
	refuse_creating_objects(db, role).await?;
	refuse_other_functions(db, role, &functions).await?;
	require_functions(db, role, &functions).await
}

/// Nobody may log in as the capability role itself, only as a member of it.
async fn require_no_login(db: &mut PgConnection, bound_role: &str) -> Result<()> {
	let can_login: bool =
		sqlx::query_scalar("SELECT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1")
			.bind(bound_role)
			.fetch_one(db)
			.await?;
	ensure!(
		!can_login,
		"service capabilities must be NOLOGIN; enroll a distinct service login"
	);
	Ok(())
}

/// Those of the `functions` that the database has.
///
/// The later rules use only these, because [`refuse_other_functions`] compares the IDs of
/// functions. NULL OIDs must never weaken the unexpected-function predicate through SQL
/// three-valued logic.
async fn installed_functions(
	db: &mut PgConnection,
	functions: &[&str],
	missing: MissingFunctions,
) -> Result<Vec<String>> {
	let installed: Vec<String> = sqlx::query_scalar(
		"SELECT signature \
		FROM pg_catalog.unnest($1::pg_catalog.text[]) signature \
		WHERE pg_catalog.to_regprocedure(signature) IS NOT NULL",
	)
	.bind(functions)
	.fetch_all(db)
	.await?;
	ensure!(
		missing == MissingFunctions::Accept || installed.len() == functions.len(),
		"service profile lacks a required installed function"
	);
	Ok(installed)
}

/// The role may be a member of its own capability only, also not through another role.
async fn refuse_other_memberships(
	db: &mut PgConnection,
	role: &str,
	bound_role: &str,
) -> Result<()> {
	let extra_membership: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles r \
			WHERE r.rolname<>$1 AND r.rolname<>$2 \
			AND pg_catalog.pg_has_role($1,r.oid,'MEMBER'))",
	)
	.bind(role)
	.bind(bound_role)
	.fetch_one(db)
	.await?;
	ensure!(
		!extra_membership,
		"service role has unrelated transitive capabilities"
	);
	Ok(())
}

/// The role may read no table in the `unreadable` schemas, not even a single column.
///
/// Some tables in other schemas are private too. The query names them, or the only ones in
/// a schema that are not.
async fn refuse_private_reads(
	db: &mut PgConnection,
	role: &str,
	capability: ServiceCapability,
	unreadable: &[&str],
) -> Result<()> {
	let private_read: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE c.relkind IN ('r','p','v','m','f') \
			AND (n.nspname=ANY($2::pg_catalog.text[]) \
				OR (n.nspname='edda_catalog' AND c.relname='source_sphere') \
				OR ($3='cache' AND n.nspname='edda_cache' AND c.relname NOT IN \
					('policy','interest','pin','demand','demand_key','demand_work')) \
				OR ($3='importer' AND n.nspname='edda_ingestion' AND c.relname NOT IN \
					('source_reference','source_access','source_scope','work','attempt',\
					'work_interest')) \
				OR ($3<>'reader' AND n.nspname='edda_runtime' AND c.relname<>'role_binding')) \
			AND pg_catalog.has_any_column_privilege($1,c.oid,'SELECT'))",
	)
	.bind(role)
	.bind(unreadable)
	.bind(capability.as_str())
	.fetch_one(db)
	.await?;
	ensure!(
		!private_read,
		"service role has forbidden private table/column reads"
	);
	Ok(())
}

/// The role may not use the `unusable` schemas at all.
async fn refuse_private_schemas(
	db: &mut PgConnection,
	role: &str,
	unusable: &[&str],
) -> Result<()> {
	let private_usage: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n \
			WHERE n.nspname=ANY($2::pg_catalog.text[]) \
			AND pg_catalog.has_schema_privilege($1,n.oid,'USAGE'))",
	)
	.bind(role)
	.bind(unusable)
	.fetch_one(db)
	.await?;
	ensure!(
		!private_usage,
		"service role has forbidden private schema access"
	);
	Ok(())
}

/// The role may change no table in the `unwritable` schemas, not even a single column.
async fn refuse_table_changes(
	db: &mut PgConnection,
	role: &str,
	unwritable: &[&str],
) -> Result<()> {
	let cross_owner_write: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE c.relkind IN ('r','p','v','m','f') \
			AND (n.nspname=ANY($2::pg_catalog.text[]) \
				OR (n.nspname='edda_catalog' AND c.relname='source_sphere')) \
			AND (pg_catalog.has_table_privilege($1,c.oid,\
					'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') \
				OR pg_catalog.has_any_column_privilege($1,c.oid,'INSERT,UPDATE,REFERENCES')))",
	)
	.bind(role)
	.bind(unwritable)
	.fetch_one(db)
	.await?;
	ensure!(
		!cross_owner_write,
		"service role has forbidden table/column mutation rights"
	);
	Ok(())
}

/// The import worker may change tables of the jobs, but not those that decide how much
/// space imports may use. The operator sets these limits.
async fn refuse_resource_changes(db: &mut PgConnection, role: &str) -> Result<()> {
	let resource_write: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE n.nspname='edda_ingestion' \
			AND c.relname IN \
				('resource_policy','resource_observation','resource_reservation') \
			AND (pg_catalog.has_table_privilege($1,c.oid,\
					'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') \
				OR pg_catalog.has_any_column_privilege($1,c.oid,'INSERT,UPDATE,REFERENCES')))",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(
		!resource_write,
		"importer role has operator-only resource mutation rights"
	);
	Ok(())
}

/// In its own schema, the cache controller may only add demands and their keys, and change
/// the progress of a demand: the four columns that the query names.
async fn refuse_cache_administration(db: &mut PgConnection, role: &str) -> Result<()> {
	let administrative: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE n.nspname='edda_cache' AND c.relkind IN ('r','p','v','m','f') \
			AND ((c.relname NOT IN ('demand','demand_key') \
					AND (pg_catalog.has_table_privilege($1,c.oid,\
							'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') \
						OR pg_catalog.has_any_column_privilege($1,c.oid,\
							'INSERT,UPDATE,REFERENCES'))) \
				OR (c.relname IN ('demand','demand_key') \
					AND pg_catalog.has_table_privilege($1,c.oid,\
						'UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER')) \
				OR (c.relname='demand_key' \
					AND pg_catalog.has_any_column_privilege($1,c.oid,'UPDATE,REFERENCES')) \
				OR (c.relname='demand' AND EXISTS(\
					SELECT 1 FROM pg_catalog.pg_attribute a \
					WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped \
					AND ((a.attname NOT IN ('state','phase','checked_at','systems') \
							AND pg_catalog.has_column_privilege($1,c.oid,a.attnum,'UPDATE')) \
						OR pg_catalog.has_column_privilege($1,c.oid,a.attnum,\
							'REFERENCES'))))))",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(
		!administrative,
		"cache role has operator-only or unfrozen demand mutation rights"
	);
	Ok(())
}

/// The role may not create schemas in the database, or anything in `public` or in one of
/// Eddington's schemas.
async fn refuse_creating_objects(db: &mut PgConnection, role: &str) -> Result<()> {
	let ddl: bool = sqlx::query_scalar(
		"SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),\
			'CREATE') \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n \
			WHERE n.nspname IN ('public','edda_catalog','edda_read','edda_retention',\
				'edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander') \
			AND pg_catalog.has_schema_privilege($1,n.oid,'CREATE'))",
	)
	.bind(role)
	.fetch_one(db)
	.await?;
	ensure!(!ddl, "service role has managed schema/database DDL rights");
	Ok(())
}

/// The role may call no other function of Eddington than the `allowed` ones.
///
/// In the catalog, this is only about functions that run with the rights of their owner.
/// All of `allowed` must be installed, see [`installed_functions`].
async fn refuse_other_functions(
	db: &mut PgConnection,
	role: &str,
	allowed: &[String],
) -> Result<()> {
	let unexpected_function: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p \
			JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace \
			WHERE (n.nspname IN ('edda_retention','edda_ingestion','edda_cache',\
					'edda_runtime','edda_private','edda_commander') \
				OR (n.nspname='edda_catalog' AND p.prosecdef)) \
			AND pg_catalog.has_function_privilege($1,p.oid,'EXECUTE') \
			AND NOT(p.oid=ANY(ARRAY(\
				SELECT pg_catalog.to_regprocedure(signature)::pg_catalog.oid \
				FROM pg_catalog.unnest($2::pg_catalog.text[]) signature))))",
	)
	.bind(role)
	.bind(allowed)
	.fetch_one(db)
	.await?;
	ensure!(
		!unexpected_function,
		"service role has a function outside its closed capability allowlist"
	);
	Ok(())
}

/// The role must be able to call each of the functions.
async fn require_functions(db: &mut PgConnection, role: &str, functions: &[String]) -> Result<()> {
	for function in functions {
		let granted: bool =
			sqlx::query_scalar("SELECT pg_catalog.has_function_privilege($1,$2,'EXECUTE')")
				.bind(role)
				.bind(function)
				.fetch_one(&mut *db)
				.await?;
		ensure!(granted, "service role lacks a required closed capability");
	}
	Ok(())
}

/// Whether a managed role exists. Refuses one that has too much power for its kind, or
/// that is a member of another role.
///
/// The rights of the role on tables and functions are not checked here.
pub(crate) async fn safe_role(db: &mut PgConnection, name: &str, kind: RoleKind) -> Result<bool> {
	let row = sqlx::query(
		"SELECT oid,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,\
		rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1",
	)
	.bind(name)
	.fetch_optional(&mut *db)
	.await?;
	let Some(row) = row else {
		return Ok(false);
	};
	ensure!(
		![
			"rolsuper",
			"rolcreatedb",
			"rolcreaterole",
			"rolreplication",
			"rolbypassrls"
		]
		.iter()
		.any(|key| row.get::<bool, _>(*key)),
		"managed role has elevated cluster capabilities"
	);
	if kind != RoleKind::Reader {
		ensure!(
			!row.get::<bool, _>("rolcanlogin"),
			"managed owner/capability roles must not log in"
		);
	}
	if kind == RoleKind::Owner {
		// Definers run with this identity, so its privileged GUC grants are
		// part of the service boundary even though no login inherits it.
		verify_parameter_grants(db, name, name).await?;
	}
	let memberships: i64 = sqlx::query_scalar(
		"SELECT pg_catalog.count(*) FROM pg_catalog.pg_auth_members \
		WHERE member=$1 OR ($2 AND roleid=$1)",
	)
	.bind(row.get::<sqlx::postgres::types::Oid, _>("oid"))
	.bind(kind == RoleKind::Owner)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		memberships == 0,
		"managed role has unexpected memberships; ownership cannot be shared with runtime callers"
	);
	Ok(true)
}

async fn exec(db: &mut PgConnection, sql: String) -> Result<()> {
	sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(db).await?;
	Ok(())
}
async fn public_reads(db: &mut PgConnection, role: &str) -> Result<()> {
	let role = quote(role)?;
	exec(
		db,
		format!(
			"GRANT USAGE ON SCHEMA edda_catalog,edda_read TO {role};\
			GRANT SELECT ON {PUBLIC_READS} TO {role};"
		),
	)
	.await
}
pub(crate) async fn function_grants(
	db: &mut PgConnection,
	role: &str,
	functions: &[&str],
) -> Result<()> {
	let role = quote(role)?;
	for function in functions {
		exec(
			db,
			format!("GRANT EXECUTE ON FUNCTION {function} TO {role}"),
		)
		.await?;
	}
	Ok(())
}
pub(crate) async fn own_schema(db: &mut PgConnection, schema: &str, owner: &str) -> Result<()> {
	let current: String = sqlx::query_scalar("SELECT current_user::pg_catalog.text")
		.fetch_one(&mut *db)
		.await?;
	let previous: String = sqlx::query_scalar(
		"SELECT pg_catalog.pg_get_userbyid(nspowner)::pg_catalog.text \
		FROM pg_catalog.pg_namespace WHERE nspname=$1",
	)
	.bind(schema)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		previous == current || previous == owner,
		"managed schema has an unexpected owner; refusing ownership transfer"
	);
	let owner = quote(owner)?;
	exec(db, format!("ALTER SCHEMA {schema} OWNER TO {owner}")).await?;
	let rows = sqlx::query(
		"SELECT c.relname,c.relkind::pg_catalog.text AS kind \
		FROM pg_catalog.pg_class c \
		JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
		WHERE n.nspname=$1 \
		AND c.relkind IN ('r','p','v','m','S','f') \
		ORDER BY CASE WHEN c.relkind='S' THEN 1 ELSE 0 END,c.relname",
	)
	.bind(schema)
	.fetch_all(&mut *db)
	.await?;
	for row in rows {
		let name = row.get::<String, _>("relname").replace('"', "\"\"");
		let kind = match row.get::<String, _>("kind").as_str() {
			"v" => "VIEW",
			"m" => "MATERIALIZED VIEW",
			"S" => "SEQUENCE",
			"f" => "FOREIGN TABLE",
			_ => "TABLE",
		};
		exec(
			db,
			format!("ALTER {kind} {schema}.\"{name}\" OWNER TO {owner}"),
		)
		.await?;
	}
	let functions = sqlx::query(
		"SELECT p.proname,pg_catalog.pg_get_function_identity_arguments(p.oid) AS args \
		FROM pg_catalog.pg_proc p \
		JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace \
		WHERE n.nspname=$1 AND p.prokind='f' ORDER BY p.oid",
	)
	.bind(schema)
	.fetch_all(&mut *db)
	.await?;
	for row in functions {
		let name = row.get::<String, _>("proname").replace('"', "\"\"");
		exec(
			db,
			format!(
				"ALTER FUNCTION {schema}.\"{name}\"({}) OWNER TO {owner}",
				row.get::<String, _>("args")
			),
		)
		.await?;
	}
	exec(
		db,
		format!(
			"REVOKE ALL ON SCHEMA {schema} \
			FROM PUBLIC;REVOKE ALL ON ALL TABLES IN SCHEMA {schema} \
			FROM PUBLIC;REVOKE ALL ON ALL FUNCTIONS IN SCHEMA {schema} \
			FROM PUBLIC;"
		),
	)
	.await
}
pub(crate) async fn metadata_scope(
	db: &mut PgConnection,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
	edd_pg_session::ensure_typed_or_idle_connection(db)
		.await
		.context("metadata operation requires an idle connection or SQLx-owned transaction")?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
		.execute(&mut *tx)
		.await?;
	// Revoking SET privilege does not reset an already altered connection or
	// a persisted role default. Do not accept a session with triggers disabled.
	let origin: bool = sqlx::query_scalar(
		"SELECT pg_catalog.current_setting('session_replication_role')='origin'",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		origin,
		"metadata/service sessions require origin trigger mode"
	);
	Ok(tx)
}

/// Ends a transaction, such as one of [`metadata_scope`]: keeps the changes if the work in it
/// succeeded, and undoes them otherwise.
///
/// Returns the result of the work, or the error of ending the transaction. It waits for the
/// rollback, because the caller can use the connection again. The rollback also restores
/// the settings that were changed for this transaction only.
pub(crate) async fn finish<T>(
	tx: sqlx::Transaction<'_, sqlx::Postgres>,
	result: Result<T>,
) -> Result<T> {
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

/// Takes the one lock that all changes of the public data share: those of the catalog, the
/// jobs, the cache, their tables and their roles. It lasts until the end of the transaction.
pub(crate) async fn lock_public_data(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(db)
		.await?;
	Ok(())
}

/// Whether the current and the original user of the connection are both operators:
/// superusers, or members of the role that owns the database.
pub(crate) async fn is_operator(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.bool_and(r.rolsuper \
			OR pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) \
		FROM pg_catalog.pg_roles r \
		WHERE r.rolname IN (current_user,session_user)",
	)
	.fetch_one(db)
	.await?)
}

/// Refuses a database that is not named as one of Eddington's, so that nobody changes an
/// unrelated one by mistake.
pub(crate) fn ensure_database_name(name: &str) -> Result<()> {
	ensure!(
		["edda_", "edda-", "edd_", "edd-"]
			.iter()
			.any(|prefix| name.starts_with(prefix)),
		"the name of the database must begin with edda_, edda-, edd_ or edd-"
	);
	Ok(())
}

/// The roles of the public services, if [`configure_roles`] was done in this database.
pub(crate) async fn public_roles(db: &mut PgConnection) -> Result<Option<RoleSet>> {
	let has_binding: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_runtime.role_binding') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	if !has_binding {
		return Ok(None);
	}
	let roles: Option<Value> =
		sqlx::query_scalar("SELECT roles FROM edda_runtime.role_binding WHERE singleton")
			.fetch_optional(db)
			.await?;
	Ok(roles.map(serde_json::from_value).transpose()?)
}

/// Sets up the tables and the roles of the material catalog.
///
/// It brings the tables up to date as [`migrate`](crate::migrate) does, creates the roles
/// that are missing, makes the owner roles the owners of the tables, and grants the other
/// roles their rights. It takes away what PostgreSQL would allow every user in these
/// schemas. New roles cannot log in: [`authorize_login`] prepares the logins. All of it
/// is one transaction. The result is a report.
///
/// Repeat it with the same names after an update of Eddington. The names cannot be
/// changed later. It refuses to continue if someone has changed the rights in the
/// meantime, and does not hide that by repairing them.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - a name is invalid, or differs from the one that the database is bound to,
/// - the name of the database does not begin with `edda` or `edd` and then `-` or `_`,
/// - a role is also one of a commander's roles, or has other rights than it should,
/// - the database user may not create the roles or change the tables.
pub async fn configure_roles(db: &mut PgConnection, roles: &RoleSet) -> Result<Value> {
	let mut scope = metadata_scope(db).await?;
	let result = configure_roles_checked(&mut scope, roles).await;
	finish(scope, result).await
}

/// What [`verify_bound_configuration`] found.
///
/// It has only the one difference that is allowed. For any other, the function returns an
/// error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundConfiguration {
	/// Whether the role [`RoleSet::public_reader`] can log in itself.
	///
	/// This is accepted in an existing database, and a backup is possible. But
	/// [`restore`](crate::backup::restore) refuses to work on a PostgreSQL server where this
	/// role can log in. Use `ALTER ROLE ... NOLOGIN` there before.
	pub reader_can_log_in: bool,
}

/// Checks that the database is bound to `roles`, and that they have the right rights.
///
/// This is for an operator. It changes and repairs nothing. A backup and a restore use it.
///
/// # Errors
///
/// Returns an error if the database is bound to other roles, if a role is missing, owns
/// something else than it should, or has more or fewer rights, or if the database user is
/// not an operator.
pub async fn verify_bound_configuration(
	db: &mut PgConnection,
	roles: &RoleSet,
) -> Result<BoundConfiguration> {
	verify_bound_configuration_mode(db, roles, MissingFunctions::Refuse).await
}

async fn verify_bound_configuration_mode(
	db: &mut PgConnection,
	roles: &RoleSet,
	missing: MissingFunctions,
) -> Result<BoundConfiguration> {
	roles.validate()?;
	let mut tx = metadata_scope(db).await?;
	let result = check_bound_configuration(&mut tx, roles, missing).await;
	finish(tx, result).await
}

/// The steps of [`verify_bound_configuration`], in a transaction of the caller.
async fn check_bound_configuration(
	db: &mut PgConnection,
	roles: &RoleSet,
	missing: MissingFunctions,
) -> Result<BoundConfiguration> {
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *db)
		.await?;
	ensure!(
		is_operator(db).await?,
		"bound configuration audit requires current and session database operator \
		authority"
	);
	lock_public_data(db).await?;
	let binding =
		sqlx::query("SELECT version,roles FROM edda_runtime.role_binding WHERE singleton")
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		binding.get::<i32, _>("version") == 1
			&& serde_json::from_value::<RoleSet>(binding.get("roles"))? == *roles,
		"bound role identities/version do not match requested audit"
	);
	for (name, kind) in managed_roles(roles) {
		ensure!(
			safe_role(db, name, kind).await?,
			"bound configuration references a missing role"
		);
	}
	for capability in ServiceCapability::ALL {
		let role = capability.role(roles);
		verify_capability_grants_mode(db, role, capability, role, missing).await?;
		require_public_reads(db, role).await?;
	}
	for (schema, owner) in managed_schemas(roles) {
		verify_schema_owner(db, schema, owner).await?;
	}
	let reader_can_log_in: bool =
		sqlx::query_scalar("SELECT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1")
			.bind(&roles.public_reader)
			.fetch_one(db)
			.await?;
	Ok(BoundConfiguration { reader_can_log_in })
}

/// Every capability needs to read all of [`PUBLIC_READS`].
async fn require_public_reads(db: &mut PgConnection, role: &str) -> Result<()> {
	for relation in PUBLIC_READS.split(',') {
		let granted: bool =
			sqlx::query_scalar("SELECT pg_catalog.has_table_privilege($1,$2,'SELECT')")
				.bind(role)
				.bind(relation)
				.fetch_one(&mut *db)
				.await?;
		ensure!(
			granted,
			"bound capability lacks a required public read grant"
		);
	}
	Ok(())
}

/// The schema, and all tables and functions in it, must belong to `owner`.
///
/// A function that runs with the rights of its owner must also have a fixed search path.
/// Otherwise its caller could make it use other tables or functions than it was written for.
async fn verify_schema_owner(db: &mut PgConnection, schema: &str, owner: &str) -> Result<()> {
	let schema_owner: bool = sqlx::query_scalar(
		"SELECT pg_catalog.pg_get_userbyid(nspowner)::pg_catalog.text=$2 \
		FROM pg_catalog.pg_namespace WHERE nspname=$1",
	)
	.bind(schema)
	.bind(owner)
	.fetch_one(&mut *db)
	.await?;
	ensure!(schema_owner, "managed schema has an unexpected owner");
	let unsafe_objects: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c \
			JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
			WHERE n.nspname=$1 AND c.relkind IN ('r','p','v','m','S','f') \
			AND pg_catalog.pg_get_userbyid(c.relowner)::pg_catalog.text<>$2) \
		OR EXISTS(SELECT 1 FROM pg_catalog.pg_proc p \
			JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace \
			WHERE n.nspname=$1 \
			AND (pg_catalog.pg_get_userbyid(p.proowner)::pg_catalog.text<>$2 \
				OR (p.prosecdef AND NOT EXISTS(\
					SELECT 1 FROM pg_catalog.unnest(p.proconfig) setting \
					WHERE setting~'^search_path=pg_catalog, ?pg_temp$'))))",
	)
	.bind(schema)
	.bind(owner)
	.fetch_one(db)
	.await?;
	ensure!(
		!unsafe_objects,
		"managed table/function ownership or security-definer metadata is unsafe"
	);
	Ok(())
}

fn ensure_same_roles(bound: &RoleSet, requested: &RoleSet) -> Result<()> {
	ensure!(
		bound == requested,
		"role binding is immutable; changing identities requires an explicit migration"
	);
	Ok(())
}

/// Refuses to configure other roles than before, or roles whose rights have changed.
async fn check_bound_roles(db: &mut PgConnection, roles: &RoleSet) -> Result<()> {
	if let Some(bound) = public_roles(db).await? {
		ensure_same_roles(&bound, roles)?;
		// Initial setup deliberately closes PUBLIC access. Reconfiguration
		// must instead refuse stale capabilities before migrations/ownership
		// work can silently revoke and conceal them.
		verify_bound_configuration_mode(db, roles, MissingFunctions::Accept).await?;
	}
	Ok(())
}

async fn check_commander_roles(db: &mut PgConnection, roles: &RoleSet) -> Result<()> {
	let commander_binding: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.role_binding') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	if commander_binding {
		for private in crate::commander_roles::all_bound_roles(&mut *db).await? {
			private.validate()?;
			ensure!(
				roles
					.names()
					.iter()
					.all(|role| !private.names().contains(&role.as_str())),
				"public service identities must not reuse bound commander profile roles"
			);
		}
	}
	Ok(())
}

/// Gives the roles their rights: what the services may do, and what the owners need from
/// each other.
async fn grant(db: &mut PgConnection, roles: &RoleSet) -> Result<()> {
	for role in [
		&roles.public_reader,
		&roles.cache_owner,
		&roles.ingestion_owner,
		&roles.cache_runtime,
		&roles.importer_runtime,
	] {
		public_reads(db, role).await?;
	}
	let cache = quote(&roles.cache_runtime)?;
	let importer = quote(&roles.importer_runtime)?;
	let cache_owner = quote(&roles.cache_owner)?;
	let catalog_owner = quote(&roles.catalog_owner)?;
	let ingestion_owner = quote(&roles.ingestion_owner)?;
	exec(
		db,
		format!(
			"GRANT USAGE ON SCHEMA edda_cache TO {cache};\
			GRANT SELECT ON {CACHE_TABLE_READS} TO {cache};\
			GRANT INSERT ON edda_cache.demand,edda_cache.demand_key TO {cache};\
			GRANT UPDATE(state,phase,checked_at,systems) ON edda_cache.demand TO {cache};"
		),
	)
	.await?;
	exec(
		db,
		format!(
			"GRANT USAGE ON SCHEMA edda_ingestion \
				TO {catalog_owner},{cache_owner},{cache},{importer};\
			GRANT USAGE ON SCHEMA edda_retention \
				TO {cache_owner},{cache},{ingestion_owner},{importer};"
		),
	)
	.await?;
	// Importer owns bounded staging, while closed leased ports alone publish
	// public facts. No direct catalog or private session table grants exist.
	exec(
		db,
		format!(
			"GRANT SELECT ON edda_ingestion.source_reference,edda_ingestion.source_access,\
				edda_ingestion.source_scope,edda_ingestion.work,edda_ingestion.attempt,\
				edda_ingestion.work_interest TO {importer};\
			GRANT INSERT ON edda_ingestion.source_reference,edda_ingestion.source_scope \
				TO {importer};\
			GRANT INSERT,UPDATE ON edda_ingestion.source_access,edda_ingestion.work,\
				edda_ingestion.attempt TO {importer};"
		),
	)
	.await?;
	function_grants(db, &roles.cache_owner, CACHE_OWNER_FUNCTIONS).await?;
	function_grants(db, &roles.catalog_owner, CATALOG_OWNER_FUNCTIONS).await?;
	function_grants(db, &roles.ingestion_owner, INGESTION_OWNER_FUNCTIONS).await?;
	function_grants(db, &roles.cache_runtime, CACHE_RUNTIME_FUNCTIONS).await?;
	function_grants(
		db,
		&roles.ingestion_owner,
		&["edda_retention.invalidate_guards()"],
	)
	.await?;
	function_grants(db, &roles.importer_runtime, IMPORTER_RUNTIME_FUNCTIONS).await?;
	exec(
		db,
		format!(
			"GRANT USAGE ON SCHEMA edda_runtime TO {cache},{importer};\
			GRANT SELECT ON edda_runtime.role_binding TO {cache},{importer};"
		),
	)
	.await
}

/// The steps of [`configure_roles`]. If one fails, the caller must undo all.
async fn configure_roles_checked(db: &mut PgConnection, roles: &RoleSet) -> Result<Value> {
	roles.validate()?;
	check_bound_roles(db, roles).await?;
	// Profile identity separation is independent of setup order. Run this
	// before migrations/role/object mutations, under protected metadata lookup.
	check_commander_roles(db, roles).await?;
	migrate(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='30s'")
		.execute(&mut *tx)
		.await?;
	lock_public_data(&mut tx).await?;
	let database: String = sqlx::query_scalar("SELECT pg_catalog.current_database()")
		.fetch_one(&mut *tx)
		.await?;
	ensure_database_name(&database)?;
	// Another setup can have finished before this one got the lock.
	let bound: Option<Value> = sqlx::query_scalar(
		"SELECT roles FROM edda_runtime.role_binding WHERE singleton FOR UPDATE",
	)
	.fetch_optional(&mut *tx)
	.await?;
	if let Some(bound) = bound {
		ensure_same_roles(&serde_json::from_value(bound)?, roles)?;
	}
	create_missing_roles(&mut tx, roles).await?;
	// PUBLIC cannot be excluded with per-role revokes. In this dedicated DB,
	// remove its CREATE privilege so runtime callers cannot add public objects.
	exec(&mut tx, "REVOKE CREATE ON SCHEMA public FROM PUBLIC".into()).await?;
	for (schema, owner) in managed_schemas(roles) {
		own_schema(&mut tx, schema, owner).await?;
	}
	grant(&mut tx, roles).await?;
	for capability in ServiceCapability::ALL {
		let role = capability.role(roles);
		verify_capability_grants(&mut tx, role, capability, role).await?;
	}
	sqlx::query(
		"INSERT INTO edda_runtime.role_binding(singleton,version,roles) \
		VALUES(true,1,$1) ON CONFLICT(singleton) DO UPDATE \
		SET roles=EXCLUDED.roles,configured_at=clock_timestamp()",
	)
	.bind(serde_json::to_value(roles)?)
	.execute(&mut *tx)
	.await?;
	refuse_unsafe_definers(&mut tx).await?;
	tx.commit().await?;
	Ok(json!({
		"status":"configured",
		"roles":roles,
		"login_roles_created":false,
		"importer_public_projection":"closed_leased_import_ports"
	}))
}

/// Creates those of the six roles that do not exist, and checks the others.
async fn create_missing_roles(db: &mut PgConnection, roles: &RoleSet) -> Result<()> {
	for (name, kind) in managed_roles(roles) {
		if !safe_role(db, name, kind).await? {
			exec(
				db,
				format!(
					"CREATE ROLE {} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE \
					NOREPLICATION NOBYPASSRLS",
					quote(name)?
				),
			)
			.await?;
		}
	}
	Ok(())
}

/// All definers must be scoped NOLOGIN owners with fixed catalog-first lookup.
///
/// A definer is a function that runs with the rights of its owner, whoever calls it.
async fn refuse_unsafe_definers(db: &mut PgConnection) -> Result<()> {
	let unsafe_count: i64 = sqlx::query_scalar(
		"SELECT pg_catalog.count(*) FROM pg_catalog.pg_proc p \
		JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace \
		JOIN pg_catalog.pg_roles r ON r.oid=p.proowner \
		WHERE n.nspname IN ('edda_catalog','edda_retention','edda_ingestion','edda_cache') \
		AND p.prosecdef \
		AND (r.rolsuper OR r.rolcanlogin OR r.rolcreatedb OR r.rolcreaterole \
			OR r.rolreplication OR r.rolbypassrls \
			OR NOT EXISTS(SELECT 1 FROM pg_catalog.unnest(p.proconfig) setting \
				WHERE setting~'^search_path=pg_catalog, ?pg_temp$'))",
	)
	.fetch_one(db)
	.await?;
	ensure!(
		unsafe_count == 0,
		"security-definer ownership/search path audit failed"
	);
	Ok(())
}

/// Gives a login one capability for the public data, and creates the login if it is
/// missing.
///
/// This is for an operator, after [`configure_roles`]. A login can have only one
/// capability. Repeating the call is harmless. The result is a report.
///
/// A new login gets no password. The operator sets up how it authenticates, and cares for
/// its [right to connect](crate#the-right-to-connect). Each call also sets two limits for
/// the login in this database, even if it existed before: 5 seconds for a statement and 2
/// seconds for waiting for a lock.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the name does not follow the rules of [`RoleSet::validate`], or is one of the bound
///   roles,
/// - the login exists and cannot log in, may do things such as creating databases or
///   roles, or is a member of another role,
/// - the roles were not set up, or have other rights than they should.
pub async fn authorize_login(
	db: &mut PgConnection,
	login: &str,
	capability: ServiceCapability,
) -> Result<Value> {
	let mut scope = metadata_scope(db).await?;
	let result = authorize_login_checked(&mut scope, login, capability).await;
	finish(scope, result).await
}

/// The steps of [`authorize_login`]. If one fails, the caller must undo all.
async fn authorize_login_checked(
	db: &mut PgConnection,
	login: &str,
	capability: ServiceCapability,
) -> Result<Value> {
	identifier(login)?;
	let mut tx = db.begin().await?;
	lock_public_data(&mut tx).await?;
	let value: Value =
		sqlx::query_scalar("SELECT roles FROM edda_runtime.role_binding WHERE singleton")
			.fetch_one(&mut *tx)
			.await?;
	let roles: RoleSet = serde_json::from_value(value)?;
	ensure!(
		!roles.names().iter().any(|r| r == login),
		"login must be distinct from owner/capability roles"
	);
	for owner in [
		&roles.catalog_owner,
		&roles.ingestion_owner,
		&roles.cache_owner,
	] {
		ensure!(
			safe_role(&mut tx, owner, RoleKind::Owner).await?,
			"bound service owner does not exist"
		);
	}
	let target = capability.role(&roles);
	let kind = match capability {
		ServiceCapability::Cache | ServiceCapability::Importer => RoleKind::Capability,
		ServiceCapability::Reader => RoleKind::Reader,
	};
	ensure!(
		safe_role(&mut tx, target, kind).await?,
		"bound service capability does not exist"
	);
	verify_capability_grants(&mut tx, target, capability, target).await?;
	if !safe_login(&mut tx, login, target).await? {
		exec(
			&mut tx,
			format!(
				"CREATE ROLE {} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION \
				NOBYPASSRLS INHERIT",
				quote(login)?
			),
		)
		.await?;
	}
	exec(
		&mut tx,
		format!("GRANT {} TO {}", quote(target)?, quote(login)?),
	)
	.await?;
	verify_capability_grants(&mut tx, login, capability, target).await?;
	limit_login(&mut tx, login).await?;
	tx.commit().await?;
	Ok(json!({
		"login":login,
		"capability":capability,
		"credentials":"use existing PostgreSQL authentication; no password was created or exposed"
	}))
}

/// Whether a login exists. Refuses one that cannot log in, that has more power than a
/// service needs, or that is a member of another role than `target`.
async fn safe_login(db: &mut PgConnection, login: &str, target: &str) -> Result<bool> {
	let existing = sqlx::query(
		"SELECT oid,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,\
		rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1",
	)
	.bind(login)
	.fetch_optional(&mut *db)
	.await?;
	let Some(existing) = existing else {
		return Ok(false);
	};
	ensure!(
		existing.get::<bool, _>("rolcanlogin")
			&& ![
				"rolsuper",
				"rolcreatedb",
				"rolcreaterole",
				"rolreplication",
				"rolbypassrls"
			]
			.iter()
			.any(|attribute| existing.get::<bool, _>(*attribute)),
		"existing login is not restricted"
	);
	let unexpected: i64 = sqlx::query_scalar(
		"SELECT pg_catalog.count(*) \
		FROM pg_catalog.pg_auth_members m \
		JOIN pg_catalog.pg_roles r ON r.oid=m.roleid \
		WHERE m.member=$1 AND r.rolname<>$2",
	)
	.bind(existing.get::<sqlx::postgres::types::Oid, _>("oid"))
	.bind(target)
	.fetch_one(db)
	.await?;
	ensure!(unexpected == 0, "existing login has unrelated capabilities");
	Ok(true)
}

/// Limits how long the statements of a login may run and wait for locks in this database.
async fn limit_login(db: &mut PgConnection, login: &str) -> Result<()> {
	let database: String = sqlx::query_scalar("SELECT pg_catalog.current_database()")
		.fetch_one(&mut *db)
		.await?;
	let database = database.replace('"', "\"\"");
	exec(
		db,
		format!(
			"ALTER ROLE {} IN DATABASE \"{database}\" SET statement_timeout='5s';\
			ALTER ROLE {} IN DATABASE \"{database}\" SET lock_timeout='2s'",
			quote(login)?,
			quote(login)?
		),
	)
	.await
}

async fn verify_service(db: &mut PgConnection, capability: ServiceCapability) -> Result<()> {
	let mut scope = metadata_scope(db).await?;
	let result = verify_service_checked(&mut scope, capability).await;
	finish(scope, result).await
}

async fn verify_service_checked(
	db: &mut PgConnection,
	capability: ServiceCapability,
) -> Result<()> {
	let attributes = sqlx::query(
		"SELECT pg_catalog.bool_or(rolsuper OR rolcreatedb OR rolcreaterole OR \
		rolreplication OR rolbypassrls) AS elevated \
		FROM pg_catalog.pg_roles \
		WHERE rolname IN (current_user,session_user)",
	)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!attributes.get::<bool, _>("elevated"),
		"runtime must authenticate with a restricted service login"
	);
	let value: Value =
		sqlx::query_scalar("SELECT roles FROM edda_runtime.role_binding WHERE singleton")
			.fetch_one(&mut *db)
			.await?;
	let roles: RoleSet = serde_json::from_value(value)?;
	let target = capability.role(&roles);
	let extras: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members m JOIN \
		pg_catalog.pg_roles r ON r.oid=m.roleid WHERE m.member IN (SELECT oid FROM \
		pg_catalog.pg_roles WHERE rolname IN (current_user,session_user)) AND \
		r.rolname<>$1)",
	)
	.bind(target)
	.fetch_one(&mut *db)
	.await?;
	let distinct_session: bool = sqlx::query_scalar("SELECT session_user::pg_catalog.text<>$1")
		.bind(target)
		.fetch_one(&mut *db)
		.await?;
	ensure!(
		distinct_session,
		"runtime must authenticate as an enrolled login, not its capability role"
	);
	ensure!(
		!extras,
		"runtime login has unrelated inherited capabilities"
	);
	let member: bool =
		sqlx::query_scalar("SELECT pg_catalog.pg_has_role(current_user,$1,'MEMBER')")
			.bind(target)
			.fetch_one(&mut *db)
			.await?;
	ensure!(member, "database login lacks bound service capability");
	ensure!(
		safe_role(db, target, RoleKind::Capability).await?,
		"bound service capability does not exist"
	);
	// NOINHERIT membership can hide grants from current_user while SET ROLE
	// still exposes them. The bound NOLOGIN capability is a separate security
	// identity and must pass the complete audit in its own right.
	verify_capability_grants(db, target, capability, target).await?;
	let unsafe_definers: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n \
		ON n.oid=p.pronamespace JOIN pg_catalog.pg_roles r ON r.oid=p.proowner WHERE \
		n.nspname IN ('edda_catalog','edda_retention','edda_ingestion','edda_cache') AND \
		p.prosecdef AND (r.rolsuper OR r.rolcanlogin OR r.rolcreatedb OR r.rolcreaterole \
		OR r.rolreplication OR r.rolbypassrls OR r.rolname<>CASE WHEN \
		n.nspname='edda_cache' THEN $1 WHEN n.nspname='edda_ingestion' THEN $2 ELSE $3 \
		END OR NOT EXISTS(SELECT 1 FROM pg_catalog.unnest(p.proconfig) setting WHERE \
		setting~'^search_path=pg_catalog, ?pg_temp$')))",
	)
	.bind(&roles.cache_owner)
	.bind(&roles.ingestion_owner)
	.bind(&roles.catalog_owner)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		!unsafe_definers,
		"service definer ownership/search path is unsafe"
	);
	for owner in [
		&roles.catalog_owner,
		&roles.ingestion_owner,
		&roles.cache_owner,
	] {
		ensure!(
			safe_role(db, owner, RoleKind::Owner).await?,
			"bound service owner does not exist"
		);
		let inherited: bool =
			sqlx::query_scalar("SELECT pg_catalog.pg_has_role(current_user,$1,'MEMBER')")
				.bind(owner)
				.fetch_one(&mut *db)
				.await?;
		ensure!(!inherited, "runtime inherits a security-definer owner");
	}
	let identities = sqlx::query(
		"SELECT current_user::pg_catalog.text AS current_role,\
		session_user::pg_catalog.text AS session_role",
	)
	.fetch_one(&mut *db)
	.await?;
	let current: String = identities.get("current_role");
	let session: String = identities.get("session_role");
	verify_capability_grants(db, &current, capability, target).await?;
	if session != current {
		verify_capability_grants(db, &session, capability, target).await?;
	}
	Ok(())
}

/// Checks that the login of this connection is right for the cache controller.
///
/// The cache controller calls it before it starts. The function changes nothing.
///
/// # Errors
///
/// Returns an error if the login does not have [`ServiceCapability::Cache`], or has more
/// rights than that, such as those of the operator, or if the roles were not set up.
pub async fn verify_cache_service(db: &mut PgConnection) -> Result<()> {
	verify_service(db, ServiceCapability::Cache).await
}
/// Checks that the login of this connection is right for the import worker.
///
/// The import worker calls it before it starts. The function changes nothing.
///
/// # Errors
///
/// Returns an error if the login does not have [`ServiceCapability::Importer`], or has
/// more rights than that, such as those of the operator, or if the roles were not set up.
pub async fn verify_importer_service(db: &mut PgConnection) -> Result<()> {
	verify_service(db, ServiceCapability::Importer).await
}
