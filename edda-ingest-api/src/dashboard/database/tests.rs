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
async fn maintenance_request_wire_matrix() {
	let app = router(Credential::new("synthetic-dashboard-token"), None);
	for action in [
		"analyze",
		"vacuum",
		"purge_evidence",
		"compact_records",
		"compact_baseline",
		"unknown",
	] {
		for (table, table_accepted, no_table) in [
			("", false, true),
			(r#","table":null"#, false, true),
			(r#","table":"entity""#, true, false),
			(r#","table":"evidence""#, true, false),
			(r#","table":"system_record_chunk""#, true, false),
			(r#","table":"system_record_location""#, true, false),
			(r#","table":"baseline_chunk""#, true, false),
			(r#","table":"baseline_system""#, true, false),
			(r#","table":"""#, false, false),
			(r#","table":"pg_authid""#, false, false),
			(r#","table":"entity; DROP TABLE x""#, false, false),
			(r#","table":{"entity":null}"#, false, false),
		] {
			let table_accepted = match action {
				"analyze" | "vacuum" => table_accepted,
				_ => no_table,
			};
			// Limit acceptance for table maintenance, evidence purge and record compaction.
			for (limit, [table_limit, purge_limit, compact_limit]) in [
				("", [true, true, false]),
				(r#","limit":null"#, [false; 3]),
				(r#","limit":0"#, [true, false, false]),
				(r#","limit":-1"#, [true, false, false]),
				(r#","limit":1"#, [true; 3]),
				(r#","limit":5"#, [true; 3]),
				(r#","limit":6"#, [true, true, false]),
				(r#","limit":10000"#, [true, true, false]),
				(r#","limit":10001"#, [true, false, false]),
				(r#","limit":9223372036854775807"#, [true, false, false]),
				(r#","limit":9223372036854775808"#, [false; 3]),
				(r#","limit":1.0"#, [false; 3]),
				(r#","limit":1.5"#, [false; 3]),
				(r#","limit":"1""#, [false; 3]),
				(r#","limit":true"#, [false; 3]),
			] {
				let limit_accepted = match action {
					"analyze" | "vacuum" => table_limit,
					"purge_evidence" => purge_limit,
					"compact_records" | "compact_baseline" => compact_limit,
					_ => false,
				};
				for (suffix, fields_accepted) in [
					("", true),
					(r#","apply":false"#, true),
					(r#","apply":true"#, true),
					(r#","apply":null"#, false),
					(r#","extra":0"#, false),
				] {
					let body = format!(r#"{{"action":"{action}"{table}{limit}{suffix}}}"#);
					assert_maintenance_response(
						&app,
						body,
						table_accepted && limit_accepted && fields_accepted,
					)
					.await;
				}
			}
		}
	}
}

#[tokio::test]
async fn maintenance_request_json_forms() {
	let app = router(Credential::new("synthetic-dashboard-token"), None);
	for (body, accepted) in [
		(r#"{"action":{"vacuum":null},"table":"entity"}"#, true),
		(r#"["analyze","entity"]"#, true),
		(r#"["compact_records",null,1,true]"#, true),
		(r#"["compact_records",null]"#, false),
		(r#"["analyze","entity",1,false,0]"#, false),
		(
			r#"{"action":"vacuum","table":"entity","table":"entity"}"#,
			false,
		),
		(
			r#"{"action":"vacuum","table":"entity","limit":1,"limit":1}"#,
			false,
		),
		(r#"{"table":"entity"}"#, false),
		(r#"{"action":null,"table":"entity"}"#, false),
		(r#"{"action":1,"table":"entity"}"#, false),
		(r#"{"action":"Vacuum","table":"entity"}"#, false),
		(r#"{"action":"vacuum","table":"ENTITY"}"#, false),
		(r#"{"action":"vacuum","table":"entity"} true"#, false),
		("null", false),
		("{", false),
	] {
		assert_maintenance_response(&app, body.into(), accepted).await;
	}
}

#[test]
fn maintenance_decodes_typed_operations_and_modes() {
	for (body, operation, mode) in [
		(
			br#"{"action":"analyze","table":"system_record_location","limit":-1}"#.as_slice(),
			Operation::Table(
				TableCommand::Analyze,
				MaintenanceTable("system_record_location"),
			),
			Mode::Preview,
		),
		// The embedded dashboard sends the old names, which select the same tables.
		(
			br#"{"action":"analyze","table":"baseline_system"}"#,
			Operation::Table(
				TableCommand::Analyze,
				MaintenanceTable("system_record_location"),
			),
			Mode::Preview,
		),
		(
			br#"{"action":"vacuum","table":"baseline_chunk","apply":true}"#,
			Operation::Table(
				TableCommand::Vacuum,
				MaintenanceTable("system_record_chunk"),
			),
			Mode::Apply,
		),
		(
			br#"{"action":"compact_baseline","limit":5}"#,
			Operation::CompactRecords(BatchLimit(5)),
			Mode::Preview,
		),
		(
			br#"{"action":"vacuum","table":"entity","apply":true}"#,
			Operation::Table(TableCommand::Vacuum, MaintenanceTable("entity")),
			Mode::Apply,
		),
		(
			br#"{"action":"purge_evidence","table":null,"apply":false}"#,
			Operation::PurgeEvidence(BatchLimit(1000)),
			Mode::Preview,
		),
		(
			br#"{"action":"purge_evidence","limit":10000,"apply":true}"#,
			Operation::PurgeEvidence(BatchLimit(10_000)),
			Mode::Apply,
		),
		(
			br#"{"action":"compact_records","limit":5}"#,
			Operation::CompactRecords(BatchLimit(5)),
			Mode::Preview,
		),
	] {
		assert_eq!(decode_operation(body).unwrap(), (operation, mode));
	}
	for body in [
		br#"{"action":"analyze","table":{"entity":null}}"#.as_slice(),
		br#"{"action":"vacuum","table":"pg_authid"}"#,
		br#"{"action":"purge_evidence","limit":10001}"#,
		br#"{"action":"compact_records"}"#,
	] {
		assert!(decode_operation(body).is_err());
	}
}

#[test]
fn maintenance_preview_has_no_table_command_and_uses_dry_run() {
	for (command, name) in [
		(TableCommand::Analyze, "ANALYZE"),
		(TableCommand::Vacuum, "VACUUM (ANALYZE)"),
	] {
		for (mode, applied, status) in [
			(Mode::Preview, false, "preview"),
			(Mode::Apply, true, "completed"),
		] {
			let (sql, result) = table_maintenance(command, MaintenanceTable("entity"), mode);
			assert_eq!(
				sql,
				applied.then(|| format!("{name} edda_galaxy.\"entity\""))
			);
			assert_eq!(
				result,
				json!({"status":status,"operation":name,"table":"entity","applied":applied,"effect":"ANALYZE refreshes planner statistics. Ordinary VACUUM makes dead space reusable; it does not shrink the database file. No VACUUM FULL or service restart is performed."})
			);
			assert_eq!(mode.dry_run(), !applied);
		}
	}
}

fn assert_relations_described(snapshot: &Value) {
	let tables = snapshot["tables"].as_array().unwrap();
	assert!(tables.iter().any(|table| table["name"] == "entity"));
	for row in tables.iter().chain(snapshot["indexes"].as_array().unwrap()) {
		assert!(row["description"].is_string(), "{row}");
	}
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL maintenance fixture; never starts a server or uses the live database"]
async fn storage_previews_and_maintenance_preserve_current_evidence() -> anyhow::Result<()> {
	let database = edda_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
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
	assert_relations_described(&snapshot);
	assert_eq!(
		snapshot["capabilities"],
		json!({"purge_evidence":true,"compact_records":true})
	);
	let run = |body: &str| {
		let (operation, mode) = decode_operation(body.as_bytes()).unwrap();
		run_operation(&pool, operation, mode)
	};
	let preview = run(r#"{"action":"purge_evidence","limit":1}"#).await?;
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
	let result = run(r#"{"action":"purge_evidence","limit":1,"apply":true}"#).await?;
	assert_eq!(result["deleted"], 1);
	let retained:Vec<String>=sqlx::query_scalar("SELECT hash FROM edda_galaxy.evidence WHERE hash IN ('old-current','recent-unused') ORDER BY hash").fetch_all(&mut db).await?;
	assert_eq!(retained, vec!["old-current", "recent-unused"]);
	for action in ["analyze", "vacuum"] {
		let preview = run(&format!(r#"{{"action":"{action}","table":"entity"}}"#)).await?;
		assert_eq!(preview["applied"], false);
		assert_eq!(
			run(&format!(
				r#"{{"action":"{action}","table":"entity","apply":true}}"#
			))
			.await?["status"],
			"completed"
		);
	}
	// The old table names must reach the tables, not the compatibility views.
	for (old, current) in [
		("baseline_chunk", "system_record_chunk"),
		("baseline_system", "system_record_location"),
	] {
		let maintained = "SELECT vacuum_count>0 AND analyze_count>0 FROM pg_stat_user_tables WHERE schemaname='edda_galaxy' AND relname=$1";
		let before: bool = sqlx::query_scalar(maintained)
			.bind(current)
			.fetch_one(&mut db)
			.await?;
		assert!(!before);
		let result = run(&format!(
			r#"{{"action":"vacuum","table":"{old}","apply":true}}"#
		))
		.await?;
		assert_eq!(result["table"], current);
		let after: bool = sqlx::query_scalar(maintained)
			.bind(current)
			.fetch_one(&mut db)
			.await?;
		assert!(after);
	}
	assert_eq!(
		run(r#"{"action":"compact_baseline","limit":1}"#).await?["status"],
		"preview"
	);
	assert_eq!(
		run(r#"{"action":"compact_records","limit":1}"#).await?["status"],
		"preview"
	);
	assert_eq!(
		run(r#"{"action":"compact_records","limit":1,"apply":true}"#).await?["status"],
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
