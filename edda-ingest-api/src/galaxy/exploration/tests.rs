use super::super::system_search::tests::{READER, call, json_body, request, routes};
use super::*;
use crate::{
	dashboard,
	galaxy::pool_with_options,
	tests::{Temp, query_test_app, record_location},
};
use axum::{
	body::{Body, Bytes},
	http::{Request, header},
};
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use tower::ServiceExt;

const API: &str = "/v1/galaxy/find-exploration-target";
const DASHBOARD: &str = "/v1/dashboard/search/exploration";

#[tokio::test]
async fn both_routes_bound_and_authorize_requests_before_using_the_database() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	for path in [API, DASHBOARD] {
		for invalid in [
			json!({}),
			json!({"kind":"unvisited"}),
			json!({"kind":"value","unknown":1}),
			json!({"kind":"value","genus":"Stratum"}),
			json!({"kind":"biology","genus":"Strattum"}),
			json!({"kind":"biology","sort":"value"}),
			json!({"kind":"first_footfall","min_value":1}),
			json!({"kind":"first_footfall","radius_ly":100_001}),
			json!({"kind":"first_footfall","center":[0,0]}),
		] {
			let response = call(&router, path, &invalid).await;
			assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid}");
			assert_eq!(
				json_body(response).await,
				json!({"error":"invalid_exploration_query"})
			);
		}
		let query = json!({"kind":"value","center":[0,0,0]});
		let wrong = "synthetic-collector-audience-token";
		for (request, status) in [
			(
				request(path, wrong, query.to_string()),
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
		let response = call(&router, path, &json!({"kind":"value"})).await;
		assert_eq!(response.status(), StatusCode::CONFLICT);
		let refusal = json_body(response).await.to_string();
		assert!(refusal.contains("center_unavailable"), "{refusal}");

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
		let request = Request::post(DASHBOARD)
			.header(header::HOST, "edda.local:8733")
			.header(header::ORIGIN, origin)
			.body(Body::from(r#"{"kind":"value","center":[0,0,0]}"#))
			.unwrap();
		let response = router.clone().oneshot(request).await.unwrap();
		assert_eq!(response.status(), status, "{origin}");
	}
}

async fn insert_targets(db: &mut sqlx::PgConnection) -> anyhow::Result<()> {
	edda_galaxy::migrate_online(&mut *db).await?;
	// The nearer system was populated after its scan.
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES
			('live','system','18446744073709551615','{\"name\":\"Synthetic\"}'),
			('live','system','42','{\"name\":\"Settled\",\"population\":5}');
		 INSERT INTO edda_galaxy.body_value(x,y,z,earth_masses,est_value_unmapped,est_value_mapped,
			observed_at,source,system_address,body_id,sub_type)
		 VALUES (3,4,0,1,100000,400000,'2025-01-02Z',2,'18446744073709551615',6,'Water world');
		 INSERT INTO edda_galaxy.body_signal(x,y,z,counts_at,system_address,body_id,signal_counts)
		 VALUES (3,4,0,'2025-01-02Z','18446744073709551615',6,'{\"biological\":2}');
		 INSERT INTO edda_galaxy.body_footfall(x,y,z,observed_at,footfalled,system_address,body_id)
		 VALUES (3,4,0,'2025-01-02Z',false,'18446744073709551615',6),(1,0,0,'2025-01-02Z',false,'42',1);
		 CREATE ROLE exploration_reader LOGIN",
	)
	.execute(&mut *db)
	.await?;
	edda_galaxy::grant_reader(db, "exploration_reader").await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL exploration route proof"]
async fn both_routes_search_every_kind_with_a_restricted_reader() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	insert_targets(&mut db).await?;
	let options = database.options().options([("lock_timeout", "0")]);
	let pool = pool_with_options(options.username("exploration_reader"), None, false);
	let temp = Temp::new();
	let app = query_test_app(&temp);
	record_location(&app, "Synthetic", [3.0, 4.0, 10.0])?;
	let router = routes(&app, Some(pool));
	for path in [API, DASHBOARD] {
		for (kind, fact, value) in [
			("value", "est_value_mapped", json!(400_000)),
			("biology", "confirmation", json!("fss_only")),
			(
				"first_footfall",
				"footfall_status",
				json!("no_footfall_reported"),
			),
		] {
			let query = json!({"kind":kind,"center":[0,0,0],"radius_ly":10});
			let response = call(&router, path, &query).await;
			assert_eq!(response.status(), StatusCode::OK);
			let found = json_body(response).await;
			assert_eq!(found["results"].as_array().unwrap().len(), 1, "{kind}");
			let row = &found["results"][0];
			assert_eq!(row[fact], value);
			assert_eq!(row["system_address"], u64::MAX.to_string());
			assert_eq!(row["system_name"], "Synthetic");
			assert_eq!(row["body_id"], "6");
			assert_eq!(row["distance_ly"], 5.0);
			assert_eq!(row["observed_at"], "2025-01-02T00:00:00.000000000Z");
			assert!(row["observation_age_seconds"].is_u64());
			assert_eq!(found["search_complete"], true);
			assert_eq!(found["searched_radius_ly"], 10.0);
			assert_eq!(found["center_context"]["kind"], "explicit_coordinates");
		}
		// Without a center the search starts at the confirmed position.
		let found = json_body(call(&router, path, &json!({"kind":"value"})).await).await;
		assert_eq!(found["results"][0]["distance_ly"], 10.0);
		assert_eq!(found["center_context"]["kind"], "last_confirmed_commander");
	}

	// A lock stalls the first read past its statement timeout.
	let query = json!({"kind":"first_footfall","center":[0,0,0]});
	let mut tx = sqlx::Connection::begin(&mut db).await?;
	sqlx::query("LOCK TABLE edda_galaxy.body_footfall IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *tx)
		.await?;
	let response = call(&router, API, &query).await;
	assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(
		json_body(response).await,
		json!({"error":"galaxy_query_timeout"})
	);
	tx.rollback().await?;
	// A reader without the newest table loses only the kind that needs it.
	sqlx::query("REVOKE SELECT ON edda_galaxy.body_footfall FROM exploration_reader")
		.execute(&mut db)
		.await?;
	let response = call(&router, API, &query).await;
	assert_eq!(
		json_body(response).await,
		json!({"error":"galaxy_query_unavailable"})
	);
	let query = json!({"kind":"biology","center":[0,0,0]});
	assert_eq!(call(&router, API, &query).await.status(), StatusCode::OK);
	pg.stop().await?;
	Ok(())
}
