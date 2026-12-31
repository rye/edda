//! Real searches, as the report counts them.
use super::*;
use crate::{
	accounts_tests::{ORIGIN, accounts, signed_in},
	dashboard,
	galaxy::test_routes::{READER, call, json_body, measured_routes, request},
	search_metrics::SearchMetrics,
	tests::{Temp, query_test_app, typed_galaxy},
};
use axum::{
	Router,
	body::Body,
	http::{Request, header},
};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use search::governor::{Limits, Outcome, Shadow};
use sqlx::{Connection as _, postgres::PgPoolOptions};
use tower::ServiceExt;

const API: &str = "/v1/galaxy/search";
const DASHBOARD: &str = "/v1/dashboard/search/galaxy";
const LOGIN: &str = "measured_reader";

async fn report(router: &Router) -> Value {
	let report = Request::get("/v1/dashboard/galaxy/search-requests")
		.header(header::AUTHORIZATION, format!("Bearer {READER}"))
		.body(Body::empty())
		.unwrap();
	json_body(router.clone().oneshot(report).await.unwrap()).await
}

fn groups(report: &Value) -> &[Value] {
	report["foreground"]["groups"].as_array().unwrap()
}

#[tokio::test]
async fn requests_that_find_no_place_are_reported_too() {
	let temp = Temp::new();
	let router = measured_routes(&query_test_app(&temp), None, SearchMetrics::new());
	let path = format!("{API}/systems");
	let stalled = || {
		let body = Body::from_stream(futures_util::stream::pending::<std::io::Result<Bytes>>());
		Box::pin(router.clone().oneshot(request(&path, READER, body)))
	};
	let mut held = [stalled(), stalled()];
	for request in &mut held {
		assert!(futures_util::poll!(request).is_pending());
	}
	let query = json!({"center": [0, 0, 0]});
	assert_eq!(
		call(&router, &path, &query).await.status(),
		StatusCode::TOO_MANY_REQUESTS
	);
	drop(held);
	// Without a reader the request is counted, and says so.
	call(&router, &path, &query).await;
	// Reads that are no search near a point are not counted.
	call(
		&router,
		&format!("{API}/terms"),
		&json!({"vocabulary": "x"}),
	)
	.await;
	call(&router, &format!("{API}/secrets"), &query).await;
	call(
		&router,
		&format!("{DASHBOARD}/names"),
		&json!({"prefix": "Sol"}),
	)
	.await;
	let report = report(&router).await;
	assert_eq!(report["samples"]["turned_away"], 1);
	assert_eq!(report["foreground"]["totals"]["requests"], 1);
	assert_eq!(
		report["foreground"]["totals"]["stops"],
		json!({"unavailable": 1})
	);
}

struct Fixture {
	database: IsolatedDatabase,
	app: App,
	metrics: SearchMetrics,
	_temp: Temp,
}

impl Fixture {
	async fn new(server: &IsolatedPostgres) -> anyhow::Result<Self> {
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {LOGIN} LOGIN")))
			.execute(&mut db)
			.await?;
		let at = "2026-01-02T00:00:00Z";
		let systems: Vec<_> = (1..=3)
			.map(|n| {
				json!({"id64": n, "name": format!("Secret {n}"), "date": at, "population": n,
					"coords": {"x": n, "y": 0, "z": 0}})
			})
			.collect();
		typed_galaxy(&mut db, database.connect().await?, LOGIN, &systems).await?;
		let temp = Temp::new();
		Ok(Self {
			app: query_test_app(&temp),
			database,
			metrics: SearchMetrics::new(),
			_temp: temp,
		})
	}

