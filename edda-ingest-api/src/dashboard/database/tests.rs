use super::*;
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use tower::ServiceExt;

async fn assert_maintenance_response(app: &Router, body: String, accepted: bool) {
	let response = app
		.clone()
		.oneshot(
			Request::post("/v1/dashboard/maintenance")
				.header("authorization", "Bearer synthetic-dashboard-token")
				.header("content-type", "application/json")
				.body(Body::from(body.clone()))
				.unwrap(),
		)
		.await
		.unwrap();
	let (status, expected) = if accepted {
		(
			StatusCode::SERVICE_UNAVAILABLE,
			br#"{"error":"database_not_configured"}"#.as_slice(),
		)
	} else {
		(
			StatusCode::BAD_REQUEST,
			br#"{"error":"invalid_maintenance_operation"}"#.as_slice(),
		)
	};
	assert_eq!(response.status(), status, "{body}");
	assert_eq!(
		to_bytes(response.into_body(), 4096).await.unwrap(),
		expected,
		"{body}"
	);
}

#[tokio::test]
async fn maintenance_takes_one_command_and_one_typed_table() {
	let app = router(Credential::new("synthetic-dashboard-token"), None);
	for (body, accepted) in [
		(r#"{"action":"vacuum","table":"system"}"#, true),
		(
			r#"{"action":"analyze","table":"market","apply":true}"#,
			true,
		),
		(r#"{"action":"analyze","table":"body","apply":false}"#, true),
		(r#"{"action":"analyze","table":"entity"}"#, false),
		(r#"{"action":"analyze","table":"migration"}"#, false),
		(r#"{"action":"analyze","table":"SYSTEM"}"#, false),
		(r#"{"action":"analyze","table":""}"#, false),
		(
			r#"{"action":"analyze","table":"body; DROP TABLE x"}"#,
			false,
		),
		(r#"{"action":"analyze","table":null}"#, false),
		(r#"{"action":"analyze"}"#, false),
		(r#"{"action":"Vacuum","table":"system"}"#, false),
		(r#"{"action":"purge_evidence","table":"system"}"#, false),
		(r#"{"table":"system"}"#, false),
		(
			r#"{"action":"vacuum","table":"system","apply":null}"#,
			false,
		),
		(r#"{"action":"vacuum","table":"system","limit":1}"#, false),
		(
			r#"{"action":"vacuum","table":"system","table":"body"}"#,
			false,
		),
		(r#"{"action":"vacuum","table":"system"} true"#, false),
		("null", false),
		("{", false),
	] {
		assert_maintenance_response(&app, body.into(), accepted).await;
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn storage_is_reported_and_maintained_without_the_retained_tables() -> anyhow::Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	let pool = PgPoolOptions::new()
		.max_connections(2)
		.connect_with(database.options())
		.await?;
	let before = read_snapshot(&pool).await?;
	assert!(
		before["tables"]
			.as_array()
			.unwrap()
			.iter()
			.all(|table| table["schema"] == "edda_galaxy" && table["can_maintain"] == false),
		"the typed schema is not there yet"
	);
	edda_galaxy_store::install(&mut db).await?;
	edda_galaxy::drop_retained(&mut db, &serde_json::Value::Null).await?;

	let snapshot = read_snapshot(&pool).await?;
	assert_eq!(snapshot["status"], "available");
	assert_eq!(snapshot["database"]["name"], database.name());
	assert!(snapshot["database"]["size_bytes"].as_i64().unwrap() > 0);
	let tables = snapshot["tables"].as_array().unwrap();
	for row in tables.iter().chain(snapshot["indexes"].as_array().unwrap()) {
		assert!(row["description"].is_string(), "{row}");
	}
	let installed: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM pg_tables WHERE schemaname IN ('galaxy','edda_galaxy')",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(i64::try_from(tables.len())?, installed);
	let mut maintained: Vec<_> = tables
		.iter()
		.filter(|table| table["can_maintain"] == true)
		.map(|table| {
			assert_eq!(table["schema"], "galaxy");
			table["name"].as_str().unwrap()
		})
		.collect();
	maintained.sort_unstable();
	let mut offered = TABLES;
	offered.sort_unstable();
	assert_eq!(maintained, offered);

	for command in [Command::Analyze, Command::Vacuum] {
		for (apply, status) in [(false, "preview"), (true, "completed")] {
			let result = run(
				&pool,
				&Operation {
					command,
					table: Table("system".into()),
					apply,
				},
			)
			.await?;
			assert_eq!(result["status"], status);
			assert_eq!(result["applied"], apply);
		}
	}
	let counts: (i64, i64) = sqlx::query_as(
		"SELECT vacuum_count, analyze_count FROM pg_stat_user_tables WHERE relid='galaxy.system'::regclass",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(counts, (1, 2), "a preview runs nothing");
	pool.close().await;
	pg.stop().await?;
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
		remote.get_options(),
		Some(
			"-c statement_timeout=30000 -c lock_timeout=1000 -c idle_in_transaction_session_timeout=40000 -c search_path=pg_catalog,pg_temp"
		)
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
