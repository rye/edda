use super::*;
use crate::{
	App, dashboard,
	galaxy::{pool_with_options, router_with_pool},
	tests::{Temp, query_test_app, record_location},
};
use axum::{
	Router,
	body::{Body, Bytes, to_bytes},
	http::{Request, header},
	response::Response,
};
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

pub(in crate::galaxy) const READER: &str = "synthetic-reader-audience-token";
const API: &str = "/v1/galaxy/find-system";
const DASHBOARD: &str = "/v1/dashboard/search/systems";

pub(in crate::galaxy) fn request(path: &str, token: &str, body: impl Into<Body>) -> Request<Body> {
	Request::post(path)
		.header(header::AUTHORIZATION, format!("Bearer {token}"))
		.body(body.into())
		.unwrap()
}

pub(in crate::galaxy) async fn call(router: &Router, path: &str, query: &Value) -> Response {
	router
		.clone()
		.oneshot(request(path, READER, query.to_string()))
		.await
		.unwrap()
}

pub(in crate::galaxy) async fn json_body(response: Response) -> Value {
	serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
}

/// Both routes as the server mounts them, with a shared-secret dashboard.
pub(in crate::galaxy) fn routes(app: &App, pool: Option<PgPool>) -> Router {
	router_with_pool(app.clone(), pool.clone()).merge(dashboard::router(app.clone(), None, pool))
}

#[tokio::test]
async fn both_routes_bound_and_authorize_requests_before_using_the_database() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	for path in [API, DASHBOARD] {
		for invalid in [
			json!({"unknown":1}),
			json!({"star_classes":["Z"]}),
			json!({"star_classes":["M3"]}),
			json!({"name_prefix":" "}),
			json!({"min_population":10,"max_population":9}),
			json!({"min_bodies":10,"max_bodies":9}),
			json!({"min_age_seconds":10,"max_age_seconds":9}),
			json!({"max_population":-1}),
			json!({"limit":101}),
			json!({"radius_ly":100_001}),
			json!({"center":[0,0]}),
		] {
			let response = call(&router, path, &invalid).await;
			assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid}");
			assert_eq!(
				json_body(response).await,
				json!({"error":"invalid_system_query"})
			);
		}
		let query = json!({"center":[0,0,0]});
		for (request, status) in [
			(
				request(
					path,
					"synthetic-collector-audience-token",
					query.to_string(),
				),
				StatusCode::UNAUTHORIZED,
			),
			(
				Request::post(path)
					.body(Body::from(query.to_string()))
					.unwrap(),
				StatusCode::UNAUTHORIZED,
			),
			(
				request(path, READER, vec![b' '; 4097]),
				StatusCode::PAYLOAD_TOO_LARGE,
			),
		] {
			let response = router.clone().oneshot(request).await.unwrap();
			assert_eq!(response.status(), status);
		}
		let response = call(&router, path, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		assert_eq!(
			json_body(response).await,
			json!({"error":"galaxy_unavailable"})
		);
		let response = call(&router, path, &json!({})).await;
		assert_eq!(response.status(), StatusCode::CONFLICT);
		assert!(
			json_body(response).await["error"]
				.as_str()
				.unwrap()
				.starts_with("center_unavailable")
		);

		// Two requests whose bodies never arrive occupy the route.
		let stalled = || {
			let body = Body::from_stream(futures_util::stream::pending::<std::io::Result<Bytes>>());
			Box::pin(router.clone().oneshot(request(path, READER, body)))
		};
		let mut held = [stalled(), stalled()];
		for request in &mut held {
			assert!(futures_util::poll!(request).is_pending());
		}
		assert_eq!(
			call(&router, path, &query).await.status(),
			StatusCode::TOO_MANY_REQUESTS
		);
	}
}

