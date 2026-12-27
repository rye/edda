use super::*;
use crate::App;
use crate::dashboard::{Options, router_with_options, tests::Fixture};
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const READER: &str = "Bearer synthetic-reader-audience-token";

fn test_app(fixture: &Fixture) -> App {
	let store = crate::Store::open(fixture.0.join("private"), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	App {
		store: Arc::new(std::sync::Mutex::new(store)).into(),
		read_slots: crate::store_reads::slots(),
		freshness: None,
		credentials: crate::Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			Some("synthetic-interest-audience-token"),
			false,
		)
		.unwrap(),
		commander_id: edd_domain::CommanderId::new("fixture").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: edd_events::Hub::new(0),
		shutdown,
	}
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "one route fixture compares reader, denied, and trusted dashboard access"
)]
async fn galaxy_routes_protect_reads_and_serve_the_static_script() -> anyhow::Result<()> {
	let fixture = Fixture::new();
	let app = test_app(&fixture);
	let reader = READER;
	let private = crate::dashboard::router(app.clone(), None, None);
	let trusted = router_with_options(
		app.clone(),
		None,
		None,
		&Options {
			trusted_devices: true,
			..Default::default()
		},
	)?;
	for path in [
		"/v1/dashboard/galaxy/imports",
		"/v1/dashboard/galaxy/density",
		"/v1/dashboard/galaxy/coverage",
		"/v1/dashboard/galaxy/tiles",
		"/v1/dashboard/galaxy/write-timing",
		"/v1/dashboard/galaxy/query-performance",
		"/v1/dashboard/galaxy/query-performance?hours=336&limit=50&rule=slow_statement&query_id=-9223372036854775808",
	] {
		for auth in [
			None,
			Some("Bearer synthetic-collector-audience-token"),
			Some("Bearer synthetic-interest-audience-token"),
			Some(reader),
		] {
			let mut request = Request::get(path);
			if let Some(auth) = auth {
				request = request.header(header::AUTHORIZATION, auth);
			}
			let response = private
				.clone()
				.oneshot(request.body(Body::empty())?)
				.await?;
			assert_eq!(
				response.status(),
				if auth == Some(reader) {
					StatusCode::OK
				} else {
					StatusCode::UNAUTHORIZED
				}
			);
		}
		let response = trusted
			.clone()
			.oneshot(Request::get(path).body(Body::empty())?)
			.await?;
		assert_eq!(response.status(), StatusCode::OK);
		let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
		assert_eq!(value["status"], "not_configured");
		let response = trusted
			.clone()
			.oneshot(
				Request::get(path)
					.header(header::HOST, "eddington.local")
					.header(header::ORIGIN, "http://other.local")
					.header("sec-fetch-site", "same-site")
					.body(Body::empty())?,
			)
			.await?;
		assert_eq!(response.status(), StatusCode::FORBIDDEN);
	}

	for query in [
		"hours=0",
		"hours=337",
		"limit=51",
		"rule=missing",
		"query_id=9223372036854775808",
		"query_id=",
		"unknown=1",
	] {
		let response = private
			.clone()
			.oneshot(
				Request::get(format!("/v1/dashboard/galaxy/query-performance?{query}"))
					.header(header::AUTHORIZATION, reader)
					.body(Body::empty())?,
			)
			.await?;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
	}

	let response = private
		.clone()
		.oneshot(
			Request::post("/v1/dashboard/galaxy/write-timing")
				.header(header::AUTHORIZATION, reader)
				.body(Body::empty())?,
		)
		.await?;
	assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);

	std::fs::create_dir(fixture.0.join("imports"))?;
	fixture.write(
		"imports/test.json",
		&json!({"ordinal":u64::MAX,"complete":true}),
	);
	let configured = crate::dashboard::router(app, Some(fixture.0.clone()), None);
	let response = configured
		.oneshot(
			Request::get("/v1/dashboard/galaxy/imports")
				.header(header::AUTHORIZATION, reader)
				.body(Body::empty())?,
		)
		.await?;
	assert_eq!(response.status(), StatusCode::OK);
	let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
	assert_eq!(value["local"]["imports"][0]["ordinal"], u64::MAX);

	let app_script = private
		.clone()
		.oneshot(Request::get("/dashboard/app.js").body(Body::empty())?)
		.await?;
	let galaxy_script = private
		.oneshot(Request::get("/dashboard/galaxy.js").body(Body::empty())?)
		.await?;
	assert_eq!(galaxy_script.status(), StatusCode::OK);
	for key in [
		header::CONTENT_TYPE,
		header::CACHE_CONTROL,
		header::CONTENT_SECURITY_POLICY,
		header::X_CONTENT_TYPE_OPTIONS,
		header::REFERRER_POLICY,
	] {
		assert_eq!(galaxy_script.headers()[&key], app_script.headers()[key]);
	}
	Ok(())
}