	/// Routes with a pool of their own. Every router adds to the same metrics.
	fn router(&self, pool: PgPoolOptions) -> (Router, sqlx::PgPool) {
		let options = self.database.options().username(LOGIN);
		let pool = pool.connect_lazy_with(options.options([
			("default_transaction_read_only", "on"),
			("statement_timeout", "0"),
			("lock_timeout", "0"),
		]));
		let reader = GalaxyReader::from(pool.clone());
		let router = measured_routes(&self.app, Some(reader), self.metrics.clone());
		(router, pool)
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_ending_is_counted_once() -> anyhow::Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let fixture = Fixture::new(&server).await?;
	let (router, pool) = fixture.router(PgPoolOptions::new().max_connections(5));
	let systems = format!("{API}/systems");
	// More decimals than a time in the report has, so that no time contains it.
	let place = [11.254_321, 0.5, 0.25];

	for (query, status) in [
		(json!({"center": place, "limit": 1}), 200),
		(json!({"center": place, "radius_ly": 40}), 200),
		(
			json!({"center": place, "filter": {"name_prefix": "secret"}}),
			200,
		),
		(json!({"near_system": "Hidden Place"}), 400),
	] {
		let response = call(&router, &systems, &query).await;
		assert_eq!(response.status(), status, "{query}");
	}
	let first = report(&router).await;
	assert_eq!(
		first["foreground"]["totals"]["stops"],
		json!({"enough_rows": 1, "radius_covered": 1, "whole_radius": 1, "refused": 1})
	);
	assert_eq!(first["foreground"]["totals"]["completion"]["rate"], 1.0);
	let named = groups(&first)
		.iter()
		.find(|group| group["stop"] == "whole_radius")
		.unwrap();
	assert_eq!(named["strategies"], json!(["names"]));
	assert_eq!(named["shape"]["radius_ly"], "whole galaxy");
	assert_eq!(named["cost"]["rows"]["total"], 3);
	assert_eq!(named["cost"]["shells"]["total"], 0);
	assert_eq!(named["cost"]["pool_wait_ms"]["samples"], 1);

	partial_searches_of_fast_statements(&fixture, &pool).await?;
	slow_requests(&fixture, &router).await?;
	other_failures(&fixture).await?;

	let last = report(&router).await;
	let totals = &last["foreground"]["totals"];
	assert_eq!(
		totals["stops"],
		json!({"enough_rows": 1, "radius_covered": 1, "whole_radius": 1, "budget_exhausted": 2,
			"statement_timeout": 1, "request_deadline": 1, "pool_timeout": 1, "refused": 1,
			"unexpected_error": 1, "abandoned": 1})
	);
	assert_eq!(totals["requests"], 11);
	assert_eq!(
		totals["completion"],
		json!({"complete": 3, "denominator": 10, "rate": 0.3})
	);
	assert_eq!(
		totals["outcomes"],
		json!({"complete": 3, "partial_with_rows": 0, "partial_without_rows": 3, "failed": 3,
			"abandoned": 1, "refused": 1})
	);
	assert_eq!(last["samples"]["dropped_since_start"], 0);
	assert_eq!(last["background"]["totals"]["requests"], 0);
	let text = last.to_string().to_lowercase();
	for value in ["secret", "hidden", "11.254321", "fixture"] {
		assert!(!text.contains(value), "{value} is in the report");
	}
	pool.close().await;
	server.stop().await
}

/// No statement is slow, and the answer is still not complete.
async fn partial_searches_of_fast_statements(
	fixture: &Fixture,
	pool: &sqlx::PgPool,
) -> anyhow::Result<()> {
	let near = Near::new([0.0; 3], 100.0, 20).unwrap();
	for filter in [
		json!({}),
		json!({"allegiances": ["synthetic"], "economies": []}),
	] {
		let body = json!({"center": [0, 0, 0], "filter": filter}).to_string();
		let mut db = pool.acquire().await?;
		let filter: SystemSearch = serde_json::from_value(filter)?;
		let request = fixture
			.metrics
			.start(Origin::Foreground, SearchKind::Systems, body.as_bytes())
			.unwrap();
		let search = async {
			// The time is up when the names in the filter have been looked up.
			let time = Duration::ZERO;
			match search::find_systems(&mut db, &filter, &near, time).await {
				Ok(found) => {
					assert!(!found.search_complete);
					measure::answered(&found, near.radius_ly());
					StatusCode::OK
				}
				Err(error) => failure(error).0,
			}
		};
		if filter.allegiances.is_empty() {
			let status = request.meter().scope(search).await;
			request.finish(&mut status.into_response());
		} else {
			// The name has to be one that the store knows, for a lookup to succeed.
			let mut owner = fixture.database.connect().await?;
			sqlx::raw_sql(
				"INSERT INTO galaxy.term (vocabulary, code, name, known) \
				VALUES ('allegiance', 32000, 'synthetic', false)",
			)
			.execute(&mut owner)
			.await?;
			let status = request.meter().scope(search).await;
			let work = request.meter().work();
			assert_eq!((work.statements, work.shells), (1, 0));
			assert!(work.statement_time < DEFAULT_TIME);
			request.finish(&mut status.into_response());
		}
	}
	Ok(())
}

/// Tables that somebody else holds make statements wait as long as they may.
async fn slow_requests(fixture: &Fixture, router: &Router) -> anyhow::Result<()> {
	let mut owner = fixture.database.connect().await?;
	let mut held = owner.begin().await?;
	sqlx::raw_sql("LOCK TABLE galaxy.system, galaxy.faction IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *held)
		.await?;
	let (systems, dashboard) = (format!("{API}/systems"), format!("{DASHBOARD}/systems"));
	let (walk, lookup) = (
		json!({"center": [0, 0, 0]}),
		json!({"center": [0, 0, 0], "filter": {"faction": "Hidden Pilots"}}),
	);
	let (partial, late, dropped) = tokio::join!(
		call(router, &systems, &walk),
		call(router, &systems, &lookup),
		tokio::time::timeout(
			Duration::from_millis(500),
			call(router, &dashboard, &lookup)
		)
	);
	dropped.unwrap_err();
	let status = partial.status();
	let partial = json_body(partial).await;
	assert_eq!(status, StatusCode::OK, "{partial}");
	assert_eq!(partial["search_complete"], false);
	assert_eq!(partial["rows"], json!([]));
	assert_eq!(late.status(), StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(
		json_body(late).await,
		json!({"error": "galaxy_query_timeout"})
	);
	held.rollback().await?;
	Ok(())
}

async fn other_failures(fixture: &Fixture) -> anyhow::Result<()> {
	let pool = PgPoolOptions::new()
		.max_connections(1)
		.acquire_timeout(Duration::from_millis(200));
	let (router, pool) = fixture.router(pool);
	let busy = pool.acquire().await?;
	let path = format!("{API}/systems");
	let query = json!({"center": [0, 0, 0]});
	let answer = json_body(call(&router, &path, &query).await).await;
	assert_eq!(answer, json!({"error": "galaxy_query_busy"}));
	drop(busy);

	let mut owner = fixture.database.connect().await?;
	sqlx::raw_sql("ALTER TABLE galaxy.system RENAME COLUMN population TO other")
		.execute(&mut owner)
		.await?;
	let answer = json_body(call(&router, &path, &query).await).await;
	assert_eq!(answer, json!({"error": "galaxy_query_unavailable"}));
	pool.close().await;
	Ok(())
}

/// Every shell costs far more than an account may spend, so nothing that is
/// observed would be let in, and no account is forgotten.
fn strict_shadow() -> Shadow {
	Shadow::new(Limits {
		account_capacity_ms: 1,
		global_capacity_ms: 2,
		account_refill_ms_per_second: 1,
		global_refill_ms_per_second: 1,
		cost_per_cell_ms: 60_000,
		account_concurrency: 1,
		global_concurrency: 1,
		accounts: 4,
		receipts: 64,
		pressure_after_pool_wait: Duration::from_secs(60),
	})
	.unwrap()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn only_searches_of_a_session_are_observed() -> anyhow::Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let fixture = Fixture::new(&server).await?;
	let (people, accounts) = accounts().await?;
	let user = signed_in(&people, "user@example.com", false).await?;
	let admin = signed_in(&people, "admin@example.com", true).await?;
	let (_, pool) = fixture.router(PgPoolOptions::new().max_connections(5));
	let shadow = strict_shadow();
	let dashboard = |metrics: SearchMetrics| {
		let options = dashboard::Options {
			accounts: Some(accounts.clone()),
			search_metrics: metrics,
			..Default::default()
		};
		let reader = Some(GalaxyReader::from(pool.clone()));
		dashboard::router_with_options(fixture.app.clone(), None, reader, &options)
	};
	let plain = dashboard(SearchMetrics::new())?;
	let observed = dashboard(SearchMetrics::new().with_shadow(shadow.clone()))?;
	let send = |router: &Router, cookie: &str, body: &Value| {
		let request = Request::post(format!("{DASHBOARD}/systems"))
			.header(header::HOST, "api.internal.test")
			.header(header::ORIGIN, ORIGIN)
			.header(header::COOKIE, cookie)
			.body(Body::from(body.to_string()))
			.unwrap();
		router.clone().oneshot(request)
	};

	let walk = json!({"center": [0, 0, 0], "radius_ly": 40});
	let without = send(&plain, &user, &walk).await?;
	assert_eq!(without.status(), StatusCode::OK);
	assert_eq!(shadow.report().operations, 0);
	let with = send(&observed, &user, &walk).await?;
	assert_eq!(with.status(), StatusCode::OK);
	let with = json_body(with).await;
	assert_eq!(with, json_body(without).await);
	assert_eq!(with["rows"].as_array().unwrap().len(), 3);
	assert_eq!(with["search_complete"], true);
	let first = shadow.report();
	assert!(first.operations >= 2, "{first:?}");
	assert_eq!(first.refused_by_shadow, first.operations);
	assert_eq!((first.active, first.tracked_accounts), (0, 1));
	for receipt in &first.recent {
		assert_eq!(receipt.outcome, Outcome::Complete);
		assert_eq!(receipt.execution, 1);
		assert!(receipt.pool_wait.is_some());
	}

	// Other searches, and the reader token of a tool, are nobody's account.
	let named = json!({"center": [0, 0, 0], "radius_ly": 40, "filter": {"name_prefix": "secret"}});
	let answer = send(&observed, &user, &named).await?;
	assert_eq!(answer.status(), StatusCode::OK);
	let metrics = SearchMetrics::new().with_shadow(shadow.clone());
	let reader = Some(GalaxyReader::from(pool.clone()));
	let tools = measured_routes(&fixture.app, reader, metrics);
	let answer = call(&tools, &format!("{API}/systems"), &walk).await;
	assert_eq!(answer.status(), StatusCode::OK);
	assert_eq!(shadow.report().operations, first.operations);

	// The next account is told apart from the first.
	let answer = send(&observed, &admin, &walk).await?;
	assert_eq!(answer.status(), StatusCode::OK);
	let second = shadow.report();
	assert_eq!(second.operations, 2 * first.operations);
	assert_eq!(second.tracked_accounts, 2);

	// Somebody leaves while a shell waits for a table.
	let mut owner = fixture.database.connect().await?;
	let mut held = owner.begin().await?;
	sqlx::raw_sql("LOCK TABLE galaxy.system IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *held)
		.await?;
	let started = async {
		while shadow.report().active == 0 {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	};
	tokio::select! {
		answer = send(&observed, &user, &walk) => panic!("{:?} without a table", answer?.status()),
		() = started => {}
	}
	held.rollback().await?;
	let last = shadow.report();
	assert_eq!((last.active, last.abandoned), (0, 1));
	let receipt = last.recent.back().unwrap();
	assert_eq!(receipt.outcome, Outcome::Abandoned);
	assert!(receipt.charged_ms >= receipt.measured_ms);
	assert!(u128::from(receipt.charged_ms) <= DEFAULT_TIME.as_millis());
	pool.close().await;
	server.stop().await
}
