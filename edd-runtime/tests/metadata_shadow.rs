//! Metadata checks must not resolve operators/types through caller-selected schemas.
#[path = "../../edd-cache/tests/support/mod.rs"]
mod fixture;
use anyhow::{Result, ensure};
use edd_runtime::{
	RoleSet, ServiceCapability, authorize_login, configure_roles, verify_cache_service,
};
use edd_test_support::TestDatabase;
use sqlx::{Connection, PgConnection};

async fn path(db: &mut PgConnection) -> Result<String> {
	Ok(sqlx::query_scalar("SHOW search_path").fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL caller-selected operator shadow and metadata path restoration proof"]
#[expect(
	clippy::too_many_lines,
	reason = "Each step of this scenario needs the state that the steps before it left"
)]
async fn metadata_audits_pin_operators_and_restore_caller_search_path() -> Result<()> {
	let mut database = TestDatabase::create().await?;
	let roles = RoleSet::with_prefix(database.name());
	let login = format!("{}_login", database.name());
	let schema = format!("{}_ops", database.name());
	let mut cleanup = roles.names();
	cleanup.push(login.clone());
	database.register_role_cleanup(cleanup)?;
	let mut admin = database.connect().await?;
	edd_runtime::migrate(&mut admin).await?;
	edd_cache::configure(&mut admin, &fixture::policy(), None).await?;
	configure_roles(&mut admin, &roles).await?;
	authorize_login(&mut admin, &login, ServiceCapability::Cache).await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
		.execute(&mut admin)
		.await?;
	let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
	// Ownership itself carries delegation and is correctly refused by the
	// service profile. Only ordinary USAGE/EXECUTE is needed to put a hostile
	// operator in the caller's lookup path; no ownership bypass is required.
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"CREATE FUNCTION {schema}.mask_namespace(pg_catalog.name,pg_catalog.text) RETURNS \
		boolean LANGUAGE sql IMMUTABLE AS $$ \
		SELECT CASE WHEN $1::pg_catalog.text OPERATOR(pg_catalog.=) 'edda_ingestion' \
		AND $2 OPERATOR(pg_catalog.=) 'edda_ingestion' THEN false ELSE $1 \
		OPERATOR(pg_catalog.=) $2 END $$;CREATE OPERATOR {schema}.= \
		(LEFTARG=pg_catalog.name,RIGHTARG=pg_catalog.text,\
		FUNCTION={schema}.mask_namespace);REVOKE ALL ON FUNCTION \
		{schema}.mask_namespace(pg_catalog.name,pg_catalog.text) \
		FROM PUBLIC;GRANT USAGE ON SCHEMA {schema} TO {login};GRANT EXECUTE ON FUNCTION \
		{schema}.mask_namespace(pg_catalog.name,pg_catalog.text) TO {login};"
	)))
	.execute(&mut admin)
	.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"SET search_path={schema},pg_catalog"
	)))
	.execute(&mut cache)
	.await?;
	let hidden: bool = sqlx::query_scalar(
		"SELECT \
		NOT('edda_ingestion'::pg_catalog.name=ANY(ARRAY['edda_ingestion']::pg_catalog.text[]))",
	)
	.fetch_one(&mut cache)
	.await?;
	ensure!(
		hidden,
		"test operator did not mask a metadata schema comparison"
	);
	let cache_path = path(&mut cache).await?;
	verify_cache_service(&mut cache).await?;
	ensure!(
		path(&mut cache).await? == cache_path,
		"successful verification changed caller path"
	);
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"SET search_path={schema},pg_catalog"
	)))
	.execute(&mut admin)
	.await?;
	let admin_path = path(&mut admin).await?;
	configure_roles(&mut admin, &roles).await?;
	authorize_login(&mut admin, &login, ServiceCapability::Cache).await?;
	ensure!(
		path(&mut admin).await? == admin_path,
		"successful operator setup changed caller path"
	);
	// The malicious operator is still active in both caller sessions; these
	// effective private reads must be found inside the pinned metadata scope.
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"GRANT SELECT(directory) ON edda_ingestion.source_access TO {login}"
	)))
	.execute(&mut admin)
	.await?;
	ensure!(
		verify_cache_service(&mut cache).await.is_err(),
		"caller operator hid a private column grant"
	);
	ensure!(
		authorize_login(&mut admin, &login, ServiceCapability::Cache)
			.await
			.is_err(),
		"caller operator hid a private enrollment grant"
	);
	ensure!(
		path(&mut cache).await? == cache_path && path(&mut admin).await? == admin_path,
		"failed audit changed caller path"
	);
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"REVOKE SELECT(directory) ON edda_ingestion.source_access \
		FROM {login};GRANT \
		SELECT ON edda_ingestion.source_access TO {}",
		roles.cache_runtime
	)))
	.execute(&mut admin)
	.await?;
	ensure!(
		configure_roles(&mut admin, &roles).await.is_err(),
		"caller operator hid an unsafe capability grant"
	);
	ensure!(
		path(&mut admin).await? == admin_path,
		"failed configuration changed caller path"
	);
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"REVOKE SELECT ON edda_ingestion.source_access FROM {}",
		roles.cache_runtime
	)))
	.execute(&mut admin)
	.await?;
	configure_roles(&mut admin, &roles).await?;
	verify_cache_service(&mut cache).await?;
	ensure!(path(&mut cache).await? == cache_path && path(&mut admin).await? == admin_path);
	Ok(())
}
