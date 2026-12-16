//! Explicit grants for a dedicated source importer, never an HTTP reader.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;

const WRITE_TABLES: &[&str] = &[
	"edda_galaxy_v1.import_run",
	"edda_galaxy_v1.import_seen",
	"edda_galaxy_v1.import_seen_lease",
	"edda_galaxy_v1.import_deferred",
	"edda_galaxy_v1.source_descriptor",
	"edda_galaxy_v1.system_index",
	"edda_galaxy_v1.directory_evidence",
	"edda_galaxy_v1.system_metadata",
	"edda_galaxy_v1.chunk",
	"edda_galaxy_v1.membership",
	"edda_galaxy_v1.system_detail",
	"edda_galaxy_v1.system_packed",
	"edda_galaxy_v1.body_detail",
	"edda_galaxy_v1.station_detail",
	"edda_market.control",
	"edda_market.identity",
	"edda_market.observation",
	"edda_market.head",
	"edda_market.position",
	"edda_market.access",
	"edda_market.station_context",
	"edda_market.receipt",
];
const LOG_PARAMETERS: &[&str] = &[
	"log_min_messages",
	"log_min_error_statement",
	"log_error_verbosity",
];

async fn restricted(db: &mut PgConnection, role: &str) -> Result<()> {
	let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::integer")
		.fetch_one(&mut *db)
		.await?;
	ensure!(
		version >= 150_000,
		"restricted importer grants require PostgreSQL 15+ parameter SET privileges"
	);
	let safe: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_roles r WHERE r.rolname=$1 AND NOT(r.rolsuper OR r.rolcreatedb OR r.rolcreaterole OR r.rolreplication OR r.rolbypassrls) AND r.rolname NOT LIKE 'pg\\_%' ESCAPE '\\' AND NOT EXISTS(SELECT 1 FROM pg_auth_members m WHERE m.member=r.oid OR m.roleid=r.oid) AND NOT EXISTS(SELECT 1 FROM pg_database d WHERE d.datdba=r.oid) AND NOT EXISTS(SELECT 1 FROM pg_namespace n WHERE n.nspowner=r.oid) AND NOT EXISTS(SELECT 1 FROM pg_class c WHERE c.relowner=r.oid) AND NOT EXISTS(SELECT 1 FROM pg_proc p WHERE p.proowner=r.oid) AND NOT EXISTS(SELECT 1 FROM pg_type t WHERE t.typowner=r.oid))")
		.bind(role).fetch_one(&mut *db).await?;
	ensure!(
		safe,
		"import writer must be an existing isolated restricted role without memberships or object ownership"
	);
	let create_database: bool =
		sqlx::query_scalar("SELECT has_database_privilege($1,current_database(),'CREATE')")
			.bind(role)
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		!create_database,
		"import writer must not create database objects through database CREATE"
	);
	let outside: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_namespace n WHERE n.nspname NOT IN ('pg_catalog','information_schema','public','edda_galaxy','edda_galaxy_v1','edda_market') AND n.nspname!~'^pg_(toast|temp)' AND has_schema_privilege($1,n.oid,'USAGE')) OR EXISTS(SELECT 1 FROM pg_namespace n WHERE n.nspname!~'^pg_' AND n.nspname<>'information_schema' AND has_schema_privilege($1,n.oid,'CREATE')) OR EXISTS(SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE c.relkind IN ('r','p','v','m','f') AND n.nspname!~'^pg_' AND n.nspname<>'information_schema' AND NOT(n.nspname IN ('edda_galaxy_v1','edda_market') OR (n.nspname='edda_galaxy' AND c.relname='migration')) AND (has_table_privilege($1,c.oid,'SELECT,INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') OR (c.relkind IN ('r','p','v','m','f') AND has_any_column_privilege($1,c.oid,'SELECT,INSERT,UPDATE,REFERENCES')))) OR EXISTS(SELECT 1 FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace WHERE p.prosecdef AND n.nspname NOT IN ('pg_catalog','information_schema') AND has_function_privilege($1,p.oid,'EXECUTE'))")
		.bind(role).fetch_one(&mut *db).await?;
	ensure!(
		!outside,
		"import writer has unsupported outside-schema, CREATE or SECURITY DEFINER capabilities"
	);
	let unsafe_parameter: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_parameter_acl p CROSS JOIN LATERAL aclexplode(p.paracl) a WHERE a.grantee IN (0,(SELECT oid FROM pg_roles WHERE rolname=$1)) AND (a.is_grantable OR a.privilege_type='ALTER SYSTEM' OR NOT(p.parname=ANY($2))))")
		.bind(role).bind(LOG_PARAMETERS).fetch_one(&mut *db).await?;
	ensure!(
		!unsafe_parameter,
		"import writer has unsupported parameter or delegating privileges"
	);
	let delegating: bool = sqlx::query_scalar("WITH lists(acl) AS (SELECT datacl FROM pg_database UNION ALL SELECT nspacl FROM pg_namespace UNION ALL SELECT relacl FROM pg_class UNION ALL SELECT proacl FROM pg_proc UNION ALL SELECT typacl FROM pg_type UNION ALL SELECT attacl FROM pg_attribute UNION ALL SELECT defaclacl FROM pg_default_acl) SELECT EXISTS(SELECT 1 FROM lists l CROSS JOIN LATERAL aclexplode(l.acl) a WHERE a.grantee=(SELECT oid FROM pg_roles WHERE rolname=$1) AND a.is_grantable)")
		.bind(role).fetch_one(&mut *db).await?;
	ensure!(
		!delegating,
		"import writer must not delegate object capabilities"
	);
	let ledger_write: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM unnest(ARRAY['edda_galaxy.migration','edda_galaxy_v1.migration','edda_galaxy_v1.conversion_progress']) AS relation(name) WHERE has_table_privilege($1,relation.name,'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') OR has_any_column_privilege($1,relation.name,'INSERT,UPDATE,REFERENCES'))")
		.bind(role).fetch_one(db).await?;
	ensure!(
		!ledger_write,
		"import writer cannot mutate migration or conversion authority"
	);
	Ok(())
}

