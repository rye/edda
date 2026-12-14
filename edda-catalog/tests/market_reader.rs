use anyhow::Result;
use edda_catalog::reader_scope::{verify_market_query_reader, verify_public_reader};
use edda_galaxy::tiered;
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::{Connection, PgConnection};

#[tokio::test]
#[ignore = "explicit owned PostgreSQL tiered reader capability proof; 256 MiB/120 seconds"]
async fn tiered_reader_has_only_market_bookkeeping_writes() -> Result<()> {
	tokio::time::timeout(std::time::Duration::from_secs(120), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "One proof shares the same database principals across grant and refusal checks"
)]
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut owner = database.connect().await?;
	tiered::migrate_tiered(&mut owner).await?;
	sqlx::raw_sql("REVOKE CREATE ON SCHEMA public FROM PUBLIC; CREATE ROLE fixture_query LOGIN; ALTER ROLE fixture_query SET temp_file_limit='64MB'; CREATE ROLE fixture_legacy LOGIN; CREATE ROLE fixture_indirect NOINHERIT; CREATE SCHEMA edda_private; CREATE TABLE edda_private.commander(secret text)")
		.execute(&mut owner).await?;
	tiered::grant_query_reader(&mut owner, "fixture_query").await?;
	edda_galaxy::grant_reader(&mut owner, "fixture_legacy").await?;
	let mut legacy =
		PgConnection::connect_with(&database.options().username("fixture_legacy")).await?;
	verify_public_reader(&mut legacy).await?;
	assert!(verify_market_query_reader(&mut legacy).await.is_err());
	let mut reader =
		PgConnection::connect_with(&database.options().username("fixture_query")).await?;
	verify_market_query_reader(&mut reader).await?;
	tiered::audit_tiered(&mut reader).await?;
	assert!(verify_public_reader(&mut reader).await.is_err());
	// PUBLIC may read the statistics views until the documented setup revokes it.
	sqlx::raw_sql("CREATE EXTENSION pg_stat_statements SCHEMA public")
		.execute(&mut owner)
		.await?;
	assert!(verify_market_query_reader(&mut reader).await.is_err());
	sqlx::raw_sql("REVOKE ALL ON pg_stat_statements, pg_stat_statements_info FROM PUBLIC")
		.execute(&mut owner)
		.await?;
	verify_market_query_reader(&mut reader).await?;
	verify_public_reader(&mut legacy).await?;
	sqlx::query("ALTER ROLE fixture_query SET temp_file_limit='-1'")
		.execute(&mut owner)
		.await?;
	let mut unbounded =
		PgConnection::connect_with(&database.options().username("fixture_query")).await?;
	assert!(verify_market_query_reader(&mut unbounded).await.is_err());
	unbounded.close().await?;
	sqlx::query("ALTER ROLE fixture_query SET temp_file_limit='64MB'")
		.execute(&mut owner)
		.await?;
	// The per-backend temporary-file cap supplements cooperative admission;
	// it does not cap heap, WAL or the whole filesystem.
	sqlx::query("SET work_mem='64kB'")
		.execute(&mut reader)
		.await?;
	let spill=sqlx::query("SELECT count(*) FROM (SELECT repeat(md5(g::text),128) AS value FROM generate_series(1,40000) g ORDER BY value OFFSET 0) sorted")
		.execute(&mut reader).await.unwrap_err();
	assert_eq!(
		spill
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("53400")
	);
	sqlx::query("SET work_mem='4MB'")
		.execute(&mut reader)
		.await?;
	for (grant, revoke) in [
		(
			"GRANT UPDATE ON edda_market.access TO fixture_query",
			"REVOKE UPDATE ON edda_market.access FROM fixture_query; GRANT UPDATE(last_access) ON edda_market.access TO fixture_query",
		),
		(
			"GRANT UPDATE(head_count) ON edda_market.control TO fixture_query",
			"REVOKE UPDATE(head_count) ON edda_market.control FROM fixture_query",
		),
		(
			"GRANT SELECT ON edda_market.observation TO fixture_query",
			"REVOKE SELECT ON edda_market.observation FROM fixture_query",
		),
		(
			"GRANT SELECT(payload) ON edda_market.observation TO fixture_query",
			"REVOKE SELECT(payload) ON edda_market.observation FROM fixture_query",
		),
		(
			"GRANT USAGE ON SCHEMA edda_galaxy TO fixture_query; GRANT SELECT ON edda_galaxy.entity TO fixture_query",
			"REVOKE SELECT ON edda_galaxy.entity FROM fixture_query",
		),
		(
			"GRANT USAGE ON SCHEMA edda_private TO fixture_query",
			"REVOKE USAGE ON SCHEMA edda_private FROM fixture_query",
		),
		(
			"GRANT UPDATE(last_access) ON edda_market.access TO fixture_query WITH GRANT OPTION",
			"REVOKE GRANT OPTION FOR UPDATE(last_access) ON edda_market.access FROM fixture_query",
		),
		(
			"GRANT UPDATE ON edda_galaxy_v1.system_index TO fixture_indirect; GRANT fixture_indirect TO fixture_query",
			"REVOKE fixture_indirect FROM fixture_query; REVOKE UPDATE ON edda_galaxy_v1.system_index FROM fixture_indirect",
		),
		(
			"CREATE FUNCTION edda_market.fixture_definer() RETURNS integer LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'; GRANT EXECUTE ON FUNCTION edda_market.fixture_definer() TO fixture_query",
			"DROP FUNCTION edda_market.fixture_definer()",
		),
	] {
		sqlx::raw_sql(grant).execute(&mut owner).await?;
		assert!(
			verify_market_query_reader(&mut reader).await.is_err(),
			"accepted {grant}"
		);
		sqlx::raw_sql(revoke).execute(&mut owner).await?;
		verify_market_query_reader(&mut reader).await?;
	}
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut owner)
		.await?;
	let raw = json!({"id64":42,"name":"Synthetic","date":now,"coords":{"x":1,"y":2,"z":3},"stations":[{"id":4_374_738_435u64,"name":"Synthetic Port","updateTime":now,"market":{"updateTime":now,"commodities":[{"name":"Gold","supply":10,"buyPrice":100}]}}]});
	let input = tiered::spansh_record(&raw, serde_json::from_value(json!("live"))?, None)?;
	tiered::ingest_index(&mut owner, &input.directory, &input.directory_evidence).await?;
	let until:String=sqlx::query_scalar("SELECT to_char(($1::text::timestamptz+interval '60 seconds') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'")
		.bind(&now).fetch_one(&mut owner).await?;
	let charges = tiered::markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: until,
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	tiered::markets::ingest(&mut owner, &input.commerce, &now, &charges).await?;
	sqlx::query("SELECT set_config('edda.galaxy_layout','tiered-v1',false),set_config('edda.market_ledger',$1,false)")
		.bind(serde_json::to_string(&charges)?).execute(&mut reader).await?;
	let result = edda_galaxy::find_commodity(
		&mut reader,
		&edda_galaxy::CommodityQuery {
			commodity: "gold".into(),
			center_ly: [0.; 3],
			radius_ly: 10.,
			limit: 10,
			min_stock: 1,
			side: edda_domain::query::CommoditySide::Buy,
			min_demand: 1,
			quantity: None,
			max_age_seconds: None,
			include_carriers: true,
			min_pad: None,
			allow_inferred_pads: false,
			max_arrival_ls: None,
		},
	)
	.await?;
	assert_eq!(result["results"][0]["market_id"], "4374738435");
	for forbidden in [
		"SELECT * FROM edda_market.observation",
		"UPDATE edda_market.control SET head_count=0",
		"UPDATE edda_galaxy_v1.system_index SET name='wrong'",
		"SELECT * FROM edda_private.commander",
	] {
		assert!(sqlx::raw_sql(forbidden).execute(&mut reader).await.is_err());
	}
	// R11: a definer outside the registered schemas can expose an expired raw
	// snapshot despite having no direct table grant. Audit the whole user-defined
	// routine surface, including PUBLIC and latent transitive memberships.
	sqlx::query("UPDATE edda_market.control SET clock_high_water=to_char((statement_timestamp()+interval '31 days') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'")
		.execute(&mut owner).await?;
	let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.retained_history")
		.fetch_one(&mut reader)
		.await?;
	assert_eq!(visible, 0);
	sqlx::raw_sql("CREATE SCHEMA reporting; GRANT USAGE ON SCHEMA reporting TO fixture_query; CREATE FUNCTION reporting.raw_markets() RETURNS SETOF jsonb LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog AS 'SELECT payload FROM edda_market.observation'; REVOKE ALL ON FUNCTION reporting.raw_markets() FROM PUBLIC; CREATE ROLE fixture_routine_leaf NOLOGIN")
		.execute(&mut owner).await?;
	for (grant, revoke, latent) in [
		(
			"GRANT EXECUTE ON FUNCTION reporting.raw_markets() TO fixture_query",
			"REVOKE EXECUTE ON FUNCTION reporting.raw_markets() FROM fixture_query",
			false,
		),
		(
			"GRANT EXECUTE ON FUNCTION reporting.raw_markets() TO PUBLIC",
			"REVOKE EXECUTE ON FUNCTION reporting.raw_markets() FROM PUBLIC",
			false,
		),
		(
			"GRANT EXECUTE ON FUNCTION reporting.raw_markets() TO fixture_routine_leaf; GRANT fixture_routine_leaf TO fixture_indirect; GRANT fixture_indirect TO fixture_query",
			"REVOKE fixture_indirect FROM fixture_query; REVOKE fixture_routine_leaf FROM fixture_indirect; REVOKE EXECUTE ON FUNCTION reporting.raw_markets() FROM fixture_routine_leaf",
			true,
		),
	] {
		sqlx::raw_sql(grant).execute(&mut owner).await?;
		// Structural auditing alone cannot reject objects in another schema.
		tiered::audit_tiered(&mut reader).await?;
		assert!(
			verify_market_query_reader(&mut reader).await.is_err(),
			"accepted {grant}"
		);
		if latent {
			let effective: bool = sqlx::query_scalar(
				"SELECT has_function_privilege(current_user,'reporting.raw_markets()','EXECUTE')",
			)
			.fetch_one(&mut reader)
			.await?;
			assert!(
				!effective,
				"NOINHERIT fixture must hide the effective privilege"
			);
		} else {
			let raw: i64 = sqlx::query_scalar("SELECT count(*) FROM reporting.raw_markets()")
				.fetch_one(&mut reader)
				.await?;
			assert_eq!(
				raw, 1,
				"definer reproduction must reach the synthetic expired snapshot"
			);
		}
		verify_public_reader(&mut legacy).await?;
		sqlx::raw_sql(revoke).execute(&mut owner).await?;
		verify_market_query_reader(&mut reader).await?;
	}
	sqlx::raw_sql(
		"DROP FUNCTION reporting.raw_markets(); DROP SCHEMA reporting; DROP ROLE fixture_routine_leaf",
	)
	.execute(&mut owner)
	.await?;
	verify_market_query_reader(&mut reader).await?;
	// Named-role ACLs are deliberate and do not change the structural migration shape.
	tiered::audit_tiered(&mut owner).await?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"tiered_reader_capabilities","legacy_audit_unchanged":true,"narrow_columns_only":true,"raw_expired_payload_denied":true,"transitive_membership_audited":true,"external_schema_definer_direct_public_noinherit_refused":true,"query_entry_point_passed":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	reader.close().await?;
	legacy.close().await?;
	owner.close().await?;
	pg.stop().await?;
	Ok(())
}
