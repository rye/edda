use super::*;
use crate::{
	App, dashboard,
	galaxy::{
		pool_with_options,
		test_routes::{READER, call, json_body, request, routes},
	},
	tests::{Temp, query_test_app, record_location},
};
use axum::{
	Router,
	body::{Body, Bytes},
	http::{Request, header},
};
use edda_galaxy_model::spansh;
use edda_galaxy_store::{Writer, create_tables, install};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use tower::ServiceExt;

const API: &str = "/v1/galaxy/search";
const DASHBOARD: &str = "/v1/dashboard/search/galaxy";

#[tokio::test]
async fn requests_are_authorized_and_checked_first() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	for path in [API, DASHBOARD] {
		let systems = format!("{path}/systems");
		let response = router
			.clone()
			.oneshot(request(&systems, "another-token-that-is-wrong", "{}"))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		let response = call(&router, &format!("{path}/secrets"), &json!({})).await;
		assert_eq!(response.status(), StatusCode::NOT_FOUND);
		for (invalid, hint) in [
			(json!({"colour": 1}), "center"),
			(json!({"filter": {"colour": 1}}), "min_population"),
			(json!({"center": [0, 0, 0], "near_system": "Sol"}), "either"),
		] {
			let response = call(&router, &systems, &invalid).await;
			assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid}");
			let value = json_body(response).await;
			assert_eq!(value["error"], "refused");
			assert!(value["detail"].as_str().unwrap().contains(hint), "{value}");
		}
		let query = json!({"center": [0, 0, 0]});
		let response = call(&router, &systems, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		let large = request(&systems, READER, vec![b' '; 4097]);
		let response = router.clone().oneshot(large).await.unwrap();
		assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

		// Two requests whose bodies never arrive occupy the route.
		let stalled = || {
			let body = Body::from_stream(futures_util::stream::pending::<std::io::Result<Bytes>>());
			Box::pin(router.clone().oneshot(request(&systems, READER, body)))
		};
		let mut held = [stalled(), stalled()];
		for request in &mut held {
			assert!(futures_util::poll!(request).is_pending());
		}
		assert_eq!(
			call(&router, &systems, &query).await.status(),
			StatusCode::TOO_MANY_REQUESTS
		);
	}
}

