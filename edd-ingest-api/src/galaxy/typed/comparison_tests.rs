//! Incomplete searches that run again, in a galaxy with slow places.
use super::*;
use crate::{
	database::COMPARISON,
	galaxy::test_routes::{call, json_body, measured_routes},
	search_metrics::{Comparisons, Limits, SearchMetrics},
	tests::{Temp, query_test_app, typed_galaxy},
};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::sync::watch;

const LOGIN: &str = "compared_reader";
/// What a search of somebody may take here.
const FIRST: Duration = Duration::from_secs(1);
const LIMITS: Limits = Limits {
	one_in: 1,
	time: Duration::from_secs(8),
	most_per_hour: 60,
	most_total: 1000,
	quiet: Duration::from_millis(200),
	most_wait: Duration::from_secs(60),
};

/// Above the systems, and in no report.
const HEIGHT: f64 = 7.125;

/// Systems whose name takes longer to read than a first search may take.
const SLOW: [u64; 3] = [2, 4, 5];
/// Systems whose name nobody waits for.
const ENDLESS: [u64; 1] = [7];

/// A galaxy with four places far from each other. In each, what is 40 light-years away
/// is slow, and what is 5 light-years away is not.
fn systems() -> Vec<Value> {
	let at = "2026-01-02T00:00:00Z";
	let market = |id: u64, price: i32| {
		json!([{"name": format!("Secret Port {id}"), "id": 100 + id, "updateTime": at,
			"type": "Coriolis Starport", "distanceToArrival": 10.0, "primaryEconomy": "Industrial",
			"government": "Democracy", "controllingFaction": "Secret Pilots", "services": ["Dock", "Market"],
			"landingPads": {"small": 1, "medium": 1, "large": 1},
			"market": {"updateTime": at, "commodities": [{"symbol": "Gold", "name": "Gold", "commodityId": 1,
				"category": "Metals", "buyPrice": 0, "sellPrice": price, "supply": 0, "demand": 500}]}}])
	};
	[
		(1, 5.0, json!([])),
		(2, 40.0, json!([])),
		(3, 1005.0, market(3, 100)),
		(4, 1040.0, market(4, 900)),
		(5, 2040.0, json!([])),
		(6, 3005.0, json!([])),
		(7, 3040.0, json!([])),
	]
	.map(|(id, x, stations)| {
		json!({"id64": id, "name": format!("Secret {id}"), "date": at, "population": id,
			"coords": {"x": x, "y": 0, "z": 0}, "stations": stations})
	})
	.to_vec()
}

struct Fixture {
	server: IsolatedPostgres,
	database: IsolatedDatabase,
	/// What other searches read with.
	pool: PgPool,
	foreground: GalaxyReader,
	stop: watch::Sender<bool>,
}

