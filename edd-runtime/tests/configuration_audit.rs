//! The check of the database roles finds rights that were changed by hand, and repairs nothing.

#![cfg(unix)]
use anyhow::{Result, ensure};
use edd_runtime::{
	RoleSet, ServiceCapability, authorize_login, configure_roles, verify_bound_configuration,
};
use edd_test_support::IsolatedPostgres;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL read-only backup/restore role-audit proof"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn audit_refuses_stale_acl_owner_binding_and_service_without_repair() -> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut admin = database.connect().await?;
	edd_runtime::migrate(&mut admin).await?;
	let roles = RoleSet::with_prefix(database.name());
	configure_roles(&mut admin, &roles).await?;
	let audit = verify_bound_configuration(&mut admin, &roles).await?;
	ensure!(!audit.reader_can_log_in);
	sqlx::query("SET search_path=public,pg_catalog")
		.execute(&mut admin)
		.await?;
	let path: String = sqlx::query_scalar("SHOW search_path")
		.fetch_one(&mut admin)
		.await?;
	let binding: Value = sqlx::query_scalar("SELECT to_jsonb(b) FROM edda_runtime.role_binding b")
		.fetch_one(&mut admin)
		.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"REVOKE EXECUTE ON FUNCTION edda_ingestion.resource_admission(bigint,bigint,\
		bigint) FROM {}",
		roles.cache_runtime
	)))
	.execute(&mut admin)
	.await?;
	ensure!(
		verify_bound_configuration(&mut admin, &roles)
			.await
			.is_err()
	);
	let still_missing: bool = sqlx::query_scalar(
		"SELECT NOT pg_catalog.has_function_privilege($1,\
		'edda_ingestion.resource_admission(bigint,bigint,bigint)','EXECUTE')",
	)
	.bind(&roles.cache_runtime)
	.fetch_one(&mut admin)
	.await?;
	ensure!(still_missing, "audit repaired missing required capability");
	let after_path: String = sqlx::query_scalar("SHOW search_path")
		.fetch_one(&mut admin)
		.await?;
	ensure!(path == after_path);
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"GRANT EXECUTE ON FUNCTION edda_ingestion.resource_admission(bigint,bigint,\
		bigint) TO {}",
		roles.cache_runtime
	)))
	.execute(&mut admin)
	.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"GRANT SELECT(source_root) ON edda_ingestion.resource_policy TO {}",
		roles.importer_runtime
	)))
	.execute(&mut admin)
	.await?;
	ensure!(
		verify_bound_configuration(&mut admin, &roles)
			.await
			.is_err()
	);
	let still_granted: bool = sqlx::query_scalar(
		"SELECT pg_catalog.has_column_privilege($1,'edda_ingestion.resource_policy',\
		'source_root','SELECT')",
	)
	.bind(&roles.importer_runtime)
	.fetch_one(&mut admin)
	.await?;
	ensure!(still_granted, "audit silently revoked unsafe capability");
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"REVOKE SELECT(source_root) ON edda_ingestion.resource_policy FROM {}",
		roles.importer_runtime
	)))
	.execute(&mut admin)
	.await?;
	sqlx::query(
		"ALTER FUNCTION edda_ingestion.resource_admission(bigint,bigint,bigint) OWNER TO \
		edd_fixture_admin",
	)
	.execute(&mut admin)
	.await?;
	ensure!(
		verify_bound_configuration(&mut admin, &roles)
			.await
			.is_err()
	);
	let owner: String = sqlx::query_scalar(
		"SELECT pg_catalog.pg_get_userbyid(proowner)::text \
		FROM pg_proc WHERE \
		oid='edda_ingestion.resource_admission(bigint,bigint,bigint)'::regprocedure",
	)
	.fetch_one(&mut admin)
	.await?;
	ensure!(
		owner == "edd_fixture_admin",
		"audit changed function ownership"
	);
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"ALTER FUNCTION edda_ingestion.resource_admission(bigint,bigint,bigint) OWNER TO \
		{}",
		roles.ingestion_owner
	)))
	.execute(&mut admin)
	.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"ALTER ROLE {} LOGIN",
		roles.public_reader
	)))
	.execute(&mut admin)
	.await?;
	ensure!(
		verify_bound_configuration(&mut admin, &roles)
			.await?
			.reader_can_log_in,
		"legacy source reader LOGIN was rejected"
	);
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"ALTER ROLE {} NOLOGIN",
		roles.public_reader
	)))
	.execute(&mut admin)
	.await?;
	let mut wrong = roles.clone();
	wrong.catalog_owner = format!("{}_wrong", database.name());
	ensure!(
		verify_bound_configuration(&mut admin, &wrong)
			.await
			.is_err()
	);
	let login = format!("{}_login", database.name());
	authorize_login(&mut admin, &login, ServiceCapability::Importer).await?;
	let mut runtime = PgConnection::connect_with(&database.options().username(&login)).await?;
	ensure!(
		verify_bound_configuration(&mut runtime, &roles)
			.await
			.is_err(),
		"service login invoked operator role audit"
	);
	let after_binding: Value =
		sqlx::query_scalar("SELECT to_jsonb(b) FROM edda_runtime.role_binding b")
			.fetch_one(&mut admin)
			.await?;
	ensure!(binding == after_binding);
	verify_bound_configuration(&mut admin, &roles).await?;
	cluster.assert_storage_bound()?;
	Ok(())
}