#[tokio::test]
async fn trusted_devices_search_only_from_the_dashboard_origin() {
	let temp = Temp::new();
	let options = dashboard::Options {
		trusted_devices: true,
		..Default::default()
	};
	let router =
		dashboard::router_with_options(query_test_app(&temp), None, None, &options).unwrap();
	for (origin, status) in [
		("https://evil.example", StatusCode::FORBIDDEN),
		("http://edda.local:8733", StatusCode::SERVICE_UNAVAILABLE),
	] {
		let request = Request::post(format!("{DASHBOARD}/bodies"))
			.header(header::HOST, "edda.local:8733")
			.header(header::ORIGIN, origin)
			.body(Body::from(r#"{"center": [0, 0, 0]}"#))
			.unwrap();
		let response = router.clone().oneshot(request).await.unwrap();
		assert_eq!(response.status(), status, "{origin}");
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_restricted_reader_searches_the_typed_tables() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	sqlx::raw_sql("CREATE ROLE typed_reader LOGIN")
		.execute(&mut db)
		.await?;
	edda_galaxy::grant_reader(&mut db, "typed_reader").await?;
	let options = database.options().options([("lock_timeout", "0")]);
	let pool = pool_with_options(options.username("typed_reader"), false);
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = routes(&app, Some(pool));
	let systems = format!("{API}/systems");
	let query = json!({"center": [0, 0, 0]});
	let unavailable = json!({"error": "typed_galaxy_unavailable"});
	assert_eq!(
		json_body(call(&router, &systems, &query).await).await,
		unavailable
	);

	create_tables(&mut db).await?;
	sqlx::raw_sql(
		"GRANT USAGE ON SCHEMA galaxy TO typed_reader;
		GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO typed_reader",
	)
	.execute(&mut db)
	.await?;
	assert_eq!(
		json_body(call(&router, &systems, &query).await).await,
		unavailable,
		"the indexes are missing"
	);
	install(&mut db).await?;
	let record = json!({
		"id64": 10_477_373_803_u64, "name": "Sol", "date": "2026-01-02T00:00:00Z",
		"coords": {"x": 0, "y": 0, "z": 0}, "population": 5,
		"stations": [{"id": 7, "name": "Port", "type": "Outpost", "updateTime": "2026-01-02T00:00:00Z",
			"primaryEconomy": "Refinery"}],
	});
	let mut writer = Writer::new(database.connect().await?).await?;
	writer
		.reports(vec![spansh::read(record.to_string().as_bytes())?])
		.await?;

	let response = call(&router, &systems, &json!({})).await;
	assert_eq!(response.status(), StatusCode::CONFLICT);
	record_location(&app, "Synthetic", [30.0, 4.0, 0.0])?;
	places_to_start_from(&router, &query).await;
	every_kind(&router, &query).await;
	valuable_bodies(&router, &mut writer).await?;
	readers_with_other_rights_are_refused(&database, &mut db, &app, &query).await?;
	failures_are_told_apart(&mut db).await?;
	pg.stop().await?;
	Ok(())
}

async fn places_to_start_from(router: &Router, query: &Value) {
	for (path, query, context) in [
		(API, query, "explicit_coordinates"),
		(API, &json!({"near_system": "sol"}), "system"),
		(DASHBOARD, &json!({}), "last_confirmed_commander"),
	] {
		let response = call(router, &format!("{path}/systems"), query).await;
		assert_eq!(response.status(), StatusCode::OK);
		let value = json_body(response).await;
		assert_eq!(value["rows"][0]["address"], "10477373803");
		assert_eq!(value["rows"][0]["allegiance"], Value::Null);
		assert_eq!(value["search_complete"], true);
		assert_eq!(value["center_context"]["kind"], context);
	}
}

/// A body that the dump has just reported is found by its value and its signals.
async fn valuable_bodies(router: &Router, writer: &mut Writer) -> anyhow::Result<()> {
	let at = "2026-01-02T00:00:00Z";
	let record = json!({
		"id64": 10_477_373_803_u64, "name": "Sol", "date": at,
		"coords": {"x": 0, "y": 0, "z": 0},
		"bodies": [{"id64": (6_u64 << 55) + 10_477_373_803, "bodyId": 6, "name": "Sol 6", "type": "Planet",
			"subType": "Water world", "terraformingState": "Terraformable", "earthMasses": 1.0,
			"isLandable": false, "updateTime": at,
			"signals": {"signals": {"$SAA_SignalType_Biological;": 2}, "updateTime": at}}],
	});
	writer
		.reports(vec![spansh::read(record.to_string().as_bytes())?])
		.await?;
	for (filter, count) in [
		(
			json!({"min_value_cr": 1_000_000, "order": "value",
				"signals": [{"name": "biological", "min_count": 2}]}),
			1,
		),
		(json!({"min_value_cr": 5_000_000}), 0),
		(json!({"no_footfall": true}), 0),
	] {
		for path in [API, DASHBOARD] {
			let query = json!({"center": [3, 4, 0], "filter": filter});
			let value = json_body(call(router, &format!("{path}/bodies"), &query).await).await;
			let rows = value["rows"].as_array().unwrap();
			assert_eq!(rows.len(), count, "{filter}: {value}");
			if let [row] = rows.as_slice() {
				assert_eq!(row["system"]["name"], "Sol");
				assert_eq!(row["value_cr"], 1_229_057);
				assert_eq!(row["distance_ly"], 5.0);
			}
		}
	}
	Ok(())
}

async fn every_kind(router: &Router, query: &Value) {
	let far = json!([5000, 0, 0]);
	for (kind, query, pointer, expected) in [
		(
			"systems",
			json!({"center": far, "filter": {"name_prefix": "sO"}}),
			"/rows/0/name",
			json!("Sol"),
		),
		(
			"systems",
			json!({"center": far, "radius_ly": 100, "filter": {"name_prefix": "sO"}}),
			"/rows",
			json!([]),
		),
		("systems", json!({"center": far}), "/rows", json!([])),
		("stations", query.clone(), "/rows/0/name", json!("Port")),
		("bodies", query.clone(), "/rows", json!([])),
		(
			"markets",
			json!({"center": [0, 0, 0], "filter": {"commodity": "gold"}}),
			"/rows",
			json!([]),
		),
		("trades", query.clone(), "/rows", json!([])),
		(
			"hotspots",
			json!({"center": [0, 0, 0], "filter": {"mineral": "platinum"}}),
			"/hotspots/rows",
			json!([]),
		),
		(
			"materials",
			json!({"center": [0, 0, 0], "filter": {"materials": [{"name": "iron"}]}}),
			"/rows",
			json!([]),
		),
		(
			"carrier-materials",
			json!({"center": [0, 0, 0], "filter": {"material": "aerogel"}}),
			"/rows",
			json!([]),
		),
		("changes", query.clone(), "/rows", json!([])),
		(
			"read-systems",
			json!({"systems": ["Sol", "Nowhere"], "stations": true}),
			"/systems/0/stations/0/id",
			json!("7"),
		),
		(
			"read-station",
			json!({"id": "7"}),
			"/station/type",
			json!("outpost"),
		),
		(
			"history",
			json!({"system": "Sol"}),
			"/history/population",
			Value::Null,
		),
		(
			"terms",
			json!({"vocabulary": "security"}),
			"/terms/0",
			json!("anarchy"),
		),
	] {
		let response = call(router, &format!("{API}/{kind}"), &query).await;
		assert_eq!(response.status(), StatusCode::OK, "{kind}");
		let value = json_body(response).await;
		assert_eq!(value.pointer(pointer), Some(&expected), "{kind}: {value}");
	}
	for (kind, query, hint) in [
		("systems", json!({"near_system": "Nowhere"}), "Nowhere"),
		(
			"systems",
			json!({"center": [0, 0, 0], "filter": {"governments": ["tea party"]}}),
			"democracy",
		),
		("terms", json!({"vocabulary": "color"}), "station_service"),
	] {
		let response = call(router, &format!("{API}/{kind}"), &query).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{kind}");
		let value = json_body(response).await;
		assert!(value["detail"].as_str().unwrap().contains(hint), "{value}");
	}
}

/// A read-only session is not enough, because a reader can turn it off.
async fn readers_with_other_rights_are_refused(
	database: &IsolatedDatabase,
	db: &mut sqlx::PgConnection,
	app: &App,
	query: &Value,
) -> anyhow::Result<()> {
	for (allow, forbid) in [
		(
			"GRANT UPDATE ON edda_galaxy.entity TO typed_reader",
			"REVOKE UPDATE ON edda_galaxy.entity FROM typed_reader",
		),
		(
			"CREATE FUNCTION edda_galaxy.unsafe_fixture() RETURNS integer
				LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'",
			"DROP FUNCTION edda_galaxy.unsafe_fixture()",
		),
	] {
		for (sql, expected) in [
			(allow, StatusCode::SERVICE_UNAVAILABLE),
			(forbid, StatusCode::OK),
		] {
			sqlx::raw_sql(sql).execute(&mut *db).await?;
			let options = database.options().username("typed_reader");
			let router = routes(app, Some(pool_with_options(options, false)));
			let response = call(&router, &format!("{API}/systems"), query).await;
			assert_eq!(response.status(), expected, "{sql}");
		}
	}
	Ok(())
}

async fn failures_are_told_apart(db: &mut sqlx::PgConnection) -> anyhow::Result<()> {
	sqlx::query("SET statement_timeout='20ms'")
		.execute(&mut *db)
		.await?;
	for (sql, code) in [
		("SELECT pg_sleep(5)", "galaxy_query_timeout"),
		("SELECT missing_column", "galaxy_query_unavailable"),
	] {
		let failure = sqlx::query(sql).execute(&mut *db).await.unwrap_err();
		let (status, Json(body)) = query_failure(&failure.into());
		assert_eq!(
			(status, body),
			(StatusCode::SERVICE_UNAVAILABLE, json!({"error": code}))
		);
	}
	let (_, Json(body)) = query_failure(&sqlx::Error::PoolTimedOut.into());
	assert_eq!(body, json!({"error": "galaxy_query_busy"}));
	Ok(())
}
