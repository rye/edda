use super::*;
use crate::database::{Feed, TABLES};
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
		(r#"{"spansh":"day","apply":true}"#, true),
		(r#"{"spansh":"week","apply":true}"#, true),
		(r#"{"spansh":"day"}"#, false),
		(r#"{"spansh":"day","apply":false}"#, false),
		(r#"{"spansh":"full","apply":true}"#, false),
		(r#"{"spansh":"month","apply":true}"#, false),
		(r#"{"spansh":"day","apply":true,"url":"other"}"#, false),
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

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_request_needs_a_worker_with_a_current_lease() -> anyhow::Result<()> {
	let mut pg = edd_test_support::IsolatedPostgres::start().await?;
	let cluster_database = pg.create_database().await?;
	let mut db = cluster_database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let pool = sqlx::PgPool::connect_with(cluster_database.options()).await?;
	let database = DashboardDatabase::from(pool.clone());
	// A database that an older program set up.
	for (table, name) in [("spansh_request", "hidden"), ("hidden", "spansh_request")] {
		let rename = format!("ALTER TABLE edda_galaxy.{table} RENAME TO {name}");
		sqlx::raw_sql(sqlx::AssertSqlSafe(rename))
			.execute(&mut db)
			.await?;
		assert!(!database.request_spansh("week").await?, "{name}");
	}
	assert!(
		!database.request_spansh("day").await?,
		"no scheduled worker"
	);
	sqlx::query("INSERT INTO edda_galaxy.maintenance_status(phase,lease_holder,next_poll,chain_state)
		VALUES ('idle',gen_random_uuid(),now()+interval '1 hour',jsonb_build_object('chain',jsonb_build_object('covered_until',now())))")
		.execute(&mut db).await?;
	assert!(!database.request_spansh("day").await?, "no lease");
	sqlx::query(
		"INSERT INTO edda_galaxy.maintenance_lease(holder,host,expires_at,fencing_token)
		SELECT lease_holder,'fixture',now()-interval '1 second',1 FROM edda_galaxy.maintenance_status",
	)
	.execute(&mut db)
	.await?;
	assert!(!database.request_spansh("day").await?, "expired lease");
	let feed = database.feed(Feed::Progress).await?;
	assert_eq!(feed["spansh_worker_ready"], false);
	sqlx::query("UPDATE edda_galaxy.maintenance_lease SET expires_at=now()+interval '1 minute'")
		.execute(&mut db)
		.await?;
	let feed = database.feed(Feed::Progress).await?;
	assert_eq!(feed["spansh_worker_ready"], true);
	// A reader with access to every status field still cannot enqueue a request.
	sqlx::raw_sql(
		"CREATE ROLE sync_dashboard LOGIN;
		GRANT USAGE ON SCHEMA edda_galaxy TO sync_dashboard;
		GRANT SELECT ON edda_galaxy.import_progress, edda_galaxy.maintenance_status,
			edda_galaxy.spansh_request TO sync_dashboard;
		GRANT SELECT (holder, expires_at) ON edda_galaxy.maintenance_lease TO sync_dashboard;",
	)
	.execute(&mut db)
	.await?;
	let reader_pool =
		sqlx::PgPool::connect_with(cluster_database.options().username("sync_dashboard")).await?;
	let reader = DashboardDatabase::from(reader_pool.clone());
	let feed = reader.feed(Feed::Progress).await?;
	assert!(feed.get("maintenance").is_some());
	assert!(feed.get("spansh_requests").is_none());
	assert!(!reader.request_spansh("day").await?);
	sqlx::query("GRANT UPDATE (requested_at) ON edda_galaxy.spansh_request TO sync_dashboard")
		.execute(&mut db)
		.await?;
	assert_eq!(
		reader.feed(Feed::Progress).await?["spansh_worker_ready"],
		true
	);
	assert!(reader.request_spansh("day").await?);
	sqlx::query("REVOKE UPDATE (requested_at) ON edda_galaxy.spansh_request FROM sync_dashboard")
		.execute(&mut db)
		.await?;
	assert!(!reader.request_spansh("week").await?);
	assert!(
		reader
			.feed(Feed::Progress)
			.await?
			.get("spansh_requests")
			.is_none()
	);
	edd_galaxy::grant_dashboard(&mut db, "sync_dashboard").await?;
	let feed = reader.feed(Feed::Progress).await?;
	assert!(feed.get("spansh_requests").is_some());
	for feed in [Feed::Coverage, Feed::WriteTiming] {
		reader.feed(feed).await?;
	}
	reader.storage().await?;
	reader_pool.close().await;
	assert!(!database.request_spansh("day").await?, "duplicate request");
	assert!(database.request_spansh("week").await?);
	assert!(!database.request_spansh("month").await?);
	sqlx::query("UPDATE edda_galaxy.spansh_request SET started_at=clock_timestamp(), outcome='running' WHERE tier='day'")
		.execute(&mut db)
		.await?;
	for (expiry, state) in [("1 minute", "running"), ("-1 second", "interrupted")] {
		sqlx::query("UPDATE edda_galaxy.maintenance_lease SET expires_at=now()+$1::text::interval")
			.bind(expiry)
			.execute(&mut db)
			.await?;
		let feed = database.feed(Feed::Progress).await?;
		assert_eq!(feed["spansh_requests"][0]["state"], state);
		assert_eq!(feed["spansh_requests"][1]["state"], "queued");
	}
	pool.close().await;
	pg.stop().await?;
	Ok(())
}
