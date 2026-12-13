//! Operator-only PostgreSQL measurements. No acquisition, policy or cleanup.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};

/// # Errors
/// Returns an error if storage counters or optional exact catalog counts cannot be queried.
pub async fn storage(db: &mut PgConnection, exact_catalog_counts: bool) -> Result<Value> {
	edda_pg_session::ensure_idle_connection(db)
		.await
		.map_err(|_| anyhow::anyhow!("storage report requires its own idle SQL connection"))?;
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL statement_timeout='5s';SET LOCAL lock_timeout='500ms';").execute(&mut *tx).await?;
	let database_bytes: i64 =
		sqlx::query_scalar("SELECT pg_catalog.pg_database_size(pg_catalog.current_database())")
			.fetch_one(&mut *tx)
			.await?;
	let generation = edda_catalog::catalog_generation(&mut tx).await?;
	let rows=sqlx::query("SELECT n.nspname AS schema,c.relname AS relation,c.reltuples::float8 AS estimated_rows,pg_catalog.pg_relation_size(c.oid)::bigint AS main_heap_bytes,pg_catalog.pg_table_size(c.oid)::bigint AS table_bytes,pg_catalog.pg_indexes_size(c.oid)::bigint AS index_bytes,pg_catalog.pg_total_relation_size(c.oid)::bigint AS total_bytes FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname IN('edda_catalog','edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander') AND c.relkind IN('r','m') ORDER BY n.nspname,c.relname LIMIT 513").fetch_all(&mut *tx).await?;
	ensure!(rows.len() <= 512, "managed storage inventory exceeds bound");
	let mut managed = 0i64;
	let mut tables = Vec::with_capacity(rows.len());
	for row in rows {
		let total: i64 = row.get("total_bytes");
		managed += total;
		let estimate: f64 = row.get("estimated_rows");
		tables.push(json!({"schema":row.get::<String,_>("schema"),"relation":row.get::<String,_>("relation"),"main_heap_bytes":row.get::<i64,_>("main_heap_bytes"),"table_bytes_including_toast_and_forks":row.get::<i64,_>("table_bytes"),"index_bytes":row.get::<i64,_>("index_bytes"),"total_bytes":total,"estimated_rows":if estimate>=0.0{Some(estimate)}else{None}}));
	}
	let exact: serde_json::Map<String, Value> = if exact_catalog_counts {
		serde_json::from_value(edda_catalog::resource_counts(&mut tx).await?)?
	} else {
		serde_json::Map::new()
	};
	let prepared = edda_ingestion::registered_resource_summary(&mut tx).await?;
	#[expect(
		clippy::cast_precision_loss,
		reason = "the existing JSON ratio is a floating-point estimate derived from exact counts"
	)]
	let ratio = |relation: &str, key: &str| -> Value {
		let Some(count) = exact.get(key).and_then(Value::as_i64).filter(|n| *n > 0) else {
			return Value::Null;
		};
		let bytes = tables
			.iter()
			.find(|t| t["schema"] == "edda_catalog" && t["relation"] == relation)
			.and_then(|t| t["total_bytes"].as_i64());
		bytes.map_or(Value::Null, |bytes| json!(bytes as f64 / count as f64))
	};
	let unit_cost = json!({"system_identity_relation_bytes_per_system":ratio("system_catalog","systems"),"position_relation_bytes_per_position":ratio("system_positions","positions"),"body_identity_relation_bytes_per_body":ratio("body_catalog","body_identities"),"body_observation_relation_bytes_per_observation":ratio("body_observation","body_observations"),"material_relation_bytes_per_observation":ratio("body_material_observation","material_observations")});
	tx.commit().await?;
	Ok(
		json!({"scope":"operator_only","catalog_generation":generation,"database_bytes":database_bytes,"managed_relation_bytes":managed,"unattributed_database_bytes":database_bytes.saturating_sub(managed),"relations":tables,"exact_catalog_counts":if exact_catalog_counts{Some(exact)}else{None},"unit_cost_bytes":unit_cost,"registered_prepared_sources":prepared,"measurement_caveats":["Relation bytes include indexes, TOAST and allocated page overhead; small samples are not scale forecasts.","Estimated rows are planner estimates and may be unknown or stale; exact counts are optional and deadline-bounded.","Database and relation sizes are live physical measurements, not MVCC snapshots or geographic completeness.","Registered source bytes are declared stream bytes; they do not measure archive duplicates, filesystem free space or unregistered files.","WAL/temp/backup headroom, peak aggregate RAM, throughput and low-disk watermarks remain separate unmeasured requirements."]}),
	)
}
