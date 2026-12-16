//! Synthetic plan diagnostic. Does not retry S11 or change its frozen layouts.
use super::*;
const DIRECTORY_SQL: &str = "SELECT s.*,e.base_observed_seconds,e.base_observed_nanos,e.base_original_timestamp,e.exceptions,e.source_coordinates,encode(e.base_record_sha256,'hex') AS record,d.source,d.source_schema,d.transformation,encode(d.artifact_sha256,'hex') AS artifact,d.record_digest_scope FROM edda_galaxy_v1.system_index s JOIN edda_galaxy_v1.directory_evidence e USING(world,address) JOIN edda_galaxy_v1.source_descriptor d ON d.id=e.base_source WHERE s.world=$1 AND s.address=$2";
const ADDRESS: &str = "(CASE WHEN address<0 THEN address::numeric+18446744073709551616::numeric ELSE address::numeric END)::text::edda_galaxy_v1.game_id";
const BRIDGES: [&str; 2] = ["lookup_directory_address", "lookup_evidence_address"];

/// Only for an explicitly labelled compact compatibility variant. Call before
/// its model-empty accounting snapshot so even empty support indexes are charged.
pub(super) async fn add_compact_read_compatibility_indexes(db: &mut PgConnection) -> Result<()> {
	ensure!(
		include_str!("physical_cost_tests.rs").contains(ADDRESS),
		"compact address view expression changed"
	);
	for (table, name) in [
		(Model::Compact.table(), BRIDGES[0]),
		(Model::Compact.evidence(), BRIDGES[1]),
	] {
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"CREATE INDEX {name} ON {table} (({ADDRESS}))"
		)))
		.execute(&mut *db)
		.await?;
	}
	Ok(())
}