impl Fixture {
	async fn new() -> anyhow::Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {LOGIN} LOGIN")))
			.execute(&mut db)
			.await?;
		typed_galaxy(&mut db, database.connect().await?, LOGIN, &systems()).await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"CREATE OR REPLACE FUNCTION galaxy.system_name(address bigint, region smallint, name text)
			RETURNS text LANGUAGE plpgsql VOLATILE AS $$ BEGIN
				IF address = ANY(ARRAY{SLOW:?}) THEN PERFORM pg_sleep(2); END IF;
				IF address = ANY(ARRAY{ENDLESS:?}) THEN PERFORM pg_sleep(600); END IF;
				RETURN name;
			END $$"
		)))
		.execute(&mut db)
		.await?;
		let options = database.options().username(LOGIN);
		let pool = PgPoolOptions::new()
			.max_connections(5)
			.connect_with(options.options([("default_transaction_read_only", "on")]))
			.await?;
		Ok(Self {
			server,
			database,
			foreground: GalaxyReader::from(pool.clone()),
			pool,
			stop: watch::channel(false).0,
		})
	}

	fn compare(&self, limits: Limits) -> SearchMetrics {
		let options = self.database.options().username(LOGIN);
		let reader = GalaxyReader::unaudited_for_comparisons(options);
		let metrics = SearchMetrics::new();
		let comparisons = Comparisons::start(
			limits,
			vec![self.foreground.clone()],
			reader,
			metrics.clone(),
			self.stop.subscribe(),
		);
		metrics.with_comparisons(comparisons)
	}

	/// Somebody searches around a place, and may do so for this long.
	async fn ask(
		&self,
		metrics: &SearchMetrics,
		x: f64,
		kind: SearchKind,
		more: Value,
		time: Duration,
	) {
		let mut query = json!({"center": [x, HEIGHT, 0.0], "radius_ly": 60, "limit": 5});
		query
			.as_object_mut()
			.unwrap()
			.extend(more.as_object().unwrap().clone());
		let body = Bytes::from(query.to_string());
		let request = metrics.start(Origin::Foreground, kind, &body).unwrap();
		let search = repeat(&self.foreground, kind, &body, [x, HEIGHT, 0.0], time);
		let status = request.meter().scope(search).await;
		assert_eq!(status, StatusCode::OK);
		metrics.sample(&request, &body, status);
		request.finish(&mut status.into_response());
	}

	/// Waits until so many comparisons ended, and answers the whole report.
	async fn ended(metrics: &SearchMetrics, count: u64) -> Value {
		for _ in 0..600 {
			let report = metrics.report(24, 50);
			let ended = report["comparisons"]["ended"].as_object().unwrap();
			let ended: u64 = ended.values().filter_map(Value::as_u64).sum();
			assert!(ended <= count, "{report}");
			if ended == count {
				return report;
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		panic!(
			"{count} comparisons never ended: {}",
			metrics.report(24, 50)
		);
	}

	async fn close(mut self) -> anyhow::Result<()> {
		self.pool.close().await;
		self.server.stop().await
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn more_time_keeps_replaces_or_finds_a_winner_or_is_not_enough() -> anyhow::Result<()> {
	let fixture = Fixture::new().await?;
	let metrics = fixture.compare(LIMITS);
	let gold = json!({"filter": {"commodity": "gold", "side": "sell"}});
	for (x, kind, more) in [
		(0.0, SearchKind::Systems, json!({})),
		(1000.0, SearchKind::Markets, gold),
		(2000.0, SearchKind::Systems, json!({})),
		(3000.0, SearchKind::Systems, json!({})),
	] {
		fixture.ask(&metrics, x, kind, more, FIRST).await;
	}
	let report = Fixture::ended(&metrics, 4).await;
	let foreground = &report["foreground"]["totals"];
	assert_eq!(foreground["requests"], 4);
	assert_eq!(foreground["outcomes"]["partial_with_rows"], 3);
	assert_eq!(foreground["outcomes"]["partial_without_rows"], 1);

	let found = &report["comparisons"];
	assert_eq!(found["sampling"]["taken"], 4, "{found}");
	assert_eq!(found["ended"]["completed"], 3, "{found}");
	assert_eq!(found["ended"]["cut_off_again"], 1);
	let completed = &found["completed"];
	assert_eq!(
		completed["best_result"],
		json!({"still_nothing": 0, "same": 1, "same_with_other_details": 0, "appeared": 1, "replaced": 1})
	);
	assert_eq!(completed["is_lower_bound"], false);
	assert_eq!(completed["listed_results"]["new"]["total"], 3);
	assert_eq!(completed["listed_results"]["gone"]["total"], 0);
	assert_eq!(completed["all_matches"]["counted"], 3);
	assert_eq!(
		completed["all_matches"]["missing_from_the_first"]["total"],
		3
	);
	assert_eq!(completed["searched_radius_share"]["again"], 1.0);
	assert!(
		completed["searched_radius_share"]["first"]
			.as_f64()
			.unwrap()
			< 0.9
	);
	let cost = |part: &str| {
		let mean = &completed["cost"][part]["time_ms"]["mean"];
		mean.as_f64().unwrap()
	};
	let (first, again) = (cost("first"), cost("again_from_the_start"));
	assert!(first >= 900.0 && again >= 2000.0, "{completed}");
	assert!((again - first - cost("beyond_the_first")).abs() < 1.0);

	// It found the same as the first search did, which proves nothing about the rest.
	let again = &found["cut_off_again"];
	assert_eq!(again["is_lower_bound"], true);
	assert_eq!(again["best_result"]["same"], 1);
	assert_eq!(again["all_matches"]["counted"], 0);
	assert_eq!(again["not_farther"], 1);
	assert_eq!(found["groups"].as_array().unwrap().len(), 2);

	// They count as work in the background, and are never taken again.
	let background = &report["background"]["totals"];
	assert_eq!(background["completion"]["denominator"], 4);
	assert_eq!(background["completion"]["complete"], 3);
	assert_eq!(found["sampling"]["incomplete"], 4);
	let text = report.to_string().to_lowercase();
	for value in ["secret", "gold", "7.125", "3005"] {
		assert!(!text.contains(value), "{value} is in the report");
	}
	fixture.close().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn too_many_searches_are_left_out_and_counted() -> anyhow::Result<()> {
	let fixture = Fixture::new().await?;
	let sampling =
		|metrics: &SearchMetrics| metrics.report(24, 50)["comparisons"]["sampling"].clone();
	let ask = async |metrics: &SearchMetrics, more: Value| {
		// Without any time every search is incomplete.
		fixture
			.ask(metrics, 0.0, SearchKind::Stations, more, Duration::ZERO)
			.await;
	};
	// Somebody searches all the time, so nothing can be compared.
	let busy = fixture.pool.acquire().await?;
	let short = Limits {
		most_wait: Duration::from_secs(2),
		..LIMITS
	};
	let metrics = fixture.compare(short);
	for request in [
		json!({}),
		json!({"center": [0, 0, 0], "filter": {"hide_completed": true}}),
	] {
		let private = metrics
			.start(
				Origin::Foreground,
				SearchKind::Bodies,
				request.to_string().as_bytes(),
			)
			.unwrap();
		assert!(
			!private.meter().keeps_outline(),
			"private results are never summarized"
		);
	}
	for _ in 0..8 {
		ask(&metrics, json!({})).await;
	}
	ask(
		&metrics,
		json!({"filter": {"max_broker_evidence_age_hours": 5}}),
	)
	.await;
	let counts = sampling(&metrics);
	let taken = counts["taken"].as_u64().unwrap();
	assert!((4..=5).contains(&taken), "{counts}");
	assert_eq!(counts["queue_full"], 8 - taken);
	assert_eq!(counts["private"], 1);
	let report = Fixture::ended(&metrics, taken).await;
	assert_eq!(report["comparisons"]["ended"]["expired"], taken);
	assert_eq!(
		report["background"]["totals"]["requests"], 0,
		"none of them ran"
	);
	drop(busy);

	for (limits, reason) in [
		(
			Limits {
				most_per_hour: 2,
				..LIMITS
			},
			"hour_full",
		),
		(
			Limits {
				most_total: 2,
				..LIMITS
			},
			"total_reached",
		),
	] {
		let metrics = fixture.compare(limits);
		for _ in 0..5 {
			ask(&metrics, json!({})).await;
		}
		let counts = sampling(&metrics);
		assert_eq!((&counts["taken"], &counts[reason]), (&json!(2), &json!(3)));
		let report = Fixture::ended(&metrics, 2).await;
		assert_eq!(report["comparisons"]["ended"]["completed"], 2, "{report}");
	}
	let rare = fixture.compare(Limits {
		one_in: u32::MAX,
		..LIMITS
	});
	ask(&rare, json!({})).await;
	assert_eq!(sampling(&rare)["not_drawn"], 1);
	fixture.close().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_comparison_gives_way_and_leaves_nothing_behind() -> anyhow::Result<()> {
	let fixture = Fixture::new().await?;
	let metrics = fixture.compare(Limits {
		time: Duration::from_secs(60),
		..LIMITS
	});
	let running = async || {
		let mut db = fixture.database.connect().await.unwrap();
		loop {
			let runs: bool = sqlx::query_scalar(
				"SELECT EXISTS (SELECT FROM pg_stat_activity WHERE application_name = $1 \
				AND wait_event = 'PgSleep')",
			)
			.bind(COMPARISON)
			.fetch_one(&mut db)
			.await
			.unwrap();
			if runs {
				break;
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	};
	// A search of somebody ends the comparison at once.
	fixture
		.ask(&metrics, 3000.0, SearchKind::Systems, json!({}), FIRST)
		.await;
	tokio::time::timeout(Duration::from_secs(20), running()).await?;
	let other = fixture.pool.acquire().await?;
	let report = Fixture::ended(&metrics, 1).await;
	assert_eq!(report["comparisons"]["ended"]["yielded"], 1);
	assert_eq!(
		report["background"]["totals"]["stops"],
		json!({"abandoned": 1})
	);
	fixture.database.wait_until_gone(COMPARISON).await?;

	// Facts that change before a search runs again make the answers incomparable.
	fixture
		.ask(&metrics, 0.0, SearchKind::Systems, json!({}), FIRST)
		.await;
	sqlx::raw_sql("UPDATE galaxy.system SET population = 77 WHERE address = 1")
		.execute(&mut fixture.database.connect().await?)
		.await?;
	drop(other);
	let report = Fixture::ended(&metrics, 2).await;
	assert_eq!(report["comparisons"]["ended"]["data_changed"], 1);
	assert_eq!(report["comparisons"]["completed"]["comparisons"], 0);

	// The API stops while one runs and another waits.
	fixture
		.ask(&metrics, 3000.0, SearchKind::Systems, json!({}), FIRST)
		.await;
	fixture
		.ask(
			&metrics,
			0.0,
			SearchKind::Systems,
			json!({}),
			Duration::ZERO,
		)
		.await;
	tokio::time::timeout(Duration::from_secs(20), running()).await?;
	fixture.stop.send_replace(true);
	let report = Fixture::ended(&metrics, 4).await;
	assert_eq!(report["comparisons"]["ended"]["canceled"], 2);
	fixture.database.wait_until_gone(COMPARISON).await?;
	fixture
		.ask(
			&metrics,
			0.0,
			SearchKind::Systems,
			json!({}),
			Duration::ZERO,
		)
		.await;
	let report = metrics.report(24, 50);
	assert_eq!(report["comparisons"]["status"], "stopped");
	assert_eq!(report["comparisons"]["sampling"]["queue_full"], 1);
	fixture.close().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn whoever_searches_gets_the_same_answer() -> anyhow::Result<()> {
	let fixture = Fixture::new().await?;
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let routes = |metrics: &SearchMetrics| {
		measured_routes(&app, Some(fixture.foreground.clone()), metrics.clone())
	};
	let (compared, plain) = (fixture.compare(LIMITS), SearchMetrics::new());
	let (with, without) = (routes(&compared), routes(&plain));
	let path = "/v1/galaxy/search/systems";
	let query = json!({"near_system": "Secret 6", "radius_ly": 60});
	let (one, other) = tokio::join!(call(&with, path, &query), call(&without, path, &query));
	assert_eq!(one.status(), StatusCode::OK);
	assert_eq!(one.headers(), other.headers());
	let (one, other) = (json_body(one).await, json_body(other).await);
	assert_eq!(one, other);
	assert_eq!(one["search_complete"], false);
	assert_eq!(one["rows"][0]["address"], "6");

	// The search runs again around the place that the name stood for.
	let report = Fixture::ended(&compared, 1).await;
	assert_eq!(report["comparisons"]["ended"]["cut_off_again"], 1);
	assert_eq!(
		report["comparisons"]["cut_off_again"]["best_result"]["same"],
		1
	);
	assert_eq!(report["foreground"]["totals"]["requests"], 1);
	let plain = plain.report(24, 50);
	assert_eq!(plain["comparisons"], json!({"status": "disabled"}));
	assert_eq!(plain["background"]["totals"]["requests"], 0);
	fixture.close().await
}
