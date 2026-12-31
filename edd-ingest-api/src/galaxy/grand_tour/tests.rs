use crate::{
	database::GalaxyReader,
	galaxy::test_routes::{READER, call, json_body, request, routes},
	tests::{Temp, query_test_app, record_journal},
};
use axum::http::StatusCode;
use edd_galaxy_model::spansh;
use edd_galaxy_store::{Writer, install};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tower::ServiceExt;

const PATHS: [&str; 2] = [
	"/v1/galaxy/search/grand-tour",
	"/v1/dashboard/search/galaxy/grand-tour",
];

fn payday() -> Value {
	json!({"aim": "payday", "minutes": 60, "rules": {"jump_range_ly": 40}})
}

#[tokio::test]
async fn a_request_is_checked_before_anything_is_read() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	for path in PATHS {
		let wrong = request(path, "another-token-that-is-wrong", payday().to_string());
		let response = router.clone().oneshot(wrong).await.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		let mut query = payday();
		query["minutes"] = json!(5);
		let response = call(&router, path, &query).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST);
		let value = json_body(response).await;
		assert_eq!(value["error"], "refused");
		assert!(value["detail"].as_str().unwrap().contains("10 to 1440"));
		// Nobody knows where the commander is, and nobody can say it for them.
		query = payday();
		assert_eq!(
			call(&router, path, &query).await.status(),
			StatusCode::CONFLICT
		);
		query["from_system"] = json!("Sol");
		let response = call(&router, path, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(
			json_body(response).await["error"],
			"typed_galaxy_unavailable"
		);
		let large = request(path, READER, vec![b' '; 8193]);
		let response = router.clone().oneshot(large).await.unwrap();
		assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
	}
}

/// Two systems, one jump apart. The second one has a planet that is worth a map.
fn reports() -> [Value; 2] {
	let at = "2026-01-02T00:00:00Z";
	let address = 10_477_373_803_u64;
	[
		json!({"id64": address, "name": "Sol", "date": at, "coords": {"x": 0, "y": 0, "z": 0}, "population": 5,
			"stations": [{"id": 7, "name": "Port", "type": "Coriolis Starport", "updateTime": at, "distanceToArrival": 200.0,
				"landingPads": {"small": 1, "medium": 1, "large": 1}, "services": ["Universal Cartographics"]}]}),
		json!({"id64": address + (1_u64 << 40), "name": "Rich", "date": at, "coords": {"x": 10, "y": 0, "z": 0},
			"bodies": [{"id64": (6_u64 << 55) + address + (1_u64 << 40), "bodyId": 6, "name": "Rich 6", "type": "Planet",
				"subType": "Water world", "terraformingState": "Terraformable", "earthMasses": 1.0,
				"distanceToArrival": 300.0, "isLandable": false, "updateTime": at}]}),
	]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_tour_starts_where_the_commander_is_and_leaves_out_what_they_did() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	install(&mut db).await?;
	sqlx::raw_sql("CREATE ROLE tour_reader LOGIN")
		.execute(&mut db)
		.await?;
	edd_galaxy::grant_reader(&mut db, "tour_reader").await?;
	sqlx::raw_sql(
		"GRANT USAGE ON SCHEMA galaxy TO tour_reader;
		GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO tour_reader",
	)
	.execute(&mut db)
	.await?;
	let mut writer = Writer::new(database.connect().await?).await?;
	let reports = reports().map(|report| spansh::read(report.to_string().as_bytes()));
	writer
		.reports(reports.into_iter().collect::<Result<_, _>>()?)
		.await?;
	let options = database.options().options([("lock_timeout", "0")]);
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let reader = GalaxyReader::with_options(options.username("tour_reader"), false);
	let router = routes(&app, Some(reader.clone()));
	let sol = json!({"timestamp": "2026-02-01T10:00:00Z", "event": "Location", "StarSystem": "Sol",
		"SystemAddress": 10_477_373_803_u64, "StarPos": [0, 0, 0]});
	record_journal(&app, std::slice::from_ref(&sol))?;
	for path in PATHS {
		let response = call(&router, path, &payday()).await;
		assert_eq!(response.status(), StatusCode::OK);
		let tour = json_body(response).await;
		assert_eq!(tour["start_context"]["kind"], "last_confirmed_commander");
		assert_eq!(tour["end"], "sells", "{tour}");
		let stops = tour["stops"].as_array().unwrap();
		assert_eq!(stops.len(), 2, "{tour}");
		assert_eq!(stops[0]["tasks"][0]["what"], "map");
		assert_eq!(stops[0]["tasks"][0]["body_id"], "6");
		assert_eq!(stops[0]["route"][0]["name"], "Rich");
		assert_eq!(stops[1]["sell_at"]["name"], "Port");
		assert_eq!(tour["pace"]["jump"]["is_own"], false);
		assert_eq!(tour["is_history_known"], true);
	}

	// Searches have all of their connections, and a tour has one of its own.
	let searches = [reader.acquire().await?, reader.acquire().await?];
	assert!(reader.is_exhausted());
	let response = call(&router, PATHS[0], &payday()).await;
	assert_eq!(response.status(), StatusCode::OK);
	drop(searches);

	// When nobody waits for a tour any more, its statement ends.
	let (place, tours) = reader.for_tour().unwrap();
	let mut session = tours.acquire().await?;
	let endless = sqlx::query("SELECT pg_sleep(9)").execute(&mut *session);
	tokio::time::timeout(Duration::from_millis(200), endless)
		.await
		.unwrap_err();
	drop((session, place));
	let start = Instant::now();
	while sqlx::query_scalar::<_, bool>(
		"SELECT EXISTS (SELECT FROM pg_stat_activity WHERE application_name = \
		'edd-api-galaxy-tour')",
	)
	.fetch_one(&mut db)
	.await?
	{
		assert!(start.elapsed() < Duration::from_secs(4), "it still runs");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}

	// The tools and the dashboard share the one place.
	let place = reader.for_tour();
	assert!(place.is_some());
	for path in PATHS {
		let response = call(&router, path, &payday()).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(json_body(response).await["error"], "grand_tour_busy");
	}
	drop(place);

	// They mapped it already, so nothing is left to do.
	let rich = 10_477_373_803_u64 + (1_u64 << 40);
	record_journal(
		&app,
		&[
			sol,
			json!({"timestamp": "2026-02-01T10:01:00Z", "event": "SAAScanComplete", "BodyName": "Rich 6",
				"SystemAddress": rich, "BodyID": 6, "ProbesUsed": 5, "EfficiencyTarget": 6}),
		],
	)?;
	let tour = json_body(call(&router, PATHS[1], &payday()).await).await;
	assert_eq!(tour["stops"], json!([]), "{tour}");
	assert_eq!(tour["is_out_of_range"], false);
	pg.stop().await?;
	Ok(())
}
