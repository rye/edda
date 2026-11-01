use super::*;

#[test]
fn operations_are_bounded_and_do_not_accept_arbitrary_sql() {
	for value in [
		json!({"action":"vacuum","table":"entity"}),
		json!({"action":"analyze","table":"baseline_system"}),
		json!({"action":"purge_evidence","limit":1000}),
		json!({"action":"compact_baseline","limit":5}),
	] {
		assert!(serde_json::from_value::<Operation>(value).unwrap().valid());
	}
	for value in [
		json!({"action":"vacuum","table":"entity; DROP TABLE x"}),
		json!({"action":"vacuum","table":"pg_authid"}),
		json!({"action":"purge_evidence","limit":10001}),
		json!({"action":"compact_baseline","limit":6}),
		json!({"action":"compact_baseline","limit":0}),
	] {
		assert!(!serde_json::from_value::<Operation>(value).unwrap().valid());
	}
	assert!(
		serde_json::from_value::<Operation>(json!({"action":"sql","query":"SELECT 1"})).is_err()
	);
	assert!(
		serde_json::from_value::<Operation>(
			json!({"action":"vacuum","table":"entity","query":"SELECT 1"})
		)
		.is_err()
	);
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL maintenance fixture; never starts a server or uses the live database"]
async fn storage_previews_and_maintenance_preserve_current_evidence() -> anyhow::Result<()> {
	let database = edda_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	edda_galaxy::ingest_spansh_system(
		&mut db,
		&json!({"id64":1,"name":"Fixture","date":"2026-11-01T00:00:00Z","coords":{"x":0,"y":0,"z":0}}),
		"fixture",
	)
	.await?;
	sqlx::query("INSERT INTO edda_galaxy.evidence(hash,observed_at,source,refs,received_at) VALUES ('old-unused',now()-interval '60 days','fixture',0,now()-interval '60 days'),('old-current',now()-interval '60 days','fixture',1,now()-interval '60 days'),('recent-unused',now(),'fixture',0,now())").execute(&mut db).await?;
	let pool = PgPoolOptions::new()
		.max_connections(2)
		.connect_with(database.options())
		.await?;
	let snapshot = read_snapshot(&pool).await?;
	assert_eq!(snapshot["status"], "available");
	assert_eq!(snapshot["database"]["name"], database.name());
	assert!(snapshot["database"]["size_bytes"].as_i64().unwrap() > 0);
	assert!(
		snapshot["tables"]
			.as_array()
			.unwrap()
			.iter()
			.any(|t| t["name"] == "entity")
	);
	let operation = |action, table, apply| Operation {
		action,
		table,
		limit: 1,
		apply,
	};
	let preview = run_operation(&pool, operation(Action::PurgeEvidence, None, false)).await?;
	assert_eq!(preview["eligible"], 1);
	assert_eq!(preview["deleted"], 0);
	assert_eq!(
		sqlx::query_scalar::<_, i64>(
			"SELECT count(*) FROM edda_galaxy.evidence WHERE hash='old-unused'"
		)
		.fetch_one(&mut db)
		.await?,
		1
	);
	let result = run_operation(&pool, operation(Action::PurgeEvidence, None, true)).await?;
	assert_eq!(result["deleted"], 1);
	let retained:Vec<String>=sqlx::query_scalar("SELECT hash FROM edda_galaxy.evidence WHERE hash IN ('old-current','recent-unused') ORDER BY hash").fetch_all(&mut db).await?;
	assert_eq!(retained, vec!["old-current", "recent-unused"]);
	for action in [Action::Analyze, Action::Vacuum] {
		let preview = run_operation(&pool, operation(action, Some("entity".into()), false)).await?;
		assert_eq!(preview["applied"], false);
		assert_eq!(
			run_operation(&pool, operation(action, Some("entity".into()), true)).await?["status"],
			"completed"
		);
	}
	assert_eq!(
		run_operation(&pool, operation(Action::CompactBaseline, None, false)).await?["status"],
		"preview"
	);
	assert_eq!(
		run_operation(&pool, operation(Action::CompactBaseline, None, true)).await?["status"],
		"completed"
	);
	assert_eq!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_galaxy.entity WHERE kind='system'")
			.fetch_one(&mut db)
			.await?,
		1
	);
	pool.close().await;
	Ok(())
}