fn sanitized(plan: &Value, depth: usize, nodes: &mut Vec<Value>) -> Result<()> {
	ensure!(depth <= 32 && nodes.len() < 128, "bounded plan tree");
	let fields = [
		"Node Type",
		"Relation Name",
		"Index Name",
		"Actual Rows",
		"Actual Loops",
		"Rows Removed by Filter",
		"Rows Removed by Join Filter",
		"Shared Hit Blocks",
		"Shared Read Blocks",
	];
	let mut value = serde_json::Map::new();
	value.insert("depth".into(), json!(depth));
	for field in fields {
		if let Some(v) = plan.get(field) {
			value.insert(field.into(), v.clone());
		}
	}
	value.insert(
		"has_index_condition".into(),
		json!(plan.get("Index Cond").is_some()),
	);
	nodes.push(Value::Object(value));
	if let Some(children) = plan["Plans"].as_array() {
		for child in children {
			sanitized(child, depth + 1, nodes)?;
		}
	}
	Ok(())
}
async fn plan(db: &mut PgConnection, key: SystemKey) -> Result<Vec<Value>> {
	// This is an EXPLAIN-only copy of the actual query, not another row decoder.
	ensure!(
		include_str!("storage.rs").contains(DIRECTORY_SQL),
		"directory SQL changed"
	);
	let value: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {DIRECTORY_SQL}"
	)))
	.bind(world(key.world))
	.bind(key.address.to_string())
	.fetch_one(db)
	.await?;
	let mut nodes = Vec::new();
	sanitized(&value[0]["Plan"], 0, &mut nodes)?;
	Ok(nodes)
}
fn bridge_count(nodes: &[Value]) -> usize {
	nodes
		.iter()
		.filter(|n| {
			BRIDGES.iter().any(|name| n["Index Name"] == *name) && n["has_index_condition"] == true
		})
		.count()
}
#[test]
fn plan_output_omits_parameter_expressions_and_bounds_traversal() -> Result<()> {
	let sensitive = "generated-do-not-emit-value";
	let plan = json!({"Node Type":"Index Scan","Relation Name":"system_index","Index Name":BRIDGES[0],"Index Cond":sensitive,"Filter":sensitive,"Output":[sensitive],"Actual Rows":1,"Plans":[{"Node Type":"Seq Scan","Relation Name":"directory_evidence","Filter":sensitive}]});
	let mut nodes = Vec::new();
	sanitized(&plan, 0, &mut nodes)?;
	ensure!(nodes.len() == 2 && nodes[0]["has_index_condition"] == true);
	ensure!(
		!serde_json::to_string(&nodes)?.contains(sensitive),
		"private expression leaked"
	);
	ensure!(
		sanitized(&plan, 33, &mut nodes).is_err(),
		"depth cap omitted"
	);
	let mut full = vec![Value::Null; 128];
	ensure!(
		sanitized(&plan, 0, &mut full).is_err() && full.len() == 128,
		"node cap omitted"
	);
	Ok(())
}
async fn body(pg: &IsolatedPostgres) -> Result<Value> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	migrate_tiered(&mut db).await?;
	audit_tiered(&mut db).await?;
	let mut recorder = Recorder::default();
	recorder
		.record(&mut db, pg, "compact_plan", "migrated_empty")
		.await?;
	install(&mut db, Model::Compact).await?;
	let input = inputs()?;
	ensure!(
		input.raw_bytes <= 2 * 1024 * 1024 && input.typed_bytes <= 2 * 1024 * 1024,
		"synthetic input bound"
	);
	let pairs = &input.pairs[..900];
	let mut expected = BTreeMap::new();
	fold(&mut expected, pairs)?;
	let mut tx = db.begin().await?;
	write(&mut tx, Model::Compact, pairs).await?;
	tx.commit().await?;
	sqlx::raw_sql("ANALYZE edda_cost.system_index; ANALYZE edda_cost.directory_evidence")
		.execute(&mut db)
		.await?;
	check(&mut db, &expected).await?;
	let key = pairs[10].0.key;
	let before = plan(&mut db, key).await?;
	ensure!(
		bridge_count(&before) == 0,
		"unexpected bridge before installation"
	);
	ensure!(
		before
			.iter()
			.any(|n| n["Node Type"] == "Seq Scan" && n["Relation Name"] == "system_index"),
		"projected-directory scan hypothesis not reproduced"
	);
	ensure!(
		before
			.iter()
			.any(|n| n["Node Type"] == "Seq Scan" && n["Relation Name"] == "directory_evidence"),
		"projected-evidence scan hypothesis not reproduced"
	);
	recorder
		.record(&mut db, pg, "compact_plan", "loaded_without_bridges")
		.await?;
	// All extra index allocation stays in scoped frames. This is a DIFFERENT
	// diagnostic layout, never silently substituted into original S10 or S11.
	add_compact_read_compatibility_indexes(&mut db).await?;
	sqlx::raw_sql("ANALYZE edda_cost.system_index; ANALYZE edda_cost.directory_evidence")
		.execute(&mut db)
		.await?;
	let after = plan(&mut db, key).await?;
	ensure!(
		bridge_count(&after) == 2,
		"unchanged decoder did not use both charged bridge indexes"
	);
	check(&mut db, &expected).await?;
	ensure!(
		audit_tiered(&mut db).await.is_err(),
		"diagnostic layout passed runtime audit"
	);
	recorder
		.record(&mut db, pg, "compact_plan", "loaded_with_bridges")
		.await?;
	Ok(
		json!({"proof":"generated compact decoded-key plan diagnostic","records":pairs.len(),"distinct":expected.len(),"decoder_query_sha256":format!("{:x}",Sha256::digest(DIRECTORY_SQL)),"before":before,"after":after,"indexes":index_shapes(&mut db,Model::Compact).await?,"allocation_names":recorder.encoded_names(),"allocation_frames":recorder.frames,"scope":"unchanged S10 dictionary/fork partitions; all extra bridge allocation included, not added twice","limits":"synthetic plan control only; no S11 timeout-stage attribution, actual headers, forecast or production layout adoption"}),
	)
}
#[tokio::test]
#[ignore = "owned generated compact query plan only; <=1000/2MiB,256MiB/120s"]
async fn decoded_key_lookup_requires_charged_expression_indexes() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120), async {
		let mut pg=IsolatedPostgres::start().await?;
		let root=pg.root().to_path_buf();
		let monitor=footprint::Monitor::start(root.clone(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=body(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture bound refused"))};
		let bounded=monitor.check();let sampled=monitor.summary();drop(monitor);
		let stopped=pg.stop().await;drop(pg);ensure!(!root.exists(),"owned cleanup incomplete");stopped?;bounded?;
		let output=serde_json::to_vec(&json!({"result":result?,"sampled":sampled,"owned_cleanup_confirmed":true}))?;
		ensure!(output.len()<=20*1024,"bounded diagnostic output");
		println!("{}",std::str::from_utf8(&output)?);
		Ok::<_,anyhow::Error>(())
	}).await.context("120s synthetic plan diagnostic deadline")??;
	Ok(())
}
