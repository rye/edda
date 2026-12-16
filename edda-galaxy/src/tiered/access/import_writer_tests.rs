use super::*;
use chrono::{DateTime, SecondsFormat};

#[tokio::test]
#[ignore = "explicit owned PostgreSQL source writer grant proof; 256 MiB/120 seconds"]
async fn dedicated_import_writer_grants_and_denials() -> Result<()> {
	tokio::time::timeout(std::time::Duration::from_secs(120), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut owner = database.connect().await?;
	migrate_tiered(&mut owner).await?;
	sqlx::raw_sql("CREATE ROLE fixture_source_writer LOGIN; CREATE ROLE fixture_source_bad NOINHERIT; CREATE ROLE fixture_source_parent; GRANT fixture_source_parent TO fixture_source_bad; CREATE SCHEMA synthetic_personal; CREATE TABLE synthetic_personal.commander(secret text); INSERT INTO synthetic_personal.commander VALUES('synthetic-only')")
		.execute(&mut owner).await?;
	assert!(
		grant_import_writer(&mut owner, "fixture_source_bad")
			.await
			.is_err()
	);
	assert!(
		grant_import_writer(&mut owner, "missing_source_role")
			.await
			.is_err()
	);
	assert!(
		audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	grant_import_writer(&mut owner, "fixture_source_writer").await?;
	grant_import_writer(&mut owner, "fixture_source_writer").await?;
	audit_tiered(&mut owner).await?;
	audit_import_writer(&mut owner, "fixture_source_writer").await?;
	let mut db =
		PgConnection::connect_with(&database.options().username("fixture_source_writer")).await?;
	for setting in [
		"SET log_min_messages='panic'",
		"SET log_min_error_statement='panic'",
		"SET log_error_verbosity='terse'",
	] {
		sqlx::raw_sql(setting).execute(&mut db).await?;
	}
	audit_tiered(&mut db).await?;
	let now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut db)
	.await?;
	let charges = markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: (DateTime::parse_from_rfc3339(&now)? + chrono::TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(21_474_836_480),
		free_bytes: Some(42_949_672_960),
	};
	let input = spansh_record(
		&json!({"id64":1,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":now,"stations":[{"id":4_374_738_435_u64,"name":"Synthetic Port","updateTime":now,"market":{"updateTime":now,"commodities":[{"name":"Gold","supply":1}]}}]}),
		World::Live,
		None,
	)?;
	let mut tx = db.begin().await?;
	markets::ingest_tx(&mut tx, &[], &now, &charges, None).await?;
	let report = ingest_source_batch_tx(&mut tx, &[SourceWrite::Details(&input)]).await?;
	markets::ingest_tx(&mut tx, &report[0].pending_commerce, &now, &charges, None).await?;
	sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease")
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	assert!(
		read(&mut db, input.directory.key)
			.await?
			.unwrap()
			.details
			.is_some()
	);
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.observation")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(count, 1);
	for statement in [
		"SELECT * FROM synthetic_personal.commander",
		"SELECT * FROM edda_galaxy.entity",
		"UPDATE edda_galaxy_v1.migration SET version=version",
		"DELETE FROM edda_galaxy.migration",
		"DELETE FROM edda_galaxy_v1.conversion_progress",
		"CREATE TABLE edda_market.forbidden(x int)",
		"CREATE ROLE forbidden_role",
		"SET ROLE fixture_source_parent",
	] {
		assert!(
			sqlx::raw_sql(statement).execute(&mut db).await.is_err(),
			"must refuse {statement}"
		);
	}
	// The grant is not a bypass for pre-existing outside privileges, even by
	// columns or through an executable definer in a previously unknown schema.
	sqlx::raw_sql("GRANT SELECT(secret) ON synthetic_personal.commander TO fixture_source_writer")
		.execute(&mut owner)
		.await?;
	assert!(
		audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	sqlx::raw_sql("REVOKE SELECT(secret) ON synthetic_personal.commander FROM fixture_source_writer; CREATE SCHEMA reporting; CREATE FUNCTION reporting.raw_market() RETURNS SETOF jsonb LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog AS 'SELECT payload FROM edda_market.observation'; REVOKE ALL ON FUNCTION reporting.raw_market() FROM PUBLIC; GRANT EXECUTE ON FUNCTION reporting.raw_market() TO fixture_source_writer").execute(&mut owner).await?;
	assert!(
		audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	sqlx::raw_sql("REVOKE ALL ON FUNCTION reporting.raw_market() FROM fixture_source_writer")
		.execute(&mut owner)
		.await?;
	audit_import_writer(&mut owner, "fixture_source_writer").await?;
	sqlx::raw_sql("GRANT SET ON PARAMETER session_replication_role TO fixture_source_writer")
		.execute(&mut owner)
		.await?;
	assert!(
		audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	sqlx::raw_sql("REVOKE SET ON PARAMETER session_replication_role FROM fixture_source_writer")
		.execute(&mut owner)
		.await?;
	audit_import_writer(&mut owner, "fixture_source_writer").await?;
	sqlx::raw_sql(
		"REVOKE EXECUTE ON FUNCTION edda_galaxy_v1.assert_chunk(text,bytea) FROM fixture_source_writer",
	)
	.execute(&mut owner)
	.await?;
	assert!(
		audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	grant_import_writer(&mut owner, "fixture_source_writer").await?;
	sqlx::raw_sql(
		"GRANT SELECT ON edda_market.observation TO fixture_source_writer WITH GRANT OPTION",
	)
	.execute(&mut owner)
	.await?;
	assert!(
		audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	assert!(
		grant_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err()
	);
	sqlx::raw_sql(
		"REVOKE GRANT OPTION FOR SELECT ON edda_market.observation FROM fixture_source_writer",
	)
	.execute(&mut owner)
	.await?;
	audit_import_writer(&mut owner, "fixture_source_writer").await?;
	let mut protected_results = Vec::new();
	for (relation, column) in [
		("edda_galaxy.migration", "checksum"),
		("edda_galaxy_v1.migration", "checksum"),
		("edda_galaxy_v1.conversion_progress", "legacy_chunk"),
		("edda_galaxy_v1.conversion_progress", "conversion_binding"),
	] {
		for privilege in ["INSERT", "UPDATE", "REFERENCES"] {
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
				"GRANT {privilege}({column}) ON {relation} TO fixture_source_writer"
			)))
			.execute(&mut owner)
			.await?;
			let audit_refused = audit_import_writer(&mut owner, "fixture_source_writer")
				.await
				.is_err();
			let grant_refused = grant_import_writer(&mut owner, "fixture_source_writer")
				.await
				.is_err();
			if privilege == "UPDATE" {
				// This is an actual restricted-session write capability, even
				// though the synthetic values are left unchanged.
				sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
					"UPDATE {relation} SET {column}={column}"
				)))
				.execute(&mut db)
				.await?;
			}
			protected_results.push(json!({"relation":relation,"column":column,"privilege":privilege,"audit_refused":audit_refused,"grant_refused":grant_refused}));
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
				"REVOKE {privilege}({column}) ON {relation} FROM fixture_source_writer"
			)))
			.execute(&mut owner)
			.await?;
			audit_import_writer(&mut owner, "fixture_source_writer").await?;
		}
	}
	let mut database_results = Vec::new();
	for recipient in ["fixture_source_writer", "PUBLIC"] {
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"GRANT CREATE ON DATABASE \"{}\" TO {recipient}",
			database.name()
		)))
		.execute(&mut owner)
		.await?;
		let audit_refused = audit_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err();
		let grant_refused = grant_import_writer(&mut owner, "fixture_source_writer")
			.await
			.is_err();
		sqlx::raw_sql("CREATE SCHEMA source_escape")
			.execute(&mut db)
			.await?;
		sqlx::raw_sql("DROP SCHEMA source_escape")
			.execute(&mut owner)
			.await?;
		database_results.push(
			json!({"recipient":recipient,"audit_refused":audit_refused,"grant_refused":grant_refused}),
		);
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"REVOKE CREATE ON DATABASE \"{}\" FROM {recipient}",
			database.name()
		)))
		.execute(&mut owner)
		.await?;
		audit_import_writer(&mut owner, "fixture_source_writer").await?;
	}
	println!(
		"{}",
		json!({"r19_protected_columns":protected_results,"r19_database_create":database_results})
	);
	ensure!(
		protected_results
			.iter()
			.chain(&database_results)
			.all(|v| v["audit_refused"] == true && v["grant_refused"] == true),
		"R19 protected column/database CREATE capabilities bypassed audit or provisioning"
	);
	// R20: real delegation on an otherwise closed database must be detected.
	let database_name = format!("\"{}\"", database.name());
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"REVOKE CONNECT ON DATABASE {database_name} FROM PUBLIC"
	)))
	.execute(&mut owner)
	.await?;
	let before: bool = sqlx::query_scalar(
		"SELECT has_database_privilege('fixture_source_bad',current_database(),'CONNECT')",
	)
	.fetch_one(&mut owner)
	.await?;
	ensure!(!before, "fixture grantee already has database access");
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"GRANT CONNECT ON DATABASE {database_name} TO fixture_source_writer WITH GRANT OPTION"
	)))
	.execute(&mut owner)
	.await?;
	let audit_refused = audit_import_writer(&mut owner, "fixture_source_writer")
		.await
		.is_err();
	let grant_refused = grant_import_writer(&mut owner, "fixture_source_writer")
		.await
		.is_err();
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"GRANT CONNECT ON DATABASE {database_name} TO fixture_source_bad"
	)))
	.execute(&mut db)
	.await?;
	let delegated: bool = sqlx::query_scalar(
		"SELECT has_database_privilege('fixture_source_bad',current_database(),'CONNECT')",
	)
	.fetch_one(&mut owner)
	.await?;
	ensure!(
		delegated,
		"restricted writer did not exercise actual database delegation"
	);
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"REVOKE CONNECT ON DATABASE {database_name} FROM fixture_source_bad"
	)))
	.execute(&mut db)
	.await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"REVOKE GRANT OPTION FOR CONNECT ON DATABASE {database_name} FROM fixture_source_writer"
	)))
	.execute(&mut owner)
	.await?;
	audit_import_writer(&mut owner, "fixture_source_writer").await?;
	println!(
		"{}",
		json!({"r20_connect_delegation":{"audit_refused":audit_refused,"grant_refused":grant_refused,"actual_restricted_delegation":delegated}})
	);
	ensure!(
		audit_refused && grant_refused,
		"R20 database CONNECT delegation bypassed audit or provisioning"
	);
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"dedicated_source_writer","real_restricted_connection":true,"log_parameters":true,"fresh_system_storage_and_commerce":true,"private_and_migration_writes_denied":true,"outside_column_and_definer_refused":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?,"synthetic_charges_not_capacity_evidence":true})
	);
	db.close().await?;
	owner.close().await?;
	pg.stop().await?;
	Ok(())
}
