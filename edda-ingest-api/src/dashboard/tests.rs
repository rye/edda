use super::*;
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use std::{
	fs,
	sync::{Arc, Mutex},
};
use tower::ServiceExt;

pub(crate) struct Fixture(pub(crate) PathBuf);
impl Fixture {
	pub(crate) fn new() -> Self {
		let root =
			std::env::temp_dir().join(format!("edda-inspector-test-{}", uuid::Uuid::new_v4()));
		fs::create_dir_all(root.join("queue")).unwrap();
		Self(root)
	}
	pub(super) fn write(&self, name: &str, value: &Value) {
		fs::write(self.0.join(name), serde_json::to_vec(value).unwrap()).unwrap();
	}
	fn event(&self, sequence: u64) {
		self.write(&format!("queue/{sequence:020}.json"), &json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1", "message":{"event":"Docked", "StationName":"<script>fixture</script>", "SystemAddress":18_446_744_073_709_551_615_u64}}));
	}
}
impl Drop for Fixture {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

#[test]
fn live_cursor_bounds_missing_records_and_backward_reset() {
	let fixture = Fixture::new();
	fixture.write("ack.json", &json!(100));
	for n in 1..=100 {
		fixture.event(n);
	}
	fixture.write(
		"worker-state.json",
		&json!({"processed_through":100,"last_outcome":{"classification":"deferred"}}),
	);
	let initial = read_batch(&fixture.0, None).unwrap();
	assert_eq!(initial["events"], json!([]));
	assert_eq!(initial["next_after"], "100");
	let batch = read_batch(&fixture.0, Some(0)).unwrap();
	assert_eq!(batch["events"].as_array().unwrap().len(), 100);
	assert_eq!(batch["skipped"], 0);
	assert!(batch["events"][0]["outcome"].is_null());
	assert_eq!(batch["events"][99]["outcome"]["classification"], "deferred");
	assert_eq!(
		batch["events"][0]["envelope"]["message"]["SystemAddress"].as_u64(),
		Some(u64::MAX)
	);
	assert!(batch["events"][0]["replay"].is_null());
	fs::remove_file(fixture.0.join("queue/00000000000000000100.json")).unwrap();
	let missing = read_batch(&fixture.0, Some(99)).unwrap();
	assert_eq!(missing["skipped"], 1);
	assert_eq!(missing["next_after"], "100");
	let reset = read_batch(&fixture.0, Some(200)).unwrap();
	assert_eq!(reset["reset"], true);
	assert_eq!(reset["events"], json!([]));
	assert_eq!(
		read_batch(&fixture.0, Some(100)).unwrap()["events"],
		json!([])
	);
}

#[test]
fn oversized_and_malformed_files_are_explicitly_skipped() {
	let fixture = Fixture::new();
	fixture.write("ack.json", &json!(3));
	fixture.write(
		"queue/00000000000000000001.json",
		&json!({"message":"x".repeat(300_000)}),
	);
	fs::write(
		fixture.0.join("queue/00000000000000000002.json"),
		b"bad json",
	)
	.unwrap();
	fixture.event(3);
	let batch = read_batch(&fixture.0, Some(0)).unwrap();
	assert_eq!(batch["skipped"], 2);
	assert_eq!(batch["events"].as_array().unwrap().len(), 1);
	assert_eq!(batch["events"][0]["sequence"], "3");
	assert_eq!(batch["next_after"], "3");
}

#[test]
fn event_budget_charges_whitespace_and_invalid_input() {
	let fixture = Fixture::new();
	let path = fixture.0.join("sample.json");
	fs::write(&path, b"  {}  ").unwrap();
	let mut budget = 10;
	assert_eq!(read_event(&path, &mut budget).unwrap(), Some(json!({})));
	assert_eq!(budget, 4);
	fs::write(&path, b"bad!").unwrap();
	assert!(read_event(&path, &mut budget).is_err());
	assert_eq!(budget, 0);
	fs::write(&path, b"{}").unwrap();
	assert!(read_event(&path, &mut budget).unwrap().is_none());
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn inspector_auth_assets_and_unconfigured_state() {
	let fixture = Fixture::new();
	let store = crate::Store::open(fixture.0.join("private"), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: crate::Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			Some("synthetic-interest-audience-token"),
			false,
		)
		.unwrap(),
		commander_id: edda_domain::CommanderId::new("fixture").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: edda_events::Hub::new(0),
		shutdown,
	};
	let unconfigured = router(app.clone(), None, None);
	for token in [
		None,
		Some("synthetic-collector-audience-token"),
		Some("synthetic-interest-audience-token"),
	] {
		let mut request = Request::get("/v1/inspector/eddn?after=bad");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		let response = unconfigured
			.clone()
			.oneshot(request.body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	}
	for (path, expected) in [
		("/v1/inspector/eddn", StatusCode::OK),
		("/v1/inspector/eddn?after=bad", StatusCode::BAD_REQUEST),
		("/v1/inspector/eddn?radius_ly=NaN", StatusCode::BAD_REQUEST),
		("/v1/inspector/eddn?radius_ly=0", StatusCode::BAD_REQUEST),
		("/v1/inspector/eddn?scope=invalid", StatusCode::BAD_REQUEST),
		(
			"/v1/inspector/eddn?after=0&path=secret",
			StatusCode::BAD_REQUEST,
		),
	] {
		let response = unconfigured
			.clone()
			.oneshot(
				Request::get(path)
					.header("authorization", "Bearer synthetic-reader-audience-token")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), expected);
		if expected == StatusCode::OK {
			let value: Value =
				serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
					.unwrap();
			assert_eq!(value["status"], "not_configured");
		}
	}
	for path in [
		"/dashboard",
		"/dashboard/",
		"/dashboard/app.js",
		"/dashboard/style.css",
	] {
		let response = unconfigured
			.clone()
			.oneshot(Request::get(path).body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		assert!(
			response.headers()[header::CONTENT_SECURITY_POLICY]
				.to_str()
				.unwrap()
				.contains("frame-ancestors 'none'")
		);
	}
	fixture.write("ack.json", &json!(1));
	fixture.event(1);
	let configured = router(app.clone(), Some(fixture.0.clone()), None);
	let response = configured
		.clone()
		.oneshot(
			Request::get("/v1/inspector/eddn?after=0&scope=all")
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::empty())
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	let value: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
			.unwrap();
	assert_eq!(value["events"][0]["source"], "eddn");
	fixture.write(
		"queue/00000000000000000001.json",
		&json!({"message":{"event":"Scan","StarPos":[10,0,0]}}),
	);
	for (center, expected_events, expected_status) in [
		(None, 0, "center_unavailable"),
		(Some([0., 0., 0.]), 1, "available"),
		(Some([100., 0., 0.]), 0, "available"),
	] {
		app.store.lock().unwrap().projection.confirmed_location =
			center.map(|star_pos_ly| edda_commander::Location {
				system_name: Some("Current".into()),
				system_address: None,
				star_pos_ly,
				observed_at: None,
				received_at_unix: 1,
				sequence: 1,
			});
		let response = configured
			.clone()
			.oneshot(
				Request::get("/v1/inspector/eddn?after=0")
					.header("authorization", "Bearer synthetic-reader-audience-token")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		let value: Value =
			serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
				.unwrap();
		assert_eq!(value["status"], expected_status);
		assert_eq!(value["events"].as_array().unwrap().len(), expected_events);
		if center.is_some() {
			assert_eq!(value["skipped"], 0);
			assert_eq!(value["filter"]["radius_ly"], 50.0);
		}
	}
}

#[test]
fn catchup_reads_every_sequence_without_tail_skips() {
	let fixture = Fixture::new();
	fixture.write("ack.json", &json!(350));
	for n in 1..=350 {
		fixture.event(n);
	}
	let mut after = 0;
	let mut seen = vec![];
	loop {
		let page = read_batch(&fixture.0, Some(after)).unwrap();
		assert_eq!(page["skipped"], 0);
		assert!(page["scanned"].as_u64().unwrap() <= 128);
		seen.extend(
			page["events"]
				.as_array()
				.unwrap()
				.iter()
				.map(|e| e["sequence"].as_str().unwrap().parse::<u64>().unwrap()),
		);
		after = page["next_after"].as_str().unwrap().parse().unwrap();
		if page["has_more"] == false {
			break;
		}
	}
	assert_eq!(seen, (1..=350).collect::<Vec<_>>());
	assert_eq!(after, 350);
}

#[test]
fn byte_budget_defers_records_to_next_page() {
	let fixture = Fixture::new();
	fixture.write("ack.json", &json!(8));
	for n in 1..=8 {
		fixture.write(
			&format!("queue/{n:020}.json"),
			&json!({"message":{"event":"Scan","padding":"x".repeat(220_000)}}),
		);
	}
	let first = read_batch(&fixture.0, Some(0)).unwrap();
	assert_eq!(first["events"].as_array().unwrap().len(), 4);
	assert_eq!(first["next_after"], "4");
	assert_eq!(first["has_more"], true);
	assert_eq!(first["skipped"], 0);
	let second = read_batch(&fixture.0, Some(4)).unwrap();
	assert_eq!(second["events"].as_array().unwrap().len(), 4);
	assert_eq!(second["has_more"], false);
	assert_eq!(second["skipped"], 0);
}

fn positioned(position: &Value) -> Value {
	json!({"payload":{"StarPos":position}})
}
#[test]
fn nearby_is_a_sphere_that_follows_the_center_and_excludes_unknowns() {
	let events = vec![
		positioned(&json!([30, 40, 0])),
		positioned(&json!([50.001, 0, 0])),
		positioned(&json!([40, 40, 0])),
		positioned(&json!([0, 0])),
		json!({"payload":{}}),
	];
	let (mut outside, mut unknown) = (0, 0);
	let nearby = filter_nearby(
		events.clone(),
		[0., 0., 0.],
		50.,
		&std::collections::HashMap::default(),
		&mut outside,
		&mut unknown,
	);
	assert_eq!(nearby.len(), 1);
	assert_eq!(nearby[0]["distance_ly"], 50.0);
	assert_eq!((outside, unknown), (2, 2));
	let nearby = filter_nearby(
		events,
		[100., 0., 0.],
		50.,
		&std::collections::HashMap::default(),
		&mut 0,
		&mut 0,
	);
	assert_eq!(nearby.len(), 1);
	assert!(nearby[0]["distance_ly"].as_f64().unwrap() < 50.);
	let resolved = [(0, [1., 2., 3.])].into();
	assert_eq!(
		filter_nearby(
			vec![json!({"payload":{}})],
			[0., 0., 0.],
			50.,
			&resolved,
			&mut 0,
			&mut 0
		)[0]["position_basis"],
		"exact_galaxy_system"
	);
}

#[test]
fn lookup_keys_preserve_world_identity_and_refuse_bad_explicit_coordinates() {
	let event = |version: &str, payload: Value| json!({"envelope":{"header":{"gameversion":version}},"payload":payload});
	assert_eq!(
		lookup_key(&event(
			"4.2",
			json!({"systemName":"Near","SystemAddress":u64::MAX})
		)),
		Some(("live".into(), "Near".into(), Some(u64::MAX.to_string())))
	);
	assert_eq!(
		lookup_key(&event("CAPI-Legacy-1", json!({"StarSystem":"Near"})))
			.unwrap()
			.0,
		"legacy"
	);
	assert!(lookup_key(&event("unknown", json!({"StarSystem":"Near"}))).is_none());
	assert!(lookup_key(&event("4.2", json!({"StarSystem":"Near","StarPos":[0,0]}))).is_none());
	assert!(
		lookup_key(&event(
			"4.2",
			json!({"StarSystem":"Near","SystemAddress":"bad"})
		))
		.is_none()
	);
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL fixture; never starts a server or uses edda-dev"]
async fn nearby_resolves_exact_systems_with_restricted_reader() -> anyhow::Result<()> {
	let mut database = edda_test_support::TestDatabase::create().await?;
	let role = format!("{}_reader", database.name());
	database.register_role_cleanup(vec![role.clone()])?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(&format!("CREATE ROLE {role} LOGIN; REVOKE CREATE ON SCHEMA public FROM PUBLIC; REVOKE CREATE ON DATABASE {} FROM PUBLIC; GRANT CONNECT ON DATABASE {} TO {role};",database.name(),database.name())).execute(&mut db).await?;
	edda_galaxy::grant_reader(&mut db, &role).await?;
	for (id, name, x) in [(1, "Near", 3), (2, "Ambiguous", 4), (3, "Ambiguous", 5)] {
		edda_galaxy::ingest_spansh_system(
			&mut db,
			&json!({"id64":id,"name":name,"date":"2026-11-01T00:00:00Z","coords":{"x":x,"y":0,"z":0}}),
			"fixture",
		)
		.await?;
	}
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES('legacy','system','9',$1,$2)")
		.bind(json!({"name":"Far","coords":{"x":9,"y":0,"z":0}}))
		.bind(json!({"v":[],"x":{}}))
		.execute(&mut db)
		.await?;
	let pool = crate::galaxy::reader_pool(crate::galaxy::PoolConfig {
		database: Some(database.name()),
		user: Some(&role),
		..Default::default()
	})?
	.unwrap();
	let event = |name: &str, address: Value, version: &str| json!({"payload":{"systemName":name,"SystemAddress":address},"envelope":{"header":{"gameversion":version}}});
	let events = vec![
		event("Near", Value::Null, "4.2"),
		event("Ambiguous", Value::Null, "4.2"),
		event("Near", json!(2), "4.2"),
		event("Near", Value::Null, "3.8"),
		event("Near", Value::Null, "unknown"),
		event("Ambiguous", json!(2), "4.2"),
		event("Far", Value::Null, "3.8"),
		event("Far", json!(9), "3.8"),
		event("Far", Value::Null, "4.2"),
	];
	let resolved = resolve_positions(Some(&pool), &events).await;
	assert_eq!(resolved.status, "available");
	assert_eq!(resolved.positions.len(), 4);
	assert_eq!(resolved.positions[&0], [3., 0., 0.]);
	assert_eq!(resolved.positions[&5], [4., 0., 0.]);
	assert_eq!(resolved.positions[&6], [9., 0., 0.]);
	assert_eq!(resolved.positions[&7], [9., 0., 0.]);
	// Tiny tables favor sequential scans, so disable them: the plan then shows
	// whether the partial name index and the whole primary key are usable.
	// A generic plan is the harder case because it can't see the bound worlds.
	sqlx::raw_sql(&format!(
		"SET enable_seqscan=off; SET enable_bitmapscan=off; SET plan_cache_mode=force_generic_plan;
		PREPARE positions(text[],text[],text[]) AS {}",
		positions_sql("edda_galaxy.entity")
	))
	.execute(&mut db)
	.await?;
	let plan = sqlx::raw_sql(
		"EXPLAIN (COSTS OFF) EXECUTE positions(ARRAY['live'],ARRAY['Near'],ARRAY[NULL]::text[])",
	)
	.fetch_all(&mut db)
	.await?
	.iter()
	.map(|row| sqlx::Row::get::<String, _>(row, 0))
	.collect::<Vec<_>>()
	.join("\n");
	assert!(
		plan.contains("Index Scan using galaxy_system_name"),
		"{plan}"
	);
	assert!(plan.contains("AND (key = q.address)"), "{plan}");
	assert_eq!(
		resolve_positions(None, &events).await.status,
		"not_configured"
	);
	pool.close().await;
	Ok(())
}

#[tokio::test]
async fn trusted_dashboard_is_scoped_to_dashboard_routes_and_rejects_cross_origin() {
	let fixture = Fixture::new();
	let store = crate::Store::open(fixture.0.join("private"), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: crate::Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: edda_domain::CommanderId::new("fixture").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: edda_events::Hub::new(0),
		shutdown,
	};
	let dashboard = router_with_options(
		app.clone(),
		None,
		None,
		&Options {
			trusted_devices: true,
			..Default::default()
		},
	)
	.unwrap();
	let combined = crate::routes::router(app).merge(dashboard);
	for (path, code) in [
		("/dashboard/session", StatusCode::OK),
		("/v1/dashboard/events", StatusCode::OK),
		("/v1/dashboard/eddn", StatusCode::OK),
		("/v1/dashboard/database", StatusCode::OK),
		("/v1/inspector/eddn", StatusCode::UNAUTHORIZED),
		("/v1/commander/context", StatusCode::UNAUTHORIZED),
	] {
		let response = combined
			.clone()
			.oneshot(Request::get(path).body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status(), code, "{path}");
	}
	for (origin, site) in [
		("https://evil.example", "cross-site"),
		("http://other.local:8733", "same-site"),
		("null", "none"),
	] {
		let response = combined
			.clone()
			.oneshot(
				Request::get("/v1/dashboard/database")
					.header("host", "edda.local:8733")
					.header("origin", origin)
					.header("sec-fetch-site", site)
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::FORBIDDEN);
	}
	let response = combined
		.clone()
		.oneshot(
			Request::get("/v1/dashboard/database")
				.header("host", "edda.local:8733")
				.header("origin", "http://edda.local:8733")
				.header("sec-fetch-site", "same-origin")
				.body(Body::empty())
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	let response = combined
		.oneshot(
			Request::post("/v1/dashboard/maintenance")
				.header("content-type", "application/json")
				.body(Body::from(r#"{"action":"vacuum","table":"entity;drop"}"#))
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn dashboard_workspace_tabs_match_their_panels_and_hash_routes() {
	let html = include_str!("index.html");
	let app = include_str!("app.js");
	let galaxy = include_str!("galaxy.js");
	let mut position = 0;
	for view in [
		"events",
		"commander",
		"ingest",
		"backfill",
		"galaxy",
		"storage",
	] {
		let tab = format!(r#"id="view-{view}" aria-controls="{view}-view""#);
		position += html[position..].find(&tab).unwrap() + tab.len();
		assert!(html.contains(&format!(r#"id="{view}-view""#)));
	}
	assert!(app.contains("location.hash = view"));
	assert!(app.contains("location.hash.slice(1)"));
	assert!(app.contains(r#"addEventListener("hashchange", showWorkspace)"#));
	let (_, events) = html.split_once(r#"id="events-view""#).unwrap();
	let (events, ingest) = events.split_once(r#"id="ingest-view""#).unwrap();
	assert!(!events.contains(r#"value="eddn""#));
	for id in [
		"eddn-scope",
		"eddn-radius",
		"eddn-event-list",
		"eddn-write-timing",
	] {
		assert!(ingest.contains(&format!(r#"id="{id}""#)));
	}
	for (workspace, feed, target) in [
		("ingest", "write-timing", "eddn-write-timing"),
		("backfill", "imports", "galaxy-imports"),
		("galaxy", "coverage", "galaxy-coverage"),
	] {
		assert!(galaxy.contains(&format!(r#"{workspace}: [["{feed}", "{target}""#)));
		assert!(html.contains(&format!(r#"id="{target}""#)));
	}
}

#[tokio::test]
async fn capture_status_requires_the_reader_and_includes_the_last_error() {
	let fixture = Fixture::new();
	let store = crate::Store::open(fixture.0.join("private"), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: crate::Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: edda_domain::CommanderId::new("fixture").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: edda_events::Hub::new(0),
		shutdown,
	};
	let status = edda_eddn::CaptureStatus::default();
	status.retry_scheduled("synthetic capture failure".into(), chrono::Utc::now());
	let dashboard = router_with_options(
		app,
		None,
		None,
		&Options {
			capture_status: Some(status),
			..Default::default()
		},
	)
	.unwrap();
	let request = |token: Option<&str>| {
		let mut request = Request::get("/v1/dashboard/eddn/capture");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		request.body(Body::empty()).unwrap()
	};
	for token in [None, Some("synthetic-collector-audience-token")] {
		let response = dashboard.clone().oneshot(request(token)).await.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
	}
	let response = dashboard
		.oneshot(request(Some("synthetic-reader-audience-token")))
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(response.headers()["cache-control"], "no-store");
	let body: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
	assert_eq!(body["failed"], true);
	assert_eq!(body["last_error"], "synthetic capture failure");
	assert!(body["next_retry_at"].is_string());
}

fn reader_app(fixture: &Fixture) -> App {
	let store = crate::Store::open(fixture.0.join("private"), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: crate::Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: edda_domain::CommanderId::new("fixture").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: edda_events::Hub::new(0),
		shutdown,
	}
}

async fn read_eddn(router: &Router, query: &str) -> anyhow::Result<Value> {
	let response = router
		.clone()
		.oneshot(
			Request::get(format!("/v1/dashboard/eddn?{query}"))
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::empty())?,
		)
		.await?;
	assert_eq!(response.status(), StatusCode::OK);
	Ok(serde_json::from_slice(
		&to_bytes(response.into_body(), 4 * 1024 * 1024).await?,
	)?)
}

#[tokio::test]
#[ignore = "isolated PostgreSQL EDDN worker status fixture"]
#[expect(
	clippy::too_many_lines,
	reason = "one database carries the remote worker status through each source decision"
)]
async fn remote_worker_status_and_outcomes_come_from_the_database() -> anyhow::Result<()> {
	let pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let pool = sqlx::postgres::PgPoolOptions::new()
		.connect_with(database.options())
		.await?;
	let fixture = Fixture::new();
	let app = reader_app(&fixture);
	// The API host has no spool: only the database describes the worker.
	// Each router owns a status reader that reuses reads for a second, so a
	// fresh router observes each database change.
	let remote = || eddn_router(app.clone(), None, None, Some(pool.clone()));
	assert_eq!(
		read_eddn(&remote(), "scope=all").await?["status"],
		"migration_required"
	);
	edda_galaxy::migrate(&mut db).await?;
	assert_eq!(
		read_eddn(&remote(), "scope=all").await?["status"],
		"no_worker_status"
	);
	sqlx::raw_sql(
		r#"
		INSERT INTO edda_galaxy.eddn_worker_status
			(host, root, scope_hash, ack, captured_through, listener, started_at, updated_at)
		VALUES ('worker-host', '/worker/spool', 'scope', 300, 310,
			'{"channel_dropped_messages":2,"last_durable_at":"2026-01-01T00:00:00Z"}',
			now() - interval '1 hour', now() - interval '2 seconds');
		INSERT INTO edda_galaxy.eddn_recent_outcome
			(host, root, sequence, recorded_at, schema_ref, classification, system_name, report, excerpt)
		SELECT 'worker-host', '/worker/spool', n, now(), 'https://eddn.edcd.io/schemas/journal/1', 'applied',
			'Fixture ' || n, jsonb_build_object('sequence', n),
			jsonb_build_object('excerpt', true, 'header', jsonb_build_object('gameversion', '4.0.0.0'),
				'message', jsonb_build_object('event', 'FSDJump', 'timestamp', '2026-01-01T00:00:00Z',
					'StarSystem', 'Fixture ' || n,
					'StarPos', jsonb_build_array(CASE WHEN n % 2 = 0 THEN 0 ELSE 1000 END, 0, 0)))
		FROM generate_series(45, 300) n;
		"#,
	)
	.execute(&mut db)
	.await?;

	let remote = remote();
	let first = read_eddn(&remote, "scope=all").await?;
	assert_eq!(first["status"], "available");
	assert_eq!(first["source"], "database");
	assert_eq!(first["source_root"], "/worker/spool");
	assert_eq!(first["source_host"], "worker-host");
	let remote_id = first["source_id"].as_str().unwrap().to_owned();
	assert_eq!(first["source_changed"], false);
	assert_eq!(first["through"], "300");
	assert_eq!(first["pending"], "10");
	assert_eq!(first["liveness"], "live");
	assert!(first["sample_age_seconds"].as_f64().unwrap() < 60.0);
	assert_eq!(first["worker"]["listener"]["channel_dropped_messages"], 2);
	let events = first["events"].as_array().unwrap();
	assert_eq!(events.len(), 128);
	assert_eq!(events[0]["sequence"], "173");
	assert_eq!(events[127]["sequence"], "300");
	assert_eq!(events[0]["kind"], "FSDJump");
	assert_eq!(events[0]["outcome"]["sequence"], 173);
	assert_eq!(events[0]["payload"]["StarSystem"], "Fixture 173");
	assert_eq!(
		(first["has_more"].clone(), first["skipped"].clone()),
		(json!(false), json!(0))
	);
	assert_eq!(first["next_after"], "300");

	// A continuing cursor pages consecutively and reports pruned sequences.
	let page = read_eddn(&remote, "scope=all&after=10").await?;
	assert_eq!(page["events"][0]["sequence"], "45");
	assert_eq!(page["next_after"], "172");
	assert_eq!(page["has_more"], true);
	assert_eq!(page["skipped"], 34);
	assert_eq!(page["skip_reasons"]["not_retained"], 34);
	let reset = read_eddn(&remote, "scope=all&after=900").await?;
	assert_eq!(reset["reset"], true);

	// Nearby delivery filters the excerpt's StarPos.
	app.store.lock().unwrap().projection.confirmed_location = Some(edda_commander::Location {
		system_name: Some("Current".into()),
		system_address: None,
		star_pos_ly: [0., 0., 0.],
		observed_at: None,
		received_at_unix: 1,
		sequence: 1,
	});
	let nearby = read_eddn(&remote, "after=200").await?;
	assert_eq!(nearby["events"].as_array().unwrap().len(), 50);
	assert_eq!(nearby["filter"]["outside_radius"], 50);

	// The sample goes stale when updated_at stops advancing.
	sqlx::query(
		"UPDATE edda_galaxy.eddn_worker_status SET updated_at = now() - interval '5 minutes'",
	)
	.execute(&mut db)
	.await?;
	let stale = read_eddn(&remote, "scope=all").await?;
	assert_eq!(stale["liveness"], "live", "reads are reused for a second");
	tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
	let stale = read_eddn(&remote, "scope=all").await?;
	assert_eq!(stale["liveness"], "stale");
	assert!(stale["sample_age_seconds"].as_f64().unwrap() >= 299.0);

	// A live local spool wins over a stale database copy, and a cursor from
	// the database source is not applied to it.
	fixture.write("ack.json", &json!(1));
	fixture.event(1);
	let both = || {
		eddn_router(
			app.clone(),
			Some(fixture.0.clone()),
			None,
			Some(pool.clone()),
		)
	};
	let local = read_eddn(&both(), &format!("scope=all&after=250&source={remote_id}")).await?;
	assert_eq!(local["source"], "spool");
	assert_eq!(local["through"], "1");
	assert_eq!(local["source_changed"], true);
	assert_eq!(local["reset"], false);
	let local_id = local["source_id"].as_str().unwrap().to_owned();
	assert_ne!(local_id, remote_id);
	sqlx::query("UPDATE edda_galaxy.eddn_worker_status SET updated_at = now()")
		.execute(&mut db)
		.await?;
	// With both live, each client keeps the source it started on.
	let kept = read_eddn(&both(), &format!("scope=all&after=1&source={local_id}")).await?;
	assert_eq!(
		(kept["source"].clone(), kept["source_changed"].clone()),
		(json!("spool"), json!(false))
	);
	let kept = read_eddn(&both(), &format!("scope=all&after=300&source={remote_id}")).await?;
	assert_eq!(
		(kept["source"].clone(), kept["source_changed"].clone()),
		(json!("database"), json!(false))
	);
	assert_eq!(kept["next_after"], "300");
	assert_eq!(read_eddn(&both(), "scope=all").await?["source"], "spool");

	// A stale local spool gives way to a live remote worker, including one
	// on another host whose spool has the same path.
	let canonical = fixture
		.0
		.canonicalize()?
		.into_os_string()
		.into_string()
		.unwrap();
	let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
	fs::File::options()
		.write(true)
		.open(fixture.0.join("ack.json"))?
		.set_modified(old)?;
	assert_eq!(read_eddn(&both(), "scope=all").await?["source"], "database");
	sqlx::query("DELETE FROM edda_galaxy.eddn_recent_outcome")
		.execute(&mut db)
		.await?;
	sqlx::query("UPDATE edda_galaxy.eddn_worker_status SET root = $1")
		.bind(&canonical)
		.execute(&mut db)
		.await?;
	let same_path = read_eddn(&both(), "scope=all").await?;
	assert_eq!(same_path["source"], "database");
	assert_eq!(same_path["source_host"], "worker-host");

	// This host's own worker row keeps an idle local spool live. The spool
	// wins while its ACK is not behind that row, since it retains envelopes.
	let host = edda_galaxy_sync::eddn_status::worker_host();
	sqlx::query(
		"INSERT INTO edda_galaxy.eddn_worker_status
			(host, root, scope_hash, ack, captured_through, started_at, updated_at)
		VALUES ($1, $2, 'scope', 1, 1, now(), now() + interval '1 second')",
	)
	.bind(&host)
	.bind(&canonical)
	.execute(&mut db)
	.await?;
	let own = read_eddn(&both(), "scope=all").await?;
	assert_eq!(own["source"], "spool");
	assert_eq!(own["source_id"], local_id);
	sqlx::query(
		"UPDATE edda_galaxy.eddn_worker_status SET ack = 2, captured_through = 2 WHERE host = $1",
	)
	.bind(&host)
	.execute(&mut db)
	.await?;
	let ahead = read_eddn(&both(), "scope=all").await?;
	assert_eq!(ahead["source"], "database");
	assert_eq!(
		ahead["source_id"], local_id,
		"the same worker keeps its source id"
	);
	Ok(())
}

const SEARCHES: [(&str, &str, &str); 2] = [
	(
		"/v1/dashboard/search/commodities",
		r#"{"commodity":"gold","center":[0,0,0]}"#,
		r#"{"commodity":"gold"}"#,
	),
	(
		"/v1/dashboard/search/stations",
		r#"{"services":["Repair"],"center":[0,0,0]}"#,
		r#"{"services":["Repair"]}"#,
	),
];

async fn search(
	router: &Router,
	path: &str,
	headers: &[(&str, &str)],
	body: impl Into<Body>,
) -> (StatusCode, String) {
	let mut request = Request::post(path).header("host", "edda.local:8733");
	for (name, value) in headers {
		request = request.header(*name, *value);
	}
	let response = router
		.clone()
		.oneshot(request.body(body.into()).unwrap())
		.await
		.unwrap();
	assert_eq!(response.headers()["cache-control"], "no-store");
	let status = response.status();
	let body = to_bytes(response.into_body(), 4096).await.unwrap();
	(status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn dashboard_searches_use_the_dashboard_credential_and_refuse_other_origins() {
	let fixture = Fixture::new();
	let app = reader_app(&fixture);
	let token = [("authorization", "Bearer synthetic-reader-audience-token")];
	let token_mode = router(app.clone(), None, None);
	let trusted = router_with_options(
		app,
		None,
		None,
		&Options {
			trusted_devices: true,
			..Default::default()
		},
	)
	.unwrap();
	let same_origin = [
		("origin", "http://edda.local:8733"),
		("sec-fetch-site", "same-origin"),
	];
	for (path, centered, uncentered) in SEARCHES {
		for (router, headers) in [(&token_mode, &token[..]), (&trusted, &same_origin[..])] {
			// Without a galaxy database, a valid search stops after authorization.
			let (status, body) = search(router, path, headers, centered).await;
			assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
			assert!(body.contains("galaxy_unavailable"), "{body}");
			let (status, body) = search(router, path, headers, uncentered).await;
			assert_eq!(status, StatusCode::CONFLICT, "{path}");
			assert!(body.contains("center_unavailable"), "{body}");
			let (status, body) = search(router, path, headers, r#"{"limit":0}"#).await;
			assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
			assert!(body.contains("_query"), "{body}");
			let (status, _) = search(router, path, headers, vec![b' '; 4097]).await;
			assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path}");
		}
		for headers in [
			&[][..],
			&[("authorization", "Bearer synthetic-collector-audience-token")][..],
		] {
			let (status, _) = search(&token_mode, path, headers, centered).await;
			assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
		}
		// Trusted mode ignores a credential that the client still sends.
		for authorization in [token[0].1, "Bearer stale-synthetic-token", "malformed"] {
			let headers = [("authorization", authorization)];
			let (status, body) = search(&trusted, path, &headers, centered).await;
			assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
			assert!(body.contains("galaxy_unavailable"), "{body}");
		}
		for headers in [
			&[("origin", "https://evil.example")][..],
			&[("origin", "null")][..],
			&[("sec-fetch-site", "cross-site")][..],
		] {
			let (status, body) = search(&trusted, path, headers, centered).await;
			assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
			assert!(body.contains("dashboard_origin_refused"), "{body}");
		}
	}
}

#[tokio::test]
async fn dashboard_searches_share_two_request_slots() {
	let fixture = Fixture::new();
	let router = router(reader_app(&fixture), None, None);
	let token = [("authorization", "Bearer synthetic-reader-audience-token")];
	// An unfinished body keeps its request slot until the read deadline.
	let held = futures_util::future::join_all(SEARCHES.map(|(path, ..)| {
		let body = Body::from_stream(futures_util::stream::pending::<
			Result<Vec<u8>, std::io::Error>,
		>());
		search(&router, path, &token, body)
	}));
	tokio::pin!(held);
	assert!(futures_util::FutureExt::now_or_never(&mut held).is_none());
	for (path, centered, _) in SEARCHES {
		let (status, _) = search(&router, path, &token, centered).await;
		assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{path}");
	}
}
