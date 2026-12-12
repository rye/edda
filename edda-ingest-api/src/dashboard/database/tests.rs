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

#[test]
fn dashboard_database_options_keep_local_defaults_and_encode_remote_parts() -> anyhow::Result<()> {
	let mut options = Options {
		database: Some("galaxy warehouse".into()),
		maintenance_user: Some("dash@fixture".into()),
		..Options::default()
	};
	let baseline = PgConnectOptions::new();
	let local = connect_options(&options)?.unwrap();
	assert_eq!(local.get_host(), baseline.get_host());
	assert_eq!(local.get_port(), baseline.get_port());
	assert_eq!(local.get_socket(), baseline.get_socket());

	options.database_host = Some("db.example.invalid".into());
	options.database_port = Some(6543);
	let remote = connect_options(&options)?.unwrap();
	assert_eq!(remote.get_host(), "db.example.invalid");
	assert_eq!(remote.get_port(), 6543);
	assert_eq!(remote.get_database(), Some("galaxy warehouse"));
	assert_eq!(remote.get_username(), "dash@fixture");
	assert_eq!(
		remote.get_application_name(),
		Some("edda-dashboard-maintenance")
	);
	assert_eq!(
		crate::postgres_options::remote_url(
			"dashboard",
			"galaxy warehouse",
			"dash@fixture",
			Some("db.example.invalid"),
			Some(6543)
		)?,
		"postgres:///?user=dash%40fixture&dbname=galaxy%20warehouse&host=db%2Eexample%2Einvalid&port=6543"
	);
	options.database_host = Some("2001:db8::1".into());
	assert_eq!(
		connect_options(&options)?.unwrap().get_host(),
		"2001:db8::1"
	);
	options.database_host = Some("db.example.invalid?password=fixture".into());
	assert!(connect_options(&options).is_err());
	options.database_host = None;
	options.maintenance_user = Some("dash:fixture".into());
	assert!(connect_options(&options).is_err());
	options.maintenance_user = Some("dash".into());
	options.database = Some("galaxy password=fixture".into());
	assert!(connect_options(&options).is_err());
	Ok(())
}