/// Read-only capability check of the named dedicated role. Does not SET ROLE.
///
/// # Errors
/// Returns an error if the role's grants or configuration violate the import-writer contract or
/// cannot be read.
pub async fn audit_import_writer(db: &mut PgConnection, role: &str) -> Result<()> {
	restricted(db, role).await?;
	let connect: bool =
		sqlx::query_scalar("SELECT has_database_privilege($1,current_database(),'CONNECT')")
			.bind(role)
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		connect,
		"import writer cannot connect to the selected database"
	);
	for namespace in ["public", "edda_galaxy", "edda_galaxy_v1", "edda_market"] {
		let granted: bool = sqlx::query_scalar("SELECT has_schema_privilege($1,$2,'USAGE')")
			.bind(role)
			.bind(namespace)
			.fetch_one(&mut *db)
			.await?;
		ensure!(granted, "import writer is missing schema access");
	}
	for table in ["edda_galaxy.migration", "edda_galaxy_v1.migration"] {
		let granted: bool = sqlx::query_scalar("SELECT has_table_privilege($1,$2,'SELECT')")
			.bind(role)
			.bind(table)
			.fetch_one(&mut *db)
			.await?;
		ensure!(granted, "import writer cannot audit migration history");
	}
	let sequence: bool = sqlx::query_scalar(
		"SELECT has_sequence_privilege($1,'edda_galaxy_v1.source_descriptor_id_seq','USAGE')",
	)
	.bind(role)
	.fetch_one(&mut *db)
	.await?;
	ensure!(sequence, "import writer cannot allocate source descriptors");
	for function in [
		"edda_galaxy_v1.assert_chunk(text,bytea)",
		"edda_market.check_clock_advance()",
		"edda_market.count_heads()",
		"edda_market.effective_now()",
		"edda_market.age_cutoff()",
	] {
		let granted: bool = sqlx::query_scalar("SELECT has_function_privilege($1,$2,'EXECUTE')")
			.bind(role)
			.bind(function)
			.fetch_one(&mut *db)
			.await?;
		ensure!(
			granted,
			"import writer is missing a required function capability"
		);
	}
	for table in WRITE_TABLES {
		for privilege in ["SELECT", "INSERT", "UPDATE", "DELETE"] {
			let granted: bool = sqlx::query_scalar("SELECT has_table_privilege($1,$2,$3)")
				.bind(role)
				.bind(table)
				.bind(privilege)
				.fetch_one(&mut *db)
				.await?;
			ensure!(
				granted,
				"import writer is missing a required table capability"
			);
		}
	}
	for table in [
		"edda_galaxy_v1.import_seen",
		"edda_galaxy_v1.import_seen_lease",
	] {
		let granted: bool = sqlx::query_scalar("SELECT has_table_privilege($1,$2,'TRUNCATE')")
			.bind(role)
			.bind(table)
			.fetch_one(&mut *db)
			.await?;
		ensure!(granted, "import writer cannot rebuild scratch");
	}
	for parameter in LOG_PARAMETERS {
		let granted: bool = sqlx::query_scalar("SELECT has_parameter_privilege($1,$2,'SET')")
			.bind(role)
			.bind(parameter)
			.fetch_one(&mut *db)
			.await?;
		ensure!(
			granted,
			"import writer cannot suppress source-derived SQL logging"
		);
	}
	Ok(())
}

/// Add exact source-writer grants transactionally, after a structural audit.
/// No role/credential creation, ownership transfer, migration, SET ROLE or activation.
///
/// # Errors
/// Returns an error if the role or database state is unsuitable or the grants cannot be applied
/// and audited.
pub async fn grant_import_writer(db: &mut PgConnection, role: &str) -> Result<()> {
	edda_pg_session::ensure_idle_connection(db).await?;
	audit_tiered(db).await?;
	let mut tx = db.begin().await?;
	restricted(&mut tx, role).await?;
	let quoted = format!("\"{}\"", role.replace('"', "\"\""));
	let tables = WRITE_TABLES.join(",");
	let database: String = sqlx::query_scalar("SELECT current_database()")
		.fetch_one(&mut *tx)
		.await?;
	let database = format!("\"{}\"", database.replace('"', "\"\""));
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("GRANT CONNECT ON DATABASE {database} TO {quoted};
		GRANT USAGE ON SCHEMA edda_galaxy,edda_galaxy_v1,edda_market TO {quoted};
		GRANT SELECT ON edda_galaxy.migration TO {quoted};
		GRANT SELECT ON ALL TABLES IN SCHEMA edda_galaxy_v1,edda_market TO {quoted};
		GRANT INSERT,UPDATE,DELETE ON {tables} TO {quoted};
		GRANT TRUNCATE ON edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease TO {quoted};
		GRANT USAGE,SELECT ON ALL SEQUENCES IN SCHEMA edda_galaxy_v1 TO {quoted};
		GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA edda_galaxy_v1,edda_market TO {quoted};
		GRANT SET ON PARAMETER log_min_messages,log_min_error_statement,log_error_verbosity TO {quoted};")))
		.execute(&mut *tx).await?;
	audit_import_writer(&mut tx, role).await?;
	tx.commit().await?;
	Ok(())
}

#[cfg(test)]
#[path = "import_writer_tests.rs"]
mod tests;