#[tokio::test]
async fn trusted_devices_search_only_from_the_dashboard_origin() {
	let temp = Temp::new();
	let router = dashboard::router_with_options(
		query_test_app(&temp),
		None,
		None,
		&dashboard::Options {
			trusted_devices: true,
			..Default::default()
		},
	)
	.unwrap();
	for (origin, status) in [
		("https://evil.example", StatusCode::FORBIDDEN),
		("http://edda.local:8733", StatusCode::SERVICE_UNAVAILABLE),
	] {
		let response = router
			.clone()
			.oneshot(
				Request::post(DASHBOARD)
					.header(header::HOST, "edda.local:8733")
					.header(header::ORIGIN, origin)
					.body(Body::from(r#"{"center":[0,0,0]}"#))
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), status, "{origin}");
	}
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system search route proof"]
async fn both_routes_search_with_a_restricted_reader_and_report_timeouts() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	for (address, x) in [(u64::MAX, 3), (43, 30), (44, 31)] {
		edda_galaxy::ingest_spansh_system(
			&mut db,
			&json!({"id64":address,"name":format!("System {address}"),"coords":[x,4,0],
				"date":"2025-01-02T00:00:00Z","bodyCount":9,
				"bodies":[{"bodyId":0,"name":"Star","type":"Star","mainStar":true,"spectralClass":"K4"}]}),
			"system-search-route-fixture",
		)
		.await?;
	}
	sqlx::query("CREATE ROLE system_reader LOGIN")
		.execute(&mut db)
		.await?;
	edda_galaxy::grant_reader(&mut db, "system_reader").await?;
	let options = database.options().options([("lock_timeout", "0")]);
	let pool = pool_with_options(options.username("system_reader"), None, false);
	let temp = Temp::new();
	let app = query_test_app(&temp);
	record_location(&app, "Synthetic", [30.0, 4.0, 0.0])?;
	let router = routes(&app, Some(pool));
	let explicit = json!({"star_classes":["K"],"min_bodies":9,"center":[0,0,0],"radius_ly":10});
	for path in [API, DASHBOARD] {
		let response = call(&router, path, &explicit).await;
		assert_eq!(response.status(), StatusCode::OK);
		let value = json_body(response).await;
		let age = value["results"][0]["observation_age_seconds"].clone();
		assert!(age.is_u64());
		assert_eq!(
			value["results"],
			json!([{
				"system_address":u64::MAX.to_string(),"system_name":format!("System {}", u64::MAX),
				"coords":[3,4,0],"distance_ly":5.0,"main_star_class":"K4","body_count":9,
				"population":null,"allegiance":null,"observed_at":"2025-01-02T00:00:00.000000000Z",
				"observation_age_seconds":age
			}])
		);
		assert_eq!(value["world"], "live");
		assert_eq!(value["coverage"], "partial");
		assert_eq!(value["search_complete"], true);
		assert_eq!(value["searched_radius_ly"], 10.0);
		assert_eq!(value["center_context"]["kind"], "explicit_coordinates");
		assert!(value["limitations"].is_array());

		// Without a center the search starts at the confirmed position.
		let value = json_body(call(&router, path, &json!({"limit":2})).await).await;
		let ids: Vec<_> = value["results"]
			.as_array()
			.unwrap()
			.iter()
			.map(|row| row["system_address"].as_str().unwrap())
			.collect();
		assert_eq!(ids, ["43", "44"]);
		assert_eq!(value["center_ly"], json!([30.0, 4.0, 0.0]));
		assert_eq!(value["center_context"]["kind"], "last_confirmed_commander");
	}

	// A lock stalls the first read past its statement timeout.
	let mut tx = sqlx::Connection::begin(&mut db).await?;
	sqlx::query("LOCK TABLE edda_galaxy.entity IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *tx)
		.await?;
	let response = call(&router, API, &explicit).await;
	assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(
		json_body(response).await,
		json!({"error":"galaxy_query_timeout"})
	);
	tx.rollback().await?;
	assert_eq!(
		call(&router, API, &explicit).await.status(),
		StatusCode::OK,
		"the connection recovers"
	);
	pg.stop().await?;
	Ok(())
}
