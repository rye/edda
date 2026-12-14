use super::*;
use crate::tests::{Temp, query_test_app};
use axum::{
	body::{Body, to_bytes},
	http::{Request, header},
	response::Response,
};
use edda_test_support::IsolatedPostgres;
use tower::ServiceExt;

const READER: &str = "synthetic-reader-audience-token";
const OBSERVED: &str = "2026-01-02T00:00:00Z";
const ARRIVAL_OBSERVED: &str = "2026-01-03T00:00:00Z";

async fn call(router: &Router, token: &str, query: Value) -> anyhow::Result<Response> {
	Ok(router
		.clone()
		.oneshot(
			Request::post("/v1/galaxy/find-station")
				.header(header::AUTHORIZATION, format!("Bearer {token}"))
				.body(Body::from(serde_json::to_vec(&query)?))?,
		)
		.await?)
}

#[tokio::test]
async fn validates_station_requests_before_acquiring_the_pool() -> anyhow::Result<()> {
	let temp = Temp::new();
	let router = router_with_pool(query_test_app(&temp), None);
	for request in [
		json!({"services":[]}),
		json!({"services":["Future Service"]}),
		json!({"services":["vistagenomics"]}),
		json!({"services":["Vista Genomics"],"min_pad":"huge"}),
		json!({"services":["Vista Genomics"],"max_arrival_ls":-1}),
		json!({"services":["Vista Genomics"],"limit":101}),
		json!({"services":["Vista Genomics"],"radius_ly":100_001}),
		json!({"services":["Vista Genomics"],"center":[0,0]}),
	] {
		let response = call(&router, READER, request).await?;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST);
		assert_eq!(
			serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 4096).await?)?,
			json!({"error":"invalid_station_query"})
		);
	}
	let request = json!({"services":["Vista Genomics"],"center":[0,0,0]});
	assert_eq!(
		call(
			&router,
			"synthetic-collector-audience-token",
			request.clone()
		)
		.await?
		.status(),
		StatusCode::UNAUTHORIZED
	);
	assert_eq!(
		call(&router, READER, request).await?.status(),
		StatusCode::SERVICE_UNAVAILABLE
	);
	assert_eq!(
		call(&router, READER, json!({"services":["Vista Genomics"]}))
			.await?
			.status(),
		StatusCode::CONFLICT
	);
	Ok(())
}

async fn seed(db: &mut sqlx::PgConnection) -> anyhow::Result<()> {
	for (address, y, stations) in [
		(
			1,
			1,
			json!([
				{"id":11,"name":"Unobserved","type":"Orbis","landingPads":{"small":0,"medium":0,"large":1}},
				{"id":12,"name":"Carrier","type":"Drake-Class Carrier","services":["Vista Genomics","Repair"],"landingPads":{"small":0,"medium":0,"large":1},"distanceToArrival":0},
				{"id":13,"name":"Inferred","type":"Orbis","services":["Vista Genomics","Repair"],"distanceToArrival":0},
				{"id":14,"name":"Medium","type":"Outpost","services":["Vista Genomics","Repair"],"landingPads":{"small":0,"medium":1,"large":0},"distanceToArrival":0},
				{"id":15,"name":"Missing arrival","type":"Orbis","services":["Vista Genomics","Repair"],"landingPads":{"small":0,"medium":0,"large":1}},
				{"id":16,"name":"Untyped carrier","carrierDockingAccess":"all","services":["Vista Genomics","Repair"],"landingPads":{"small":4,"medium":4,"large":8},"distanceToArrival":0},
				{"id":17,"name":"Journal carrier","type":"FleetCarrier","services":["Vista Genomics","Repair"],"landingPads":{"small":4,"medium":4,"large":8},"distanceToArrival":0},
			]),
		),
		(
			u64::MAX,
			20,
			json!([
				{"id":21,"name":"Far arrival","type":"Orbis","services":["Vista Genomics","Repair"],"landingPads":{"small":0,"medium":0,"large":1},"distanceToArrival":11},
				{"id":22,"name":"Vista only","type":"Orbis","services":["Vista Genomics"],"landingPads":{"small":0,"medium":0,"large":1},"distanceToArrival":10},
				{"id":23,"name":"Match","type":"Orbis","services":["vistagenomics","Repair","Future Service"],"landingPads":{"small":0,"medium":0,"large":1},"distanceToArrival":12}
			]),
		),
		(
			3,
			26,
			json!([
				{"id":31,"name":"Outside radius","type":"Orbis","services":["Vista Genomics","Repair"],"landingPads":{"small":0,"medium":0,"large":1},"distanceToArrival":0}
			]),
		),
	] {
		let mut system = json!({
			"id64":address,"name":format!("System {address}"),"coords":[0,y,0],
			"date":"2026-01-01T00:00:00Z","stations":stations,
		});
		for station in system["stations"].as_array_mut().unwrap() {
			station["updateTime"] = json!(OBSERVED);
		}
		edda_galaxy::ingest_spansh_system(db, &system, "station-search-fixture").await?;
	}
	edda_galaxy::ingest_spansh_system(
		db,
		&json!({
			"id64":u64::MAX,"name":format!("System {}", u64::MAX),
			"date":"2026-01-01T00:00:00Z",
			"stations":[{"id":23,"updateTime":ARRIVAL_OBSERVED,"distanceToArrival":10}]
		}),
		"station-arrival-update",
	)
	.await?;
	Ok(())
}