async fn read_feed(router: &Router, name: &str) -> anyhow::Result<Value> {
	let response = router
		.clone()
		.oneshot(
			Request::get(format!("/v1/dashboard/galaxy/{name}"))
				.header(header::AUTHORIZATION, READER)
				.body(Body::empty())?,
		)
		.await?;
	assert_eq!(response.status(), StatusCode::OK);
	Ok(serde_json::from_slice(
		&to_bytes(response.into_body(), 2 * 1024 * 1024).await?,
	)?)
}

#[test]
fn the_density_feed_has_the_map_and_nothing_about_the_installation() {
	let feed = json!({"status": "available", "sampled_at_unix": 5, "snapshots": {"store": {
		"observed_at": "2026-12-26T00:00:00Z", "complete": true, "ordinal": 4, "source": "tiles",
		"root": "/synthetic/root", "scope_hash": "scope", "resumed_gap_ordinals": 0,
		"data": {
			"schema": 3, "systems": 9, "galaxy_grid": {"cells_gzip": "synthetic"}, "landmarks": [],
			"spansh_coverage": {"chain": {}}, "evidence": {"sources": []}, "added_later": 1,
		},
	}}});
	let map = json!({"status": "available", "sampled_at_unix": 5, "snapshots": {"store": {
		"observed_at": "2026-12-26T00:00:00Z", "complete": true,
		"data": {"schema": 3, "systems": 9, "galaxy_grid": {"cells_gzip": "synthetic"}, "landmarks": []},
	}}});
	assert_eq!(map_of(feed), map);
	for without in [
		json!({"status":"not_configured"}),
		json!({"status":"available","snapshots":{}}),
	] {
		assert_eq!(map_of(without.clone()), without);
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL galaxy-sync fixture; uses the existing service only"]
async fn query_performance_lists_and_selects_stored_statements() -> anyhow::Result<()> {
	let database = edd_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	let pool = PgPoolOptions::new()
		.connect_with(database.options())
		.await?;
	let fixture = Fixture::new();
	let router = router(test_app(&fixture), None, Some(pool.into()));
	let missing = read_feed(&router, "query-performance?hours=1").await?;
	assert_eq!(missing["status"], "migration_required");
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(
		r"
		INSERT INTO edda_galaxy.query_statement (query_id, first_seen, last_seen, text)
		VALUES (-9007199254740993, now(), now(), 'SELECT ?'), (2, now(), now(), 'SELECT slow'), (3, now(), now(), 'SELECT stopped');
		INSERT INTO edda_galaxy.query_window (window_start, window_end, query_id, calls, total_ms, rows, shared_hit_blocks,
			shared_read_blocks, read_ms, temp_read_blocks, temp_written_blocks, wal_bytes, running_samples, lock_wait_samples, toplevel)
		SELECT now() - interval '5 minutes', now(), id, 1, ms, 0, 0, 0, 0, 0, 0, 0, 0, 0, true
		FROM (VALUES (-9007199254740993, 10), (2, 20)) AS v(id, ms);
		",
	)
	.execute(&mut db)
	.await?;
	let ids = |feed: &Value| -> Vec<String> {
		feed["report"]["statements"]
			.as_array()
			.unwrap()
			.iter()
			.map(|row| row["query_id"].as_str().unwrap().to_owned())
			.collect()
	};
	let all = read_feed(&router, "query-performance").await?;
	assert_eq!(all["status"], "available");
	assert_eq!(ids(&all), ["2", "-9007199254740993"]);
	// Other parameters must not be answered from the cached report.
	let top = read_feed(&router, "query-performance?limit=1").await?;
	assert_eq!(ids(&top), ["2"]);
	let one = read_feed(&router, "query-performance?query_id=-9007199254740993").await?;
	assert_eq!(ids(&one), ["-9007199254740993"]);
	// A statement that never completed has text but no totals.
	let stopped = read_feed(&router, "query-performance?query_id=3").await?;
	assert_eq!(ids(&stopped), ["3"]);
	assert_eq!(stopped["report"]["statements"][0]["text"], "SELECT stopped");
	assert_eq!(stopped["report"]["statements"][0]["mean_ms"], Value::Null);
	let unknown = read_feed(&router, "query-performance?query_id=4").await?;
	assert_eq!(ids(&unknown), [""; 0]);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL galaxy-sync fixture; uses the existing service only"]
async fn galaxy_progress_and_snapshots_use_published_rows() -> anyhow::Result<()> {
	let database = edd_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	let pool = PgPoolOptions::new()
		.connect_with(database.options())
		.await?;
	let pool = DashboardDatabase::from(pool);
	let fixture = Fixture::new();
	std::fs::create_dir(fixture.0.join("imports"))?;
	fixture.write("imports/file.json", &json!({"ordinal":9,"complete":false}));
	let app = test_app(&fixture);
	let new_router = || router(app.clone(), Some(fixture.0.clone()), Some(pool.clone()));

	let missing = new_router();
	let progress = read_feed(&missing, "imports").await?;
	assert_eq!(progress["status"], "migration_required");
	assert!(progress["database_bytes"].as_i64().unwrap() > 0);
	assert_eq!(progress["local"]["imports"][0]["ordinal"], 9);
	assert_eq!(
		read_feed(&missing, "coverage").await?["status"],
		"migration_required"
	);

	edd_galaxy::migrate(&mut db).await?;
	let empty = new_router();
	let progress = read_feed(&empty, "imports").await?;
	assert_eq!(progress["status"], "available");
	assert_eq!(progress["imports"], json!([]));
	assert_eq!(progress["local"]["imports"][0]["ordinal"], 9);
	let coverage = read_feed(&empty, "coverage").await?;
	assert_eq!(coverage["status"], "available");
	assert_eq!(coverage["snapshots"], json!({}));

	sqlx::raw_sql(
		r#"
		INSERT INTO edda_galaxy.import_progress(
			root, scope_hash, source, observed_at, ordinal, selected, outside, deferred, complete,
			skipped_future_patches, source_position, source_total, database_volume_free_bytes,
			database_volume_total_bytes, database_bytes
		)
		SELECT 'root', 'scope', 'dump', now() - interval '800 minutes' + n * interval '1 minute',
			n * 10, n * 3, n * 6, n, false, 2, n * 100, 100000, 8000, 15000, n * 1000
		FROM generate_series(1, 700) AS n;
		INSERT INTO edda_galaxy.import_progress(root,scope_hash,source,observed_at,ordinal,selected,outside,deferred,complete)
		VALUES
			('root','scope','expired',now()-interval '8 days',1,0,1,0,true),
			('other','scope','dump',now()-interval '2 minutes',5,0,5,0,true),
			('root','scope','without denominator',now()-interval '3 minutes',1,0,1,0,false),
			('root','scope','without denominator',now()-interval '2 minutes',2,0,2,0,false);
		INSERT INTO edda_galaxy.coverage_snapshot(kind,root,scope_hash,source,ordinal,observed_at,complete,data)
		VALUES
			('import','root','scope','dump',500,now()-interval '3 hours',false,'{"schema":1}'),
			('import','root','scope','dump',7000,now()-interval '2 hours',false,'{"schema":1,"resumed_gap_ordinals":99,"people":"18446744073709551616"}'),
			('store',NULL,NULL,NULL,NULL,now()-interval '1 hour',true,'{"schema":1,"evidence":{"sources":[],"eddn_days":[]}}');
		"#,
	)
	.execute(&mut db)
	.await?;
	// An existing route cache keeps its original observation until refresh.
	assert_eq!(read_feed(&empty, "imports").await?["imports"], json!([]));

	let available = new_router();
	let progress = read_feed(&available, "imports").await?;
	assert!(progress["sampled_at_unix"].is_u64());
	assert!(progress["local"].is_null());
	let imports = progress["imports"].as_array().unwrap();
	assert_eq!(imports.len(), 3);
	let dump = imports
		.iter()
		.find(|row| row["root"] == "root" && row["source"] == "dump")
		.unwrap();
	let history = dump["history"].as_array().unwrap();
	assert_eq!(history.len(), 500);
	assert_eq!(history.last().unwrap()[2], 7000);
	assert!(
		history
			.windows(2)
			.all(|rows| rows[0][2].as_i64() < rows[1][2].as_i64())
	);
	assert_eq!(dump["latest"]["ordinal"], 7000);
	assert_eq!(dump["latest"]["selected"], 2100);
	assert_eq!(dump["latest"]["source_position"], 70000);
	assert_eq!(dump["latest"]["database_bytes"], 700_000);
	assert_eq!(dump["latest"]["database_volume_free_bytes"], 8000);
	assert!((dump["latest"]["items_per_second"].as_f64().unwrap() - 1.0 / 6.0).abs() < 0.000_001);
	assert_eq!(dump["latest"]["eta_seconds"].as_f64(), Some(18000.0));
	let other = imports.iter().find(|row| row["root"] == "other").unwrap();
	assert_eq!(other["latest"]["complete"], true);
	assert!(other["latest"]["items_per_second"].is_null());
	let no_total = imports
		.iter()
		.find(|row| row["source"] == "without denominator")
		.unwrap();
	assert!(no_total["latest"]["items_per_second"].is_number());
	assert!(no_total["latest"]["eta_seconds"].is_null());
	let coverage = read_feed(&available, "coverage").await?;
	assert_eq!(coverage["snapshots"]["import"]["ordinal"], 7000);
	assert_eq!(coverage["snapshots"]["import"]["resumed_gap_ordinals"], 99);
	assert_eq!(
		coverage["snapshots"]["import"]["data"]["people"],
		"18446744073709551616"
	);
	assert_eq!(coverage["snapshots"]["store"]["complete"], true);
	assert_eq!(coverage["snapshots"]["store"]["resumed_gap_ordinals"], 0);
	assert!(coverage["snapshots"]["store"]["data"]["evidence"].is_object());
	Ok(())
}

const WRITE_TIMINGS: &str = r"
		WITH finish AS (SELECT date_trunc('minute', now()) AS at),
		windows AS (
			SELECT at - n * interval '1 minute' AS window_end, 'worker-a' AS process,
				'eddn' AS source_kind, 'entity_upsert' AS phase, CASE WHEN n = 0 THEN 89 ELSE 90 END AS count, 60 AS rows,
				CASE WHEN n = 0 THEN 89 ELSE 90 END AS total, 1 AS maximum, 0 AS errors, 2 AS bucket
			FROM finish, generate_series(0, 1439) n
			UNION ALL
			SELECT at, 'worker-b', 'eddn', 'entity_upsert', 8, 80, 800, 100, 0, 8 FROM finish
			UNION ALL
			SELECT at, 'worker-c', 'eddn', 'entity_upsert', 3, 40, 15000, 5000, 2, 14 FROM finish
			UNION ALL
			SELECT at - interval '2 days', 'import-a', 'import', 'chunk_write', 1, 60, 7, 7, 0, 4 FROM finish
			UNION ALL
			SELECT at - interval '5 minutes', 'before', 'import', 'baseline_chunk', 1, 60, 7, 7, 0, 4 FROM finish
			UNION ALL
			SELECT at, process, 'import', phase, 1, 60, 7, 7, 0, 4 FROM finish,
				(VALUES ('before', 'baseline_chunk'), ('after', 'record_chunk')) v(process, phase)
			UNION ALL
			SELECT at, process, 'import', 'slow_write', 1, 60, maximum, maximum, 0, bucket FROM finish,
				(VALUES ('fast', 3, 3), ('slow', 5000000000, 32)) v(process, maximum, bucket)
			UNION ALL
			SELECT at - interval '8 days', 'expired', 'import', 'expired', 1, 1, 0, 0, 0, 1 FROM finish
			UNION ALL
			SELECT at + interval '1 minute', 'future', 'import', 'future', 1, 1, 0, 0, 0, 1 FROM finish
		)
		INSERT INTO edda_galaxy.write_timing
		SELECT window_end - interval '1 minute', window_end, process, '/fixture', source_kind, phase,
			count, rows, total, maximum, maximum, maximum, errors,
			ARRAY(SELECT CASE WHEN n = bucket THEN count::bigint ELSE 0 END FROM generate_series(1, 32) n)
		FROM windows
		";

#[tokio::test]
#[ignore = "disposable PostgreSQL write timing fixture; uses the existing service only"]
async fn write_timing_postgres_feed_aggregates_processes_and_bounds_trends() -> anyhow::Result<()> {
	let database = edd_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	let pool = PgPoolOptions::new()
		.connect_with(database.options())
		.await?;
	let fixture = Fixture::new();
	let app = test_app(&fixture);
	let new_router = || router(app.clone(), None, Some(pool.clone().into()));

	let missing = read_feed(&new_router(), "write-timing").await?;
	assert_eq!(missing["status"], "migration_required");
	edd_galaxy::migrate(&mut db).await?;
	let empty = new_router();
	assert_eq!(
		read_feed(&empty, "write-timing").await?["phases"],
		json!([])
	);

	sqlx::raw_sql(WRITE_TIMINGS).execute(&mut db).await?;
	assert_eq!(
		read_feed(&empty, "write-timing").await?["phases"],
		json!([])
	);
	let payload = read_feed(&new_router(), "write-timing").await?;
	assert_eq!(payload["status"], "available");
	assert!(payload["sampled_at_unix"].is_u64());
	let phases = payload["phases"].as_array().unwrap();
	assert_eq!(phases.len(), 4);
	let entity = &phases[0];
	assert_eq!(entity["source_kind"], "eddn");
	assert_eq!(entity["phase"], "entity_upsert");
	let latest = &entity["latest"];
	assert_eq!(latest["p50_micros"], 1);
	// 89 at 1 µs, eight in the bucket ending at 127 µs and three
	// in the bucket ending at 8191 µs (clamped to 5000 µs).
	assert_eq!(latest["p90_micros"], 127);
	assert_eq!(latest["p95_micros"], 127);
	assert_eq!(latest["p99_micros"], 5000);
	assert_eq!(latest["max_micros"], 5000);
	assert_eq!(latest["operations_per_second"], 100.0 / 60.0);
	assert_eq!(latest["rows_per_second"], 3.0);
	assert_eq!(latest["errors"], "2");
	assert_eq!(latest["minutes"], 1);
	let trend = entity["trend"].as_array().unwrap();
	assert_eq!(trend.len(), 288);
	assert!(trend.windows(2).all(|pair| {
		pair[1]["window_end"].as_u64().unwrap() - pair[0]["window_end"].as_u64().unwrap() == 300
	}));
	let last_point = trend.last().unwrap();
	assert_eq!(last_point["window_end"], latest["window_end"]);
	assert_eq!(last_point["minutes"], 5);
	// Four additional minutes add 360 observations to the first bucket.
	assert_eq!(last_point["p90_micros"], 1);
	assert_eq!(last_point["p95_micros"], 1);
	assert_eq!(last_point["p99_micros"], 127);
	for point in std::iter::once(latest).chain(trend) {
		let ordered = [
			"p50_micros",
			"p90_micros",
			"p95_micros",
			"p99_micros",
			"max_micros",
		]
		.map(|key| point[key].as_u64().unwrap());
		assert!(ordered.windows(2).all(|pair| pair[0] <= pair[1]));
	}
	assert_eq!(last_point["max_micros"], 5000);
	assert_eq!(last_point["rows_per_second"], 1.4);
	assert_eq!(phases[1]["source_kind"], "import");
	assert_eq!(phases[1]["latest"]["rows_per_second"], 1.0);
	assert_eq!(phases[1]["trend"], json!([]));
	// Earlier and current phase names form one series.
	assert_eq!(phases[2]["phase"], "record_chunk");
	assert_eq!(phases[2]["latest"]["rows_per_second"], 2.0);
	assert_eq!(phases[2]["trend"].as_array().unwrap().len(), 2);
	// Only the third and the last bucket are filled. The last one has no upper
	// bound of its own, so the longest time stands for it.
	assert_eq!(phases[3]["phase"], "slow_write");
	assert_eq!(phases[3]["latest"]["p50_micros"], 3);
	assert_eq!(phases[3]["latest"]["p90_micros"], 5_000_000_000_u64);
	assert_eq!(phases[3]["latest"]["p99_micros"], 5_000_000_000_u64);
	Ok(())
}

/// Classification by source; imports outside the chain's scope are keyed `scope/source`.
fn classifications(value: &Value) -> std::collections::BTreeMap<String, String> {
	value["imports"]
		.as_array()
		.unwrap()
		.iter()
		.map(|row| {
			let source = row["source"].as_str().unwrap();
			let key = match row["scope_hash"].as_str().unwrap() {
				"scope" => source.to_owned(),
				scope => format!("{scope}/{source}"),
			};
			(key, row["classification"].as_str().unwrap().to_owned())
		})
		.collect()
}

#[tokio::test]
#[ignore = "isolated PostgreSQL import classification fixture"]
async fn galaxy_imports_classify_sources_from_maintenance_status() -> anyhow::Result<()> {
	let pg = edd_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let pool = PgPoolOptions::new()
		.connect_with(database.options())
		.await?;
	let fixture = Fixture::new();
	let app = test_app(&fixture);
	let new_router = || router(app.clone(), None, Some(pool.clone().into()));
	sqlx::raw_sql(
		r"
		INSERT INTO edda_galaxy.import_progress
			(root, scope_hash, source, observed_at, ordinal, selected, outside, deferred, complete)
		VALUES
			('root', 'scope', 'complete-month', now() - interval '2 days', 10, 1, 0, 0, false),
			('root', 'scope', 'complete-month', now() - interval '1 day', 20, 2, 0, 0, true),
			('root', 'scope', 'abandoned-month', now() - interval '1 day', 5, 1, 0, 0, false),
			('root', 'scope', 'covered-day', now() - interval '1 day', 5, 1, 0, 0, false),
			('root', 'scope', 'importing-day', now() - interval '1 hour', 5, 1, 0, 0, false),
			('root', 'scope', 'recent-full', now() - interval '1 minute', 5, 1, 0, 0, false),
			('root', 'scope', 'slow-full', now() - interval '20 minutes', 5, 1, 0, 0, false),
			('root', 'scope', 'stopped-full', now() - interval '1 day', 5, 1, 0, 0, false),
			('root', 'other', 'abandoned-month', now() - interval '1 day', 5, 1, 0, 0, false),
			('root', 'other', 'importing-day', now() - interval '1 hour', 5, 1, 0, 0, false);
		",
	)
	.execute(&mut db)
	.await?;
	// Without a status row, only completion and recency classify imports.
	let progress = read_feed(&new_router(), "imports").await?;
	assert!(progress.get("maintenance").is_none());
	let bare = classifications(&progress);
	assert_eq!(bare["complete-month"], "complete");
	assert_eq!(bare["recent-full"], "active");
	assert_eq!(bare["slow-full"], "active");
	assert_eq!(bare["abandoned-month"], "stopped");
	let month = progress["imports"]
		.as_array()
		.unwrap()
		.iter()
		.find(|row| row["source"] == "complete-month")
		.unwrap();
	assert!(
		month["first_observed_at"].as_str().unwrap()
			< month["latest"]["observed_at"].as_str().unwrap()
	);

	sqlx::raw_sql(
		r#"
		INSERT INTO edda_galaxy.maintenance_status (phase, tier, etag, ordinal, chain_state)
		VALUES ('importing', 'day', '"current"', 18446744073709551, jsonb_build_object(
			'scope_hash', 'scope',
			'chain', jsonb_build_object('covered_until', now() - interval '12 hours'),
			'generations', jsonb_build_array(
				jsonb_build_object('artifact', 'covered-day', 'kind', 'day', 'etag', '"old"',
					'complete', false, 'nominal_cutoff', now() - interval '2 days'),
				jsonb_build_object('artifact', 'importing-day', 'kind', 'day', 'etag', '"current"',
					'complete', false, 'nominal_cutoff', now()),
				jsonb_build_object('artifact', 'stopped-full', 'kind', 'full', 'etag', '"full"',
					'complete', false, 'nominal_cutoff', now() - interval '3 days')),
			'superseded_bootstraps', jsonb_build_array('abandoned-month')));
		"#,
	)
	.execute(&mut db)
	.await?;
	let progress = read_feed(&new_router(), "imports").await?;
	assert_eq!(progress["maintenance"]["phase"], "importing");
	assert_eq!(
		progress["maintenance"]["ordinal"],
		18_446_744_073_709_551_i64
	);
	assert!(progress["maintenance"].get("singleton").is_none());
	let classified = classifications(&progress);
	for (source, expected) in [
		("complete-month", "complete"),
		("abandoned-month", "superseded"),
		("covered-day", "superseded"),
		("importing-day", "active"),
		("recent-full", "active"),
		("slow-full", "active"),
		("stopped-full", "stopped"),
		// The same artifacts imported under another scope ignore the chain.
		("other/abandoned-month", "stopped"),
		("other/importing-day", "stopped"),
	] {
		assert_eq!(classified[source], expected, "{source}");
	}
	Ok(())
}
