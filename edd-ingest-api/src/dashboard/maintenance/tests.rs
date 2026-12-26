use super::*;
use crate::database::TABLES;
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
async fn storage_is_reported_and_maintained() -> anyhow::Result<()> {
	let mut pg = edd_test_support::IsolatedPostgres::start().await?;
	let cluster_database = pg.create_database().await?;
	let mut db = cluster_database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let pool = sqlx::PgPool::connect_with(cluster_database.options()).await?;
	let database = DashboardDatabase::from(pool.clone());
	let before = database.storage().await?;
	assert!(
		before["tables"]
			.as_array()
			.unwrap()
			.iter()
			.all(|table| table["schema"] == "edda_galaxy" && table["can_maintain"] == false),
		"the galaxy schema is not there yet"
	);
	edd_galaxy_store::install(&mut db).await?;

	let snapshot = database.storage().await?;
	assert_eq!(snapshot["status"], "available");
	assert_eq!(snapshot["database"]["name"], cluster_database.name());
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
				&database,
				&Operation {
					command,
					table: Table::try_from("system".to_owned()).unwrap(),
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
