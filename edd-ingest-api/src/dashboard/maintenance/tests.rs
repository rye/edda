use super::*;
use crate::database::{Feed, TABLES, TileCommand};
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use edd_galaxy::explorer::v3::UnscannedCheck::Bodies;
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
		(r#"{"spansh":"month","apply":true}"#, true),
		(r#"{"spansh":"day","apply":true,"url":"other"}"#, false),
		(r#"{"tiles":"stop","apply":true}"#, true),
		(r#"{"tiles":"stop"}"#, false),
		(r#"{"tiles":"stop","apply":false}"#, false),
		(r#"{"tiles":"stop","generation":"1","apply":true}"#, false),
		(
			r#"{"tiles":"build","unscanned_check":"bodies","apply":true}"#,
			true,
		),
		(
			r#"{"tiles":"measure","unscanned_check":"totals","apply":true}"#,
			true,
		),
		(r#"{"tiles":"build","apply":true}"#, false),
		(
			r#"{"tiles":"build","unscanned_check":"none","apply":true}"#,
			false,
		),
		(
			r#"{"tiles":"build","unscanned_check":"bodies","format":1,"apply":true}"#,
			false,
		),
		(
			r#"{"tiles":"publish","generation":"12","apply":true}"#,
			true,
		),
		(r#"{"tiles":"discard","generation":"0","apply":true}"#, true),
		(
			r#"{"tiles":"roll_back","generation":"12","apply":true}"#,
			true,
		),
		(r#"{"tiles":"remove","generation":"3","apply":true}"#, true),
		(r#"{"tiles":"remove","apply":true}"#, false),
		(r#"{"tiles":"publish","apply":true}"#, false),
		(
			r#"{"tiles":"publish","generation":"-1","apply":true}"#,
			false,
		),
		(r#"{"tiles":"publish","generation":12,"apply":true}"#, false),
		(r#"{"tiles":"schedule","every_days":14,"apply":true}"#, true),
		(r#"{"tiles":"schedule","every_days":0,"apply":true}"#, true),
		(r#"{"tiles":"schedule","every_days":1,"apply":true}"#, false),
		(r#"{"tiles":"schedule","apply":true}"#, false),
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
		"SELECT vacuum_count, analyze_count FROM pg_stat_user_tables \
		WHERE relid='galaxy.system'::regclass",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(counts, (1, 2), "a preview runs nothing");
	pool.close().await;
	pg.stop().await?;
	Ok(())
}

/// A worker with coverage and a lease that is valid for a minute.
const WORKER: &str = "INSERT INTO edda_galaxy.maintenance_status(phase,lease_holder,next_poll,chain_state)
		VALUES ('idle',gen_random_uuid(),now()+interval '1 hour',
			jsonb_build_object('chain',jsonb_build_object('covered_until',now())));
	INSERT INTO edda_galaxy.maintenance_lease(holder,host,expires_at,fencing_token)
		SELECT lease_holder,'fixture',now()+interval '1 minute',1 FROM edda_galaxy.maintenance_status";

async fn run_sql(db: &mut sqlx::PgConnection, sql: &'static str) -> anyhow::Result<()> {
	sqlx::raw_sql(sql).execute(db).await?;
	Ok(())
}

/// Tier, state and whether it can be requested.
fn states(feed: &Value) -> Vec<(&str, &str, bool)> {
	let dumps = feed["spansh_dumps"].as_array().unwrap();
	dumps
		.iter()
		.map(|dump| {
			(
				dump["tier"].as_str().unwrap(),
				dump["state"].as_str().unwrap(),
				dump["can_request"].as_bool().unwrap(),
			)
		})
		.collect()
}

/// Until it is replaced, an earlier worker takes no month and lets requests expire.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
#[expect(
	clippy::too_many_lines,
	reason = "one database goes through the leases and permissions in order"
)]
async fn a_request_needs_a_worker_with_a_current_lease() -> anyhow::Result<()> {
	use Requested::{Pending, Queued, Unavailable};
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
		assert_eq!(
			database.request_spansh("week").await?,
			Unavailable,
			"{name}"
		);
	}
	run_sql(&mut db, WORKER).await?;
	run_sql(
		&mut db,
		"UPDATE edda_galaxy.maintenance_lease SET expires_at=now()-interval '1 second'",
	)
	.await?;
	assert_eq!(database.request_spansh("day").await?, Unavailable);
	let feed = database.feed(Feed::Progress).await?;
	assert_eq!(feed["spansh_worker_ready"], false);
	assert_eq!(
		states(&feed),
		[
			("month", "ready", false),
			("week", "ready", false),
			("day", "ready", false)
		]
	);
	run_sql(
		&mut db,
		"UPDATE edda_galaxy.maintenance_lease SET expires_at=now()+interval '1 minute'",
	)
	.await?;
	let feed = database.feed(Feed::Progress).await?;
	assert_eq!(feed["spansh_worker_ready"], true);
	assert_eq!(
		states(&feed),
		[
			("month", "ready", false),
			("week", "ready", true),
			("day", "ready", true)
		]
	);
	// A reader with access to every status field still cannot enqueue a request.
	run_sql(
		&mut db,
		"CREATE ROLE sync_dashboard LOGIN;
		GRANT USAGE ON SCHEMA edda_galaxy TO sync_dashboard;
		GRANT SELECT ON edda_galaxy.import_progress, edda_galaxy.maintenance_status,
			edda_galaxy.spansh_request TO sync_dashboard;
		GRANT SELECT (holder, expires_at) ON edda_galaxy.maintenance_lease TO sync_dashboard;",
	)
	.await?;
	let reader_pool =
		sqlx::PgPool::connect_with(cluster_database.options().username("sync_dashboard")).await?;
	let reader = DashboardDatabase::from(reader_pool.clone());
	let feed = reader.feed(Feed::Progress).await?;
	assert!(feed.get("maintenance").is_some());
	assert!(feed.get("spansh_dumps").is_none());
	assert_eq!(reader.request_spansh("day").await?, Unavailable);
	run_sql(
		&mut db,
		"GRANT UPDATE (requested_at) ON edda_galaxy.spansh_request TO sync_dashboard",
	)
	.await?;
	assert_eq!(
		reader.feed(Feed::Progress).await?["spansh_worker_ready"],
		true
	);
	assert_eq!(reader.request_spansh("day").await?, Queued);
	run_sql(
		&mut db,
		"REVOKE UPDATE (requested_at) ON edda_galaxy.spansh_request FROM sync_dashboard",
	)
	.await?;
	assert_eq!(reader.request_spansh("week").await?, Unavailable);
	assert!(
		reader
			.feed(Feed::Progress)
			.await?
			.get("spansh_dumps")
			.is_none()
	);
	edd_galaxy::grant_dashboard(&mut db, "sync_dashboard").await?;
	let feed = reader.feed(Feed::Progress).await?;
	assert!(feed.get("spansh_dumps").is_some());
	for feed in [Feed::Coverage, Feed::Tiles, Feed::WriteTiming] {
		reader.feed(feed).await?;
	}
	reader.storage().await?;
	reader_pool.close().await;
	assert_eq!(database.request_spansh("day").await?, Pending);
	assert_eq!(database.request_spansh("week").await?, Queued);
	assert_eq!(database.request_spansh("month").await?, Unavailable);
	run_sql(
		&mut db,
		"UPDATE edda_galaxy.spansh_request SET started_at=clock_timestamp(), outcome='running' WHERE tier='day';
		UPDATE edda_galaxy.maintenance_status SET phase='polling', next_poll=NULL",
	)
	.await?;
	for (sql, day, week) in [
		("SELECT", "running", "queued"),
		(
			"UPDATE edda_galaxy.maintenance_lease SET expires_at=now()-interval '1 second';
			UPDATE edda_galaxy.spansh_request SET requested_at=now()-interval '16 minutes' WHERE tier='week'",
			"interrupted",
			"expired",
		),
	] {
		run_sql(&mut db, sql).await?;
		let feed = database.feed(Feed::Progress).await?;
		assert_eq!(
			states(&feed),
			[
				("month", "ready", false),
				("week", week, false),
				("day", day, false)
			]
		);
	}
	pool.close().await;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
#[expect(
	clippy::too_many_lines,
	reason = "one queue goes through its states in order"
)]
async fn every_dump_is_requested_and_reported_by_itself() -> anyhow::Result<()> {
	use Requested::{Pending, Queued, Unavailable};
	let mut pg = edd_test_support::IsolatedPostgres::start().await?;
	let cluster_database = pg.create_database().await?;
	let mut db = cluster_database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	run_sql(&mut db, WORKER).await?;
	run_sql(
		&mut db,
		"CREATE ROLE sync_dashboard LOGIN;
		-- It is busy with its own check, and still takes requests in their turn.
		UPDATE edda_galaxy.maintenance_status SET phase='importing', tier='week', next_poll=NULL,
			chain_state = chain_state || '{\"queues_requests\":true,\"scope_hash\":\"scope\",\"dumps\":{
				\"day\":{\"artifact\":\"day-1\",\"imported\":true,\"imported_at\":null},
				\"week\":{\"artifact\":\"week-1\",\"imported\":false,\"imported_at\":null}}}';
		INSERT INTO edda_galaxy.import_progress (root, scope_hash, observed_at, source, ordinal, selected,
			outside, deferred, complete, source_position, source_total) VALUES
			('/root', 'scope', '2026-12-20T03:00:00Z', 'day-1', 9, 9, 0, 0, false, 90, 100),
			('/root', 'scope', '2026-12-20T03:04:00Z', 'day-1', 10, 10, 0, 0, true, 100, 100),
			('/root', 'other', '2026-12-19T03:04:00Z', 'day-1', 10, 10, 0, 0, true, 100, 100),
			('/root', 'scope', now(), 'week-1', 5, 5, 0, 0, false, 40, 100)",
	)
	.await?;
	edd_galaxy::grant_dashboard(&mut db, "sync_dashboard").await?;
	let pool =
		sqlx::PgPool::connect_with(cluster_database.options().username("sync_dashboard")).await?;
	let database = DashboardDatabase::from(pool.clone());
	let feed = database.feed(Feed::Progress).await?;
	assert_eq!(
		states(&feed),
		[
			("month", "ready", true),
			("week", "ready", true),
			("day", "ready", true)
		]
	);
	let dumps = &feed["spansh_dumps"];
	assert_eq!(
		dumps[0]["latest"],
		Value::Null,
		"nothing is known of it yet"
	);
	assert_eq!(dumps[0]["progress"], Value::Null);
	assert_eq!(dumps[1]["progress"]["phase"], "importing");
	assert_eq!(dumps[1]["progress"]["source_position"], 40);
	assert_eq!(dumps[1]["progress"]["source_total"], 100);
	assert_eq!(dumps[1]["latest"]["imported_at"], Value::Null);
	// Its import is older than the field, so the samples give the time.
	let imported_at = dumps[2]["latest"]["imported_at"].as_str().unwrap();
	assert_eq!(
		imported_at.parse::<chrono::DateTime<chrono::Utc>>()?,
		"2026-12-20T03:04:00Z".parse::<chrono::DateTime<chrono::Utc>>()?
	);

	// Null until the worker, or an earlier one, has said how much arrived.
	for (status, received) in [("{}", Value::Null), (r#"{"bytes_received":30}"#, json!(30))] {
		sqlx::query(
			"UPDATE edda_galaxy.maintenance_status SET phase = 'downloading', bytes = 100,
				chain_state = chain_state || $1::jsonb",
		)
		.bind(status)
		.execute(&mut db)
		.await?;
		let feed = database.feed(Feed::Progress).await?;
		assert_eq!(
			feed["spansh_dumps"][1]["progress"],
			json!({"phase":"downloading","bytes_received":received,"bytes_total":100})
		);
		assert_eq!(feed["spansh_dumps"][2]["progress"], Value::Null);
	}

	for tier in ["month", "week", "day"] {
		assert_eq!(database.request_spansh(tier).await?, Queued, "{tier}");
		assert_eq!(database.request_spansh(tier).await?, Pending, "{tier}");
	}
	assert_eq!(database.request_spansh("full").await?, Unavailable);
	run_sql(
		&mut db,
		"UPDATE edda_galaxy.spansh_request SET requested_at = now() - interval '9 hours';
		UPDATE edda_galaxy.spansh_request SET started_at = now(), outcome = 'running', attempts = 1
			WHERE tier = 'month';
		UPDATE edda_galaxy.spansh_request SET started_at = now(), outcome = 'failed',
			finished_at = now(), reason = 'gap' WHERE tier = 'day';
		UPDATE edda_galaxy.maintenance_status SET phase = 'polling', tier = 'week'",
	)
	.await?;
	let feed = database.feed(Feed::Progress).await?;
	assert_eq!(
		states(&feed),
		[
			("month", "running", false),
			("week", "queued", false),
			("day", "failed", true)
		]
	);
	let dumps = &feed["spansh_dumps"];
	assert_eq!(dumps[0]["progress"], json!({"phase":"checking"}));
	assert_eq!(dumps[1]["progress"], Value::Null);
	assert_eq!(dumps[2]["reason"], "gap");
	assert!(dumps[2]["finished_at"].is_string());

	// The worker dies. The next one goes on with the queue, but not forever.
	for (attempts, month) in [(1, "queued"), (3, "interrupted")] {
		sqlx::query("UPDATE edda_galaxy.spansh_request SET attempts = $1 WHERE tier = 'month'")
			.bind(attempts)
			.execute(&mut db)
			.await?;
		run_sql(
			&mut db,
			"UPDATE edda_galaxy.maintenance_lease \
			SET expires_at=now()-interval '1 second'",
		)
		.await?;
		let feed = database.feed(Feed::Progress).await?;
		assert_eq!(
			states(&feed),
			[
				("month", month, false),
				("week", "queued", false),
				("day", "failed", false)
			]
		);
		assert_eq!(feed["spansh_worker_ready"], false);
	}
	pool.close().await;
	pg.stop().await?;
	Ok(())
}

/// The answer says no more than that, and the service finds only one of two requests.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
#[expect(
	clippy::too_many_lines,
	reason = "Each step of this scenario needs the state that the steps before it left"
)]
async fn map_tiles_are_requested_once_and_only_with_the_grant() -> anyhow::Result<()> {
	use Requested::{Pending, Queued, Unavailable};
	const BUILD: TileCommand = TileCommand::Build { check: Bodies };
	let mut pg = edd_test_support::IsolatedPostgres::start().await?;
	let cluster_database = pg.create_database().await?;
	let mut db = cluster_database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	run_sql(
		&mut db,
		r#"CREATE ROLE sync_dashboard LOGIN;
		GRANT USAGE ON SCHEMA edda_galaxy TO sync_dashboard;
		INSERT INTO edda_galaxy.explorer_generation (generation, started_at, completed_at, format, status, manifest)
		SELECT generation, now(), now(), format, status, manifest::jsonb FROM (VALUES
			(3, 1, 'ready', '{"systems":"5","tiles":{"aggregate":1,"leaf":1},"payload_bytes":"9"}'),
			(4, 3, 'ready', '{"systems":"7","tiles":{"aggregate":1,"leaf":2},"payload_bytes":"10",
				"unscanned":"2","unscanned_check":"bodies","without_coordinates":1}'),
			(5, 3, 'ready', '{"systems":"8","withdrawn":true}'),
			(2, 1, 'ready', '{"systems":"4"}'),
			(6, 3, 'building', '{}')) AS made (generation, format, status, manifest)"#,
	)
	.await?;
	let pool =
		sqlx::PgPool::connect_with(cluster_database.options().username("sync_dashboard")).await?;
	let database = DashboardDatabase::from(pool.clone());
	assert_eq!(
		database.feed(Feed::Tiles).await?["status"],
		"permission_required"
	);
	assert_eq!(database.ask_for_tiles(BUILD).await?, Unavailable);
	assert_eq!(database.schedule_tiles(Some(7)).await?, Unavailable);
	edd_galaxy::grant_dashboard(&mut db, "sync_dashboard").await?;

	let feed = database.feed(Feed::Tiles).await?;
	assert_eq!(feed["status"], "available");
	assert_eq!(feed["job"]["worker_ready"], false);
	assert_eq!(feed["job"]["is_waiting"], false);
	let states: Vec<_> = feed["maps"]
		.as_array()
		.unwrap()
		.iter()
		.map(|map| {
			(
				map["generation"].as_str().unwrap(),
				map["state"].as_str().unwrap(),
			)
		})
		.collect();
	assert_eq!(
		states,
		[
			("5", "withdrawn"),
			("4", "live"),
			("3", "kept"),
			("2", "old")
		]
	);
	assert_eq!(
		feed["maps"][1]["numbers"],
		json!({"systems":7,"tiles":3,"payload_bytes":10,"left_out":1,"unscanned":2})
	);
	assert_eq!(feed["maps"][2]["numbers"]["unscanned"], Value::Null);

	// Nobody would take it. The choice about automatic builds can wait for the service.
	assert_eq!(database.ask_for_tiles(BUILD).await?, Unavailable);
	assert_eq!(database.schedule_tiles(Some(7)).await?, Queued);
	run_sql(&mut db, WORKER).await?;
	run_sql(
		&mut db,
		"UPDATE edda_galaxy.tile_job \
		SET status = jsonb_build_object('holder', gen_random_uuid())",
	)
	.await?;
	assert_eq!(database.ask_for_tiles(BUILD).await?, Unavailable);
	run_sql(
		&mut db,
		"UPDATE edda_galaxy.tile_job SET status = jsonb_build_object('holder', holder)
		FROM edda_galaxy.maintenance_lease",
	)
	.await?;

	// Two administrators at once.
	let (one, other) = tokio::join!(
		database.ask_for_tiles(BUILD),
		database.ask_for_tiles(TileCommand::RollBack { generation: 4 })
	);
	let mut both = [one?, other?];
	both.sort_by_key(|requested| *requested == Pending);
	assert_eq!(both, [Queued, Pending]);
	let feed = database.feed(Feed::Tiles).await?;
	assert_eq!(feed["job"]["is_waiting"], true);
	assert_eq!(feed["job"]["worker_ready"], true);
	assert_eq!(feed["job"]["every_days"], 7);
	// Whatever waits can be withdrawn.
	assert_eq!(database.ask_for_tiles(TileCommand::Stop).await?, Queued);
	let answered = "UPDATE edda_galaxy.tile_job SET answered_at = commanded_at + interval '1 hour'";
	run_sql(&mut db, answered).await?;
	// Also if the clock was set back since the last answer.
	let publish = TileCommand::Publish { generation: 6 };
	assert_eq!(database.ask_for_tiles(publish).await?, Queued);
	let waits: (String, i64, bool) = sqlx::query_as(
		"SELECT command, generation, commanded_at > answered_at FROM edda_galaxy.tile_job",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(waits, ("publish".into(), 6, true));
	assert_eq!(database.schedule_tiles(None).await?, Queued);
	pool.close().await;
	pg.stop().await?;
	Ok(())
}
