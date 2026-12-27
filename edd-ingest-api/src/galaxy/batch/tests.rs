use super::*;
use crate::{
	search_metrics::SearchMetrics,
	tests::{Temp, query_test_app, typed_galaxy},
};
use axum::{
	Router,
	body::{Body, to_bytes},
	http::Request,
};
use edd_test_support::IsolatedPostgres;
use tower::ServiceExt;

const PATH: &str = "/v1/galaxy/systems:batch";
const READER: &str = "synthetic-reader-audience-token";
/// More than any column can hold, so nobody can have reported it.
const MAX_ADDRESS: &str = "18446744073709551615";
/// The largest address of a system.
const LARGEST: u64 = (1 << 55) - 1;

async fn call(router: &Router, token: &str, body: Value) -> anyhow::Result<Response> {
	Ok(router
		.clone()
		.oneshot(
			Request::post(PATH)
				.header(header::AUTHORIZATION, format!("Bearer {token}"))
				.body(Body::from(serde_json::to_vec(&body)?))?,
		)
		.await?)
}

#[tokio::test]
async fn rejects_invalid_batches_before_opening_a_connection() -> anyhow::Result<()> {
	let temp = Temp::new();
	let router = super::super::api_router(
		&query_test_app(&temp).into(),
		None,
		SearchMetrics::default(),
	);
	let addresses = |count| {
		(0..count)
			.map(|i: u64| (u64::MAX - i).to_string())
			.collect::<Vec<_>>()
	};
	for body in [
		json!({"addresses": addresses(257)}),
		json!({"addresses":[]}),
		json!({"addresses":["2", "02"]}),
		json!({"addresses":[2]}),
		json!({"addresses":["18446744073709551616"]}),
		json!({"addresses":["+1"]}),
		json!({"addresses":["1"],"include":["unsupported"]}),
	] {
		assert_eq!(
			call(&router, READER, body).await?.status(),
			StatusCode::BAD_REQUEST
		);
	}
	let body = json!({"addresses":addresses(256),"include":["body_signals","high_value_bodies"]});
	assert_eq!(
		call(&router, "synthetic-collector-audience-token", body.clone())
			.await?
			.status(),
		StatusCode::UNAUTHORIZED
	);
	assert_eq!(
		call(&router, READER, body).await?.status(),
		StatusCode::SERVICE_UNAVAILABLE
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL batch HTTP proof"]
async fn a_batch_reads_only_the_typed_tables() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::query("CREATE ROLE batch_reader LOGIN")
		.execute(&mut db)
		.await?;
	let at = "2025-01-02T00:00:00Z";
	let systems = [
		json!({
			"id64": LARGEST, "name": "High", "coords": {"x": 1, "y": 2, "z": 3}, "date": at, "bodyCount": 4,
			"bodies": [
				{"bodyId": 0, "id64": LARGEST, "name": "High A", "type": "Star", "subType": "K (Yellow-Orange) Star",
					"mainStar": true, "updateTime": at},
				{"bodyId": 1, "id64": LARGEST + (1 << 55), "name": "High A 1", "type": "Planet", "subType": "Rocky body", "updateTime": at,
					"signals": {"updateTime": at, "signals": {"$SAA_SignalType_Biological;": 1},
						"genuses": ["$Codex_Ent_Stratum_Genus_Name;"]}},
				{"bodyId": 5, "id64": LARGEST + (5 << 55), "name": "High A 5", "type": "Planet", "subType": "Water world", "earthMasses": 1,
					"terraformingState": "Terraformable", "updateTime": at},
			],
			"stations": [{"id": 1, "name": "High Port", "type": "Coriolis Starport", "updateTime": at,
				"landingPads": {"large": 0, "medium": 2, "small": 0}, "services": ["Refuel"], "distanceToArrival": 0}],
		}),
		json!({"id64": 2, "name": "Low", "coords": {"x": 4, "y": 5, "z": 6}, "date": at,
			"stations": [{"id": 2, "name": "Low Port", "type": "Outpost", "updateTime": at}]}),
		json!({"id64": 3, "name": "Empty", "coords": {"x": 7, "y": 8, "z": 9}, "date": at}),
	];
	typed_galaxy(&mut db, database.connect().await?, "batch_reader", &systems).await?;

	let pool = sqlx::PgPool::connect_lazy_with(database.options().username("batch_reader"));
	let temp = Temp::new();
	let router = super::super::api_router(
		&query_test_app(&temp).into(),
		Some(pool.into()),
		SearchMetrics::default(),
	);
	let largest = LARGEST.to_string();
	let request = json!({"addresses": ["2", "1", largest, MAX_ADDRESS, "3"],
		"include": ["body_signals", "high_value_bodies"]});
	let response = call(&router, READER, request.clone()).await?;
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	let mut value: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), RESPONSE_BYTES).await?)?;
	let time = "2025-01-02T00:00:00+00:00";
	let worth = value["systems"][2]["high_value_bodies"][0]["value_cr"].take();
	assert!(
		worth.as_i64().is_some_and(|value| value > 300_000),
		"{worth}"
	);
	assert_eq!(
		value,
		json!({"systems": [
			{"address": "2", "status": "found", "name": "Low", "position_ly": [4, 5, 6], "updated_at": time,
				"stations": [{"id": "2", "name": "Low Port", "type": "outpost", "largest_pad": "medium", "updated_at": time}],
				"body_signals": [], "high_value_bodies": []},
			{"address": "1", "status": "unknown"},
			{"address": largest, "status": "found", "name": "High", "position_ly": [1, 2, 3], "updated_at": time,
				"star_class": "K", "body_count": 4,
				"stations": [{"id": "1", "name": "High Port", "type": "coriolis", "pads": {"small": 0, "medium": 2, "large": 0},
					"largest_pad": "medium", "services": ["refuel"], "arrival_ls": 0, "updated_at": time}],
				"body_signals": [{"body_id": 1, "name": "High A 1", "signals_at": time, "genera_at": time,
					"signals": [{"name": "biological", "count": 1}, {"name": "stratum"}]}],
				"high_value_bodies": [{"body_id": 5, "name": "High A 5", "class": "water_world",
					"terraforming": "terraformable", "value_cr": null, "scanned_at": time}]},
			{"address": MAX_ADDRESS, "status": "unknown"},
			{"address": "3", "status": "found", "name": "Empty", "position_ly": [7, 8, 9], "updated_at": time,
				"stations": [], "body_signals": [], "high_value_bodies": []},
		]})
	);

	sqlx::query("UPDATE galaxy.station SET given_name = repeat('x', 600000)")
		.execute(&mut db)
		.await?;
	let response = call(&router, READER, request).await?;
	assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
	let value: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), RESPONSE_BYTES).await?)?;
	assert_eq!(value["error"], "galaxy_batch_response_too_large");
	pg.stop().await?;
	Ok(())
}
