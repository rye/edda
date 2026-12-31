//! Operator-only PostgreSQL measurements. No acquisition, policy or cleanup.
use anyhow::{Context, Result, ensure};
use edd_catalog::ResourceCounts;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};

/// Reports how much space the database and its tables take.
///
/// This is for an operator. It changes nothing, and needs a connection without an open
/// transaction. The report has, for example,
///
/// - `database_bytes`: the size of the whole database,
/// - `relations`: the tables of the schemas that this crate handles, with the bytes of the
///   table, of its indexes and of both,
/// - `unattributed_database_bytes`: everything else in the database,
/// - `measurement_caveats`: sentences that say what the numbers do not tell.
///
/// `estimated_rows` of a table is PostgreSQL's own estimate. It can be out of date, and is
/// `null` if there is none. If `exact_catalog_counts` is `true`, the function counts the
/// systems, bodies and other entries of the catalog, and computes the bytes for each.
/// Otherwise these fields are `null`.
///
/// # Errors
///
/// Returns an error if a transaction is open, if the database cannot be read, or if a
/// query takes longer than 5 seconds. Exact counts can take that long in a large catalog.
pub async fn storage(db: &mut PgConnection, exact_catalog_counts: bool) -> Result<Value> {
	edd_pg_session::ensure_idle_connection(db)
		.await
		.context("storage report requires its own idle SQL connection")?;
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL statement_timeout='5s';SET LOCAL lock_timeout='500ms';").execute(&mut *tx).await?;
	let database_bytes: i64 =
		sqlx::query_scalar("SELECT pg_catalog.pg_database_size(pg_catalog.current_database())")
			.fetch_one(&mut *tx)
			.await?;
	let generation = edd_catalog::catalog_generation(&mut tx).await?;
	let rows = sqlx::query(
		"SELECT n.nspname AS schema,c.relname AS relation,c.reltuples::float8 \
		AS estimated_rows,pg_catalog.pg_relation_size(c.oid)::bigint AS main_heap_bytes,\
		pg_catalog.pg_table_size(c.oid)::bigint AS table_bytes,\
		pg_catalog.pg_indexes_size(c.oid)::bigint AS index_bytes,\
		pg_catalog.pg_total_relation_size(c.oid)::bigint AS total_bytes \
		FROM pg_catalog.pg_class c \
		JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
		WHERE n.nspname IN('edda_catalog','edda_retention','edda_ingestion',\
		'edda_cache','edda_runtime','edda_private','edda_commander') \
		AND c.relkind IN('r','m') ORDER BY n.nspname,c.relname \
		LIMIT 513",
	)
	.fetch_all(&mut *tx)
	.await?;
	ensure!(rows.len() <= 512, "managed storage inventory exceeds bound");
	let mut managed = 0i64;
	let mut tables = Vec::with_capacity(rows.len());
	for row in rows {
		let total: i64 = row.get("total_bytes");
		managed += total;
		let estimate: f64 = row.get("estimated_rows");
		tables.push(json!({
			"schema":row.get::<String, _>("schema"),
			"relation":row.get::<String, _>("relation"),
			"main_heap_bytes":row.get::<i64, _>("main_heap_bytes"),
			"table_bytes_including_toast_and_forks":row.get::<i64, _>("table_bytes"),
			"index_bytes":row.get::<i64, _>("index_bytes"),
			"total_bytes":total,
			"estimated_rows":(estimate >= 0.0).then_some(estimate)
		}));
	}
	let exact = if exact_catalog_counts {
		Some(edd_catalog::resource_counts(&mut tx).await?)
	} else {
		None
	};
	let sources = edd_ingestion::registered_resource_summary(&mut tx).await?;
	let mut prepared = serde_json::to_value(sources)?;
	prepared["entry_counts_are_distinct_identities"] = false.into();
	#[expect(
		clippy::cast_precision_loss,
		reason = "the existing JSON ratio is a floating-point estimate derived from exact counts"
	)]
	let ratio = |relation: &str, count: fn(ResourceCounts) -> i64| -> Option<f64> {
		let count = exact.map(count).filter(|count| *count > 0)?;
		let bytes = tables
			.iter()
			.find(|t| t["schema"] == "edda_catalog" && t["relation"] == relation)?["total_bytes"]
			.as_i64()?;
		Some(bytes as f64 / count as f64)
	};
	let unit_cost = json!({
		"system_identity_relation_bytes_per_system":ratio("system_catalog",|c|c.systems),
		"position_relation_bytes_per_position":ratio("system_positions",|c|c.positions),
		"body_identity_relation_bytes_per_body":ratio("body_catalog",|c|c.body_identities),
		"body_observation_relation_bytes_per_observation":ratio("body_observation",|c|c.body_observations),
		"material_relation_bytes_per_observation":ratio("body_material_observation",|c|c.material_observations)
	});
	tx.commit().await?;
	Ok(json!({
		"scope":"operator_only",
		"catalog_generation":generation,
		"database_bytes":database_bytes,
		"managed_relation_bytes":managed,
		"unattributed_database_bytes":database_bytes.saturating_sub(managed),
		"relations":tables,
		"exact_catalog_counts":exact,
		"unit_cost_bytes":unit_cost,
		"registered_prepared_sources":prepared,
		"measurement_caveats":["Relation bytes include indexes, TOAST and allocated page overhead; small samples are not scale forecasts.","Estimated rows are planner estimates and may be unknown or stale; exact counts are optional and deadline-bounded.","Database and relation sizes are live physical measurements, not MVCC snapshots or geographic completeness.","Registered source bytes are declared stream bytes; they do not measure archive duplicates, filesystem free space or unregistered files.","WAL/temp/backup headroom, peak aggregate RAM, throughput and low-disk watermarks remain separate unmeasured requirements."]
	}))
}