async fn search(router: &Router, filters: Value) -> anyhow::Result<Value> {
	let mut query = json!({"services":["Vista Genomics"],"center":[0,0,0],"radius_ly":25});
	query
		.as_object_mut()
		.unwrap()
		.extend(filters.as_object().unwrap().clone());
	let response = call(router, READER, query).await?;
	let status = response.status();
	let value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
	assert_eq!(status, StatusCode::OK, "{value}");
	Ok(value)
}

fn ids(value: &Value) -> Vec<&str> {
	value["results"]
		.as_array()
		.unwrap()
		.iter()
		.map(|row| row["market_id"].as_str().unwrap())
		.collect()
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL station search proof"]
async fn station_search_intersects_filters_and_preserves_observation_clocks() -> anyhow::Result<()>
{
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	seed(&mut db).await?;
	sqlx::raw_sql(
		"CREATE ROLE station_reader LOGIN;
		 GRANT USAGE ON SCHEMA edda_galaxy TO station_reader;
		 GRANT SELECT ON edda_galaxy.entity TO station_reader;",
	)
	.execute(&mut db)
	.await?;
	let pool = pool_with_options(database.options().username("station_reader"), None, false);
	let temp = Temp::new();
	let router = router_with_pool(query_test_app(&temp), Some(pool));
	assert_eq!(
		ids(&search(&router, json!({})).await?),
		["13", "14", "15", "21", "22", "23"]
	);
	let filters =
		json!({"services":["Vista Genomics","Repair"],"min_pad":"large","max_arrival_ls":10});
	let result = search(&router, filters.clone()).await?;
	assert_eq!(ids(&result), ["23"]);
	let row = &result["results"][0];
	assert_eq!(row["distance_ly"], 20.0);
	assert_eq!(row["coords"], json!([0, 20, 0]));
	assert_eq!(row["distance_to_arrival_ls"], 10);
	assert_eq!(row["system_address"], u64::MAX.to_string());
	assert_eq!(
		row["matching_services"],
		json!(["Repair", "Vista Genomics"])
	);
	assert_eq!(row["landing_pads"]["large"], 1);
	assert!(row["pad_inferred_from_type"].is_null());
	assert_eq!(row["pad_basis"], "observed");
	assert_eq!(row["coverage"], "partial");
	for field in ["station_type", "landing_pads", "matching_services"] {
		assert_eq!(
			row["observed_at"][field],
			edda_galaxy::timestamp(&json!(OBSERVED))?
		);
	}
	assert_eq!(
		row["observed_at"]["distance_to_arrival_ls"],
		edda_galaxy::timestamp(&json!(ARRIVAL_OBSERVED))?
	);
	assert!(row["observed_at"]["pad_inferred_from_type"].is_null());
	assert_eq!(
		row["observed_at"]["system_coordinates"],
		"2026-01-01T00:00:00.000000000Z"
	);
	let mut inferred = filters.clone();
	inferred["allow_inferred_pads"] = json!(true);
	let inferred = search(&router, inferred).await?;
	assert_eq!(ids(&inferred), ["13", "23"]);
	assert!(inferred["results"][0]["landing_pads"].is_null());
	assert_eq!(inferred["results"][0]["pad_inferred_from_type"], "large");
	assert_eq!(inferred["results"][0]["pad_basis"], "inferred_from_type");
	assert_eq!(inferred["results"][1]["pad_basis"], "observed");
	assert_eq!(
		inferred["results"][0]["observed_at"]["pad_inferred_from_type"],
		edda_galaxy::timestamp(&json!(OBSERVED))?
	);
	let mut carriers = filters;
	carriers["include_carriers"] = json!(true);
	assert_eq!(
		ids(&search(&router, carriers.clone()).await?),
		["12", "16", "17", "23"]
	);
	carriers["limit"] = json!(1);
	assert_eq!(ids(&search(&router, carriers).await?), ["12"]);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL commodity sell route proof"]
async fn commodity_sell_route_forwards_side_and_reports_demand() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	edda_galaxy::ingest_spansh_system(
		&mut db,
		&json!({
			"id64":1,"name":"Market System","coords":[1,0,0],"date":OBSERVED,
			"stations":[{"id":11,"name":"Port","type":"Orbis","updateTime":OBSERVED,
				"market":{"updateTime":OBSERVED,"commodities":[
					{"name":"Gold","symbol":"gold","stock":0,"demand":40,"sellPrice":60}
				]}}]
		}),
		"commodity-sell-route-fixture",
	)
	.await?;
	sqlx::query("CREATE ROLE commodity_reader LOGIN")
		.execute(&mut db)
		.await?;
	edda_galaxy::grant_reader(&mut db, "commodity_reader").await?;
	let pool = pool_with_options(database.options().username("commodity_reader"), None, false);
	let temp = Temp::new();
	let router = router_with_pool(query_test_app(&temp), Some(pool));
	// The dashboard relies on this: without `min_pad`, allowing inferred pads
	// filters nothing and adds the pad and arrival fields to buy results.
	let request =
		json!({"commodity":"gold","min_stock":0,"allow_inferred_pads":true,"center":[0,0,0]});
	let response = router
		.clone()
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header(header::AUTHORIZATION, format!("Bearer {READER}"))
				.body(Body::from(serde_json::to_vec(&request)?))?,
		)
		.await?;
	let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
	assert_eq!(ids(&value), ["11"]);
	assert_eq!(value["results"][0]["pad_basis"], "inferred_from_type");
	assert!(value["results"][0]["distance_to_arrival_ls"].is_null());
	let request = json!({"commodity":"gold","side":"sell","quantity":50,"center":[0,0,0]});
	let response = router
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header(header::AUTHORIZATION, format!("Bearer {READER}"))
				.body(Body::from(serde_json::to_vec(&request)?))?,
		)
		.await?;
	let status = response.status();
	let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
	assert_eq!(status, StatusCode::OK, "{value}");
	assert_eq!(ids(&value), ["11"]);
	assert_eq!(value["results"][0]["commodity_symbol"], "gold");
	assert_eq!(value["results"][0]["demand"], 40);
	assert_eq!(value["results"][0]["demand_covers"], false);
	assert_eq!(value["results"][0]["sell_price"], 60);
	assert!(value["results"][0]["observation_age_seconds"].is_u64());
	sqlx::query("SET statement_timeout='20ms'")
		.execute(&mut db)
		.await?;
	for (sql, code) in [
		("SELECT pg_sleep(5)", "galaxy_query_timeout"),
		("SELECT missing_column", "galaxy_query_unavailable"),
	] {
		let failure = sqlx::query(sql).execute(&mut db).await.unwrap_err();
		let (status, Json(body)) = query_failure(&failure.into());
		assert_eq!(
			(status, body),
			(StatusCode::SERVICE_UNAVAILABLE, json!({"error":code}))
		);
	}
	let (_, Json(body)) = query_failure(&sqlx::Error::PoolTimedOut.into());
	assert_eq!(body, json!({"error":"galaxy_query_busy"}));
	pg.stop().await?;
	Ok(())
}
