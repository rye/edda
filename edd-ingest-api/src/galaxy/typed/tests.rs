use super::*;
use crate::{
	dashboard,
	galaxy::test_routes::{READER, call, json_body, request, routes},
	tests::{Temp, query_test_app, record_journal, record_location},
};
use axum::{
	Router,
	body::Body,
	http::{Request, header},
};
use edd_galaxy_model::spansh;
use edd_galaxy_store::{Writer, create_tables, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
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
			(
				json!({"center": [100_001, 0, 0]}),
				"center is not in the galaxy",
			),
			(
				json!({"near_system": "Sol", "radius_ly": -1}),
				"radius must be",
			),
			(json!({"limit": 101}), "limit must be"),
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
async fn names_need_the_reader_and_take_no_slot_from_a_search() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	let (names, systems) = (format!("{DASHBOARD}/names"), format!("{DASHBOARD}/systems"));
	let query = json!({"prefix": "port"});
	let wrong = request(&names, "another-token-that-is-wrong", query.to_string());
	let response = router.clone().oneshot(wrong).await.unwrap();
	assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
	let large = request(&names, READER, vec![b' '; 1025]);
	let response = router.clone().oneshot(large).await.unwrap();
	assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

	let stalled = || {
		let body = Body::from_stream(futures_util::stream::pending::<std::io::Result<Bytes>>());
		Box::pin(router.clone().oneshot(request(&names, READER, body)))
	};
	let mut held = [stalled(), stalled()];
	for request in &mut held {
		assert!(futures_util::poll!(request).is_pending());
	}
	let busy = call(&router, &names, &query).await;
	assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);
	// There is no galaxy here, which only a search that got its slot can say.
	let search = call(&router, &systems, &json!({"center": [0, 0, 0]})).await;
	assert_eq!(search.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_search_for_gaps_is_checked_before_the_database_is() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	for path in [API, DASHBOARD] {
		let path = format!("{path}/boxel-gaps");
		let invalid = json!({"box": "Wregoe AA-A h"});
		let response = call(&router, &path, &invalid).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST);
		let value = json_body(response).await;
		assert!(value["detail"].as_str().unwrap().contains("size_classes"));
		// Without a database there is an error, not an answer without gaps.
		let query = json!({"boxel": "Wregoe AA-A h"});
		let response = call(&router, &path, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(
			json_body(response).await["error"],
			"typed_galaxy_unavailable"
		);
	}
}

#[tokio::test]
async fn a_route_needs_a_start_before_the_database() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	for path in [API, DASHBOARD] {
		let path = format!("{path}/route");
		let mut query = json!({"to_system": "Sol", "rules": {"jump_range_ly": 40}});
		let refused = request(&path, "another-token-that-is-wrong", query.to_string());
		let response = router.clone().oneshot(refused).await.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		let response = call(&router, &path, &query).await;
		assert_eq!(response.status(), StatusCode::CONFLICT);
		query["from_system"] = json!("Sol");
		let response = call(&router, &path, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
	}
}

#[tokio::test]
async fn an_estimate_is_authorized_and_checked_before_the_database_is() {
	let temp = Temp::new();
	let router = routes(&query_test_app(&temp), None);
	let query =
		json!({"bounds": {"low_ly": [15, -25, 15], "high_ly": [95, 55, 95]}, "size_class": "d"});
	for path in [API, DASHBOARD] {
		let path = format!("{path}/boxel-estimates");
		let refused = request(&path, "another-token-that-is-wrong", query.to_string());
		let response = router.clone().oneshot(refused).await.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		let invalid = json!({"boxel": "Wregoe AA-A h"});
		let response = call(&router, &path, &invalid).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST);
		let value = json_body(response).await;
		assert!(value["detail"].as_str().unwrap().contains("size_class"));
		// Without a database there is an error, not an estimate of nothing.
		let response = call(&router, &path, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(
			json_body(response).await["error"],
			"typed_galaxy_unavailable"
		);
	}
}

fn unlock(kind: &str, market: u64, time: &str, item: &str) -> Value {
	json!({"timestamp": time, "event": "TechnologyBroker", "BrokerType": kind, "MarketID": market,
		"ItemsUnlocked": [{"Name": item, "Name_Localised": "Synthetic item"}],
		"Commodities": [], "Materials": []})
}

/// A journal with the broker fixtures: station 1 had an old Guardian unlock and a
/// newer Human one, station 3 is Human, station 4 Guardian, and station 2 has
/// no reports.
fn brokers_app(temp: &Temp) -> App {
	let app = query_test_app(temp);
	record_journal(
		&app,
		&[
			unlock("guardian", 1, "2025-01-01T00:00:00Z", "Synthetic_Old"),
			unlock("human", 1, "2026-05-01T00:00:00Z", "Int_Engineered_FSD_V1"),
			unlock("human", 3, "2026-05-20T00:00:00Z", "Synthetic_Human"),
			unlock(
				"guardian",
				4,
				"2026-05-10T00:00:00Z",
				"Int_GuardianFSDBooster_Size1",
			),
		],
	)
	.unwrap();
	app
}

fn verified(station: &StationSearch, kind: search::BrokerType) -> Vec<i64> {
	let reports = station.broker_reports.as_ref().expect("reports");
	reports.verified(kind, chrono::Utc::now(), None)
}

#[tokio::test]
async fn station_searches_get_broker_reports_from_the_journal_only() {
	let temp = Temp::new();
	let app = brokers_app(&temp);
	let mut strict: StationSearch =
		serde_json::from_value(json!({"technology_broker_type": "guardian"})).unwrap();
	// Whatever a caller could have set is replaced.
	strict.broker_reports = Some(Arc::new(search::BrokerReports::default()));
	let coverage = add_brokers(Ok(&app), &mut strict, false)
		.await
		.unwrap()
		.unwrap();
	assert_eq!(verified(&strict, search::BrokerType::Guardian), [4]);
	assert_eq!(verified(&strict, search::BrokerType::Human), [1, 3]);
	assert_eq!(coverage["stations"], 3);
	assert_eq!(coverage["reports_may_be_missing"], false);
	let station = &strict.broker_reports.as_ref().unwrap().stations[&4];
	assert_eq!(
		station.observed_unlocks[0].item,
		"Int_GuardianFSDBooster_Size1"
	);

	let mut generic = StationSearch {
		services: vec!["technology_broker".into()],
		..StationSearch::default()
	};
	assert!(
		add_brokers(Ok(&app), &mut generic, true)
			.await
			.unwrap()
			.is_some()
	);
	assert!(generic.broker_reports.is_some(), "rows describe brokers");
	let mut market_station = StationSearch::default();
	assert_eq!(
		add_brokers(Ok(&app), &mut market_station, false)
			.await
			.unwrap(),
		None
	);
	assert!(market_station.broker_reports.is_none(), "nothing to read");
}

#[tokio::test]
async fn a_reset_journal_verifies_nothing() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	record_journal(
		&app,
		&[
			unlock("guardian", 4, "2026-05-10T00:00:00Z", "Synthetic"),
			json!({"timestamp": "2026-05-11T00:00:00Z", "event": "ClearSavedGame", "Name": "Synthetic"}),
		],
	)
	.unwrap();
	let mut strict: StationSearch =
		serde_json::from_value(json!({"technology_broker_type": "guardian"})).unwrap();
	add_brokers(Ok(&app), &mut strict, false).await.unwrap();
	assert_eq!(
		verified(&strict, search::BrokerType::Guardian),
		[] as [i64; 0]
	);
}

#[tokio::test]
async fn requests_cannot_carry_broker_evidence() {
	let temp = Temp::new();
	let router = routes(&brokers_app(&temp), None);
	let evidence = json!({"4": {"evidence": [{"type": "guardian", "source": "journal_unlock",
		"observed_at": "2026-05-10T00:00:00Z"}]}});
	for (kind, filter) in [
		(
			"stations",
			json!({"technology_broker_type": "guardian", "broker_reports": evidence}),
		),
		(
			"markets",
			json!({"commodity": "gold", "station": {"technology_broker_type": "guardian",
				"broker_reports": evidence}}),
		),
	] {
		let query = json!({"center": [0, 0, 0], "filter": filter});
		let response = call(&router, &format!("{API}/{kind}"), &query).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{kind}");
		let value = json_body(response).await;
		assert!(
			value["detail"].as_str().unwrap().contains("unknown field"),
			"{value}"
		);
	}
	for (kind, filter) in [
		("stations", json!({"max_broker_evidence_age_hours": -1})),
		(
			"markets",
			json!({"commodity": "gold", "station": {"technology_broker_type": "human",
				"max_broker_evidence_age_hours": -24}}),
		),
	] {
		let query = json!({"center": [0, 0, 0], "filter": filter});
		let response = call(&router, &format!("{API}/{kind}"), &query).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{kind}");
		let value = json_body(response).await;
		assert!(
			value["detail"].as_str().unwrap().contains("negative"),
			"{value}"
		);
	}
	for kind in ["guardian", "human"] {
		let query = json!({"center": [0, 0, 0], "filter": {"technology_broker_type": kind,
			"max_broker_evidence_age_hours": 720, "max_age_hours": 24}});
		let response = call(&router, &format!("{API}/stations"), &query).await;
		assert_eq!(
			response.status(),
			StatusCode::SERVICE_UNAVAILABLE,
			"valid, and needs the galaxy tables"
		);
	}
}

fn organic(kind: &str, address: u64, body: u64, genus: &str) -> Value {
	json!({"timestamp": "2026-05-10T00:00:00Z", "event": "ScanOrganic", "ScanType": kind,
		"Genus": genus, "Species": "$Synthetic_Name;", "SystemAddress": address, "Body": body})
}

const STRATUM: &str = "$Codex_Ent_Stratum_Genus_Name;";
const BACTERIUM: &str = "$Codex_Ent_Bacterial_Genus_Name;";

/// Body 2:5 has two analyses, one of them sold; 2:6 only a sample in progress.
fn organics_app(temp: &Temp) -> App {
	let app = query_test_app(temp);
	record_journal(
		&app,
		&[
			organic("Analyse", 2, 5, STRATUM),
			json!({"timestamp": "2026-05-10T01:00:00Z", "event": "SellOrganicData", "MarketID": 1,
				"BioData": [{"Genus": STRATUM, "Species": "$Synthetic_Name;", "Value": 1, "Bonus": 0}]}),
			organic("Analyse", 2, 5, BACTERIUM),
			organic("Sample", 2, 6, STRATUM),
		],
	)
	.unwrap();
	app
}

#[tokio::test]
async fn request_context_keeps_the_commander_selected_at_extraction() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let commanders: commanders::Commanders = app.clone().into();
	let galaxy = Galaxy::new(
		&commanders,
		None,
		crate::search_metrics::SearchMetrics::new(),
	);
	let original = commanders.choose(None).unwrap();
	let extract = |query: &str| {
		Request::get(format!("/v1/galaxy/search/bodies{query}"))
			.header(header::AUTHORIZATION, format!("Bearer {READER}"))
			.header("x-account-id", uuid::Uuid::new_v4().to_string())
			.body(Body::empty())
			.unwrap()
			.into_parts()
			.0
	};
	// The transport already authorizes the bearer; extraction itself does not
	// require an account or look at journal data.
	let context = RequestContext::from_request_parts(&mut extract(""), &galaxy)
		.await
		.unwrap();
	assert!(
		context.account.is_none(),
		"a reader bearer and header do not establish an account"
	);
	let mut added = commanders::Entry::from(app);
	added.id = edd_domain::CommanderId::new("another").unwrap();
	commanders.add(added);
	// The default has become ambiguous, but this request retains its original
	// selection, including the same Arc for lease identity and execution.
	assert!(Arc::ptr_eq(context.entry.as_ref().unwrap(), &original));
	context.require_explicit_choice().unwrap();
	let hide = json!({"center": [0, 0, 0], "filter": {"hide_completed": true}}).to_string();
	let refused = search_for(
		&galaxy,
		Wanted::Near(SearchKind::Bodies),
		&context,
		hide.as_bytes(),
		None,
		None,
	)
	.await;
	assert_eq!(
		refused.unwrap_err().1.0["error"],
		"typed_galaxy_unavailable",
		"the search reads the journal of that commander, and does not choose again"
	);
	let ambiguous = RequestContext::from_request_parts(&mut extract(""), &galaxy)
		.await
		.unwrap();
	assert!(ambiguous.entry.is_err());
	ambiguous.require_explicit_choice().unwrap();
	let invalid = RequestContext::from_request_parts(&mut extract("?commander=missing"), &galaxy)
		.await
		.unwrap();
	assert_eq!(
		invalid.require_explicit_choice().unwrap_err().0,
		StatusCode::NOT_FOUND
	);
	let explicit = RequestContext::from_request_parts(&mut extract("?commander=another"), &galaxy)
		.await
		.unwrap();
	assert_eq!(explicit.entry.unwrap().id.as_str(), "another");
}

#[tokio::test]
async fn only_a_search_that_hides_finished_bodies_reads_the_analyses() {
	let temp = Temp::new();
	let app = organics_app(&temp);
	let hide: BodySearch = serde_json::from_value(json!({"hide_completed": true})).unwrap();
	let resolved = resolve_analyses(Ok(&app), &hide).await.unwrap();
	let analyzed = resolved.analyses().unwrap();
	assert_eq!(
		analyzed.bodies,
		[((2, 5), [104, 120].into())].into(),
		"analyses count after a sale; samples do not"
	);
	assert_eq!(analyzed.coverage["bodies"], 1);
	assert_eq!(analyzed.coverage["analyses_may_be_missing"], false);

	let unavailable = fail(FailureKind::Unavailable, "commander_unavailable");
	let plain = resolve_analyses(Err(unavailable), &BodySearch::default())
		.await
		.unwrap();
	assert!(plain.analyses().is_none(), "nothing private to read");
	let refused = resolve_analyses(Err(unavailable), &hide).await.unwrap_err();
	assert_eq!(refused.0, StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(refused.1.0["error"], "commander_unavailable");
}

#[tokio::test]
async fn a_reset_journal_hides_nothing() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	record_journal(
		&app,
		&[
			organic("Analyse", 2, 5, STRATUM),
			json!({"timestamp": "2026-05-11T00:00:00Z", "event": "NewCommander", "Name": "Synthetic"}),
		],
	)
	.unwrap();
	let hide: BodySearch = serde_json::from_value(json!({"hide_completed": true})).unwrap();
	let resolved = resolve_analyses(Ok(&app), &hide).await.unwrap();
	assert!(resolved.analyses().unwrap().bodies.is_empty());
}

#[tokio::test]
async fn a_personal_body_search_checks_authorization_and_requires_the_index() {
	let temp = Temp::new();
	let app = organics_app(&temp);
	app.store.lock().unwrap().received_through += 1;
	let router = routes(&app, None);
	for path in [API, DASHBOARD] {
		let uri = format!("{path}/bodies");
		let query = json!({"center": [0, 0, 0], "filter": {"hide_completed": true}});
		let unauthorized = router
			.clone()
			.oneshot(request(&uri, "wrong-token", query.to_string()))
			.await
			.unwrap();
		assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
		let response = call(&router, &uri, &query).await;
		assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(
			json_body(response).await["error"],
			"journal_index_rebuilding"
		);
		let plain = call(&router, &uri, &json!({"center": [0, 0, 0]})).await;
		assert_eq!(json_body(plain).await["error"], "typed_galaxy_unavailable");
	}
}

#[tokio::test]
async fn requests_cannot_carry_analyses() {
	let temp = Temp::new();
	let router = routes(&organics_app(&temp), None);
	for path in [API, DASHBOARD] {
		let query = json!({"center": [0, 0, 0], "filter": {"hide_completed": true,
			"analyzed_genera": {"bodies": {"2:6": [120]}}}});
		let response = call(&router, &format!("{path}/bodies"), &query).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
		let value = json_body(response).await;
		assert!(
			value["detail"].as_str().unwrap().contains("unknown field"),
			"{value}"
		);
		let query = json!({"center": [0, 0, 0], "filter": {"hide_completed": true,
			"signals": [{"name": "stratum"}]}});
		let response = call(&router, &format!("{path}/bodies"), &query).await;
		assert_eq!(
			response.status(),
			StatusCode::SERVICE_UNAVAILABLE,
			"valid, and needs the galaxy tables"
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
		(
			"http://eddington.local:8733",
			StatusCode::SERVICE_UNAVAILABLE,
		),
	] {
		let request = Request::post(format!("{DASHBOARD}/bodies"))
			.header(header::HOST, "eddington.local:8733")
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
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql("CREATE ROLE typed_reader LOGIN")
		.execute(&mut db)
		.await?;
	edd_galaxy::grant_reader(&mut db, "typed_reader").await?;
	let options = database.options().options([("lock_timeout", "0")]);
	let pool = GalaxyReader::with_options(options.username("typed_reader"), false);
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
	let invalid = json!({"center":[0,0,0],"filter":{"hours":0}});
	let response = call(&router, &format!("{API}/changes"), &invalid).await;
	assert_eq!(response.status(), StatusCode::BAD_REQUEST);
	assert_eq!(
		json_body(response).await,
		json!({"error":"refused","detail":"ask for 1 to 87600 hours"})
	);
	opportunities(&router).await;
	boxel_gaps(&router).await;
	boxel_estimates(&router).await;
	routes_to_a_system(&router).await;
	valuable_bodies(&router, &mut writer).await?;
	names_by_their_start(&router).await;
	finished_bodies(&database, &mut writer).await?;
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

/// A search leaves out a body that the commander's journal says is finished, and
/// tells how far that journal goes. A plain search does neither.
async fn finished_bodies(database: &IsolatedDatabase, writer: &mut Writer) -> anyhow::Result<()> {
	let at = "2026-01-02T00:00:00Z";
	let body = |id: u64| {
		json!({"id64": (id << 55) + 2, "bodyId": id, "name": format!("Synthetic {id}"),
			"type": "Planet", "subType": "Rocky body", "isLandable": true, "updateTime": at,
			"signals": {"signals": {"$SAA_SignalType_Biological;": 1}, "genuses": [STRATUM],
				"updateTime": at}})
	};
	let record = json!({
		"id64": 2, "name": "Synthetic", "date": at, "coords": {"x": 0, "y": 0, "z": 50},
		"bodies": [body(5), body(6)],
	});
	writer
		.reports(vec![spansh::read(record.to_string().as_bytes())?])
		.await?;
	let temp = Temp::new();
	let options = database.options().username("typed_reader");
	let reader = GalaxyReader::with_options(options, false);
	let router = routes(&organics_app(&temp), Some(reader));
	for path in [API, DASHBOARD] {
		for (hide, expected) in [
			(false, vec!["Synthetic 5", "Synthetic 6"]),
			(true, vec!["Synthetic 6"]),
		] {
			let query = json!({"center": [0, 0, 50], "radius_ly": 1,
				"filter": {"signals": [{"name": "stratum"}], "hide_completed": hide}});
			let response = call(&router, &format!("{path}/bodies"), &query).await;
			assert_eq!(response.status(), StatusCode::OK, "{path} {hide}");
			let value = json_body(response).await;
			assert_eq!(value["search_complete"], true, "{value}");
			let rows = value["rows"].as_array().unwrap();
			let names: Vec<_> = rows.iter().map(|row| &row["name"]).collect();
			assert_eq!(names, expected, "{path} {hide}: {value}");
			let coverage = value.get("analyzed_genera_reports");
			assert_eq!(coverage.is_some(), hide, "{value}");
			if let Some(coverage) = coverage {
				assert_eq!(coverage["bodies"], 1, "{coverage}");
				assert_eq!(coverage["analyses_may_be_missing"], false, "{coverage}");
			}
		}
	}
	Ok(())
}

/// The dashboard's search bar looks up names, and tools have no such route.
async fn names_by_their_start(router: &Router) {
	let path = format!("{DASHBOARD}/names");
	for (query, station, body) in [
		(json!({"prefix": "po"}), json!("7"), Value::Null),
		(
			json!({"prefix": "sol 6", "limit": 1}),
			Value::Null,
			json!("Sol 6"),
		),
	] {
		let response = call(router, &path, &query).await;
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		let value = json_body(response).await;
		assert_eq!(value["stations"][0]["id"], station, "{value}");
		assert_eq!(value["bodies"][0]["name"], body, "{value}");
		assert_eq!(value["search_complete"], true);
	}
	for invalid in [
		json!({"prefix": "p"}),
		json!({"prefix": "port", "limit": 21}),
		json!({"prefix": "port", "commander": "other"}),
	] {
		let response = call(router, &path, &invalid).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid}");
	}
	let tools = call(router, &format!("{API}/names"), &json!({"prefix": "po"})).await;
	assert_eq!(tools.status(), StatusCode::NOT_FOUND);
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
			"hotspots",
			json!({"center": [0, 0, 0], "filter": {"mineral": "platinum", "sell_radius_ly": 20}}),
			"/rings",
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
		("colonies", query.clone(), "/rows", json!([])),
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
		if kind == "carrier-materials" {
			assert_carrier_wire(&value);
		}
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

fn assert_carrier_wire(value: &Value) {
	assert_eq!(value["search_complete"], true);
	assert_eq!(value["center_ly"], json!([0.0, 0.0, 0.0]));
	assert!(value["center_context"].is_object());
	assert!(value["searched_radius_ly"].is_number());
	assert!(value.get("continuation").is_none());
}

async fn opportunities(router: &Router) {
	let path = format!("{API}/opportunities");
	let query = json!({"center": [0, 0, 0], "filter": {"support": {"superpowers": ["empire"]}}});
	let response = call(router, &path, &query).await;
	assert_eq!(response.status(), StatusCode::OK);
	let value = json_body(response).await;
	assert_eq!(
		(&value["rows"], &value["search_complete"]),
		(&json!([]), &json!(true))
	);
	assert!(value["powerplay_cycle"]["ends_at"].is_string(), "{value}");
	// It says nothing without somebody to help.
	let response = call(router, &path, &json!({"center": [0, 0, 0]})).await;
	assert_eq!(response.status(), StatusCode::BAD_REQUEST);
	let value = json_body(response).await;
	assert!(
		value["detail"].as_str().unwrap().contains("at least one"),
		"{value}"
	);
}

async fn boxel_gaps(router: &Router) {
	for path in [API, DASHBOARD] {
		let path = format!("{path}/boxel-gaps");
		for (query, pointer, expected) in [
			// Sol has number 0, so nothing is missing below it.
			(
				json!({"boxel": "Sol"}),
				"/boxels/0/evidence/highest_number",
				json!(0),
			),
			(
				json!({"bounds": {"low_ly": [-1, -1, -1], "high_ly": [1, 1, 1]}}),
				"/finished/known_systems",
				json!(1),
			),
		] {
			let response = call(router, &path, &query).await;
			assert_eq!(response.status(), StatusCode::OK, "{query}");
			let value = json_body(response).await;
			assert_eq!(value.pointer(pointer), Some(&expected), "{value}");
			let limited = if query.get("bounds").is_some() {
				json!(["g", "h"])
			} else {
				json!([])
			};
			assert_eq!(value["limited_size_classes"], limited, "{value}");
			assert_eq!(value["search_complete"], limited == json!([]), "{value}");
		}
		for (query, hint) in [
			(json!({}), "either boxel or bounds"),
			(json!({"boxel": "Nowhere"}), "Wregoe AA-A h"),
			(json!({"boxel": "Sol", "size_classes": ["z"]}), "unknown"),
		] {
			let response = call(router, &path, &query).await;
			assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
			let value = json_body(response).await;
			assert!(value["detail"].as_str().unwrap().contains(hint), "{value}");
		}
	}
}

async fn boxel_estimates(router: &Router) {
	let around = |low: i32, high: i32, class: &str| json!({"bounds": {"low_ly": [low, low, low], "high_ly": [high, high, high]}, "size_class": class});
	for path in [API, DASHBOARD] {
		let path = format!("{path}/boxel-estimates");
		// Sol alone does not say how many systems are missing around it.
		let response = call(router, &path, &around(-1, 1, "d")).await;
		assert_eq!(response.status(), StatusCode::OK);
		let value = json_body(response).await;
		assert_eq!(value["totals"]["insufficient"], 1, "{value}");
		assert_eq!(value["boxels"][0]["state"], "insufficient");
		assert_eq!(value["boxels"][0]["known_systems"], 1);
		assert!(value["boxels"][0]["first_address"].is_string());
		assert!(value["read_at"].is_string());
		for (query, hint) in [
			(around(-1, 1, "z"), "a to h"),
			(around(1, 1, "d"), "longer than 0"),
			(around(-5_000, 5_000, "d"), "at most 512 boxels"),
		] {
			let response = call(router, &path, &query).await;
			assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
			let value = json_body(response).await;
			assert!(value["detail"].as_str().unwrap().contains(hint), "{value}");
		}
	}
}

async fn routes_to_a_system(router: &Router) {
	for path in [API, DASHBOARD] {
		let path = format!("{path}/route");
		// The commander is in a system that the catalog doesn't have.
		let query = json!({"to_system": "sol", "rules": {"jump_range_ly": 40}});
		let response = call(router, &path, &query).await;
		assert_eq!(response.status(), StatusCode::OK);
		let value = json_body(response).await;
		assert_eq!(value["status"], "found", "{value}");
		assert_eq!(
			(&value["jumps"], &value["is_fewest"]),
			(&json!(1), &json!(true))
		);
		assert_eq!(value["start_context"]["kind"], "last_confirmed_commander");
		assert_eq!(value["stops"][0]["name"], Value::Null);
		assert_eq!(value["stops"][0]["position_ly"], json!([30.0, 4.0, 0.0]));
		assert_eq!(value["stops"][1]["name"], "Sol");
		assert_eq!(value["stops"][1]["address"], "10477373803");
		// Nothing is known on the way, which is not to say that nothing is there.
		let query = json!({"to_system": "Sol", "rules": {"jump_range_ly": 20}});
		let value = json_body(call(router, &path, &query).await).await;
		assert_eq!(value["status"], "not_found_in_corridor", "{value}");
		assert_eq!(
			(&value["stops"], &value["cut_off"]),
			(&json!([]), &json!("start"))
		);
		assert_eq!(value["fewest_possible_jumps"], 2);
		let query =
			json!({"from_system": "Sol", "to_system": "Sol", "rules": {"jump_range_ly": 20}});
		let value = json_body(call(router, &path, &query).await).await;
		assert_eq!(
			(&value["jumps"], &value["start_context"]["kind"]),
			(&json!(0), &json!("system"))
		);
		for (query, hint) in [
			(json!({"to_system": "Sol"}), "rules"),
			(
				json!({"to_system": "Nowhere", "rules": {"jump_range_ly": 20}}),
				"unknown system",
			),
			(
				json!({"to_system": "Sol", "rules": {"jump_range_ly": 0}}),
				"1 to 500",
			),
			(
				json!({"to_system": "Sol", "rules": {"jump_range_ly": 9, "speed": 1}}),
				"speed",
			),
		] {
			let response = call(router, &path, &query).await;
			assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
			let value = json_body(response).await;
			assert!(value["detail"].as_str().unwrap().contains(hint), "{value}");
		}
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
			"GRANT UPDATE ON galaxy.system TO typed_reader",
			"REVOKE UPDATE ON galaxy.system FROM typed_reader",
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
			let router = routes(app, Some(GalaxyReader::with_options(options, false)));
			let response = call(&router, &format!("{API}/systems"), query).await;
			assert_eq!(response.status(), expected, "{sql}");
		}
	}
	Ok(())
}

#[tokio::test]
async fn typed_search_failures_preserve_public_status_and_meter() {
	let meter = measure::Meter::default();
	let (status, Json(body)) = meter
		.scope(async {
			failure(SearchError::Refused(Refused(
				"ask for 1 to 87600 hours".into(),
			)))
		})
		.await;
	assert_eq!(status, StatusCode::BAD_REQUEST);
	assert_eq!(
		body,
		json!({"error":"refused","detail":"ask for 1 to 87600 hours"})
	);
	assert_eq!(meter.work().failure(), None);

	for (cause, code, stop) in [
		(
			anyhow::Error::new(sqlx::Error::PoolTimedOut).context("private detail"),
			"galaxy_query_busy",
			measure::Stop::PoolTimeout,
		),
		(
			anyhow::anyhow!("private detail"),
			"galaxy_query_unavailable",
			measure::Stop::UnexpectedError,
		),
	] {
		let meter = measure::Meter::default();
		let (status, Json(body)) = meter
			.scope(async { failure(SearchError::Execution(cause)) })
			.await;
		assert_eq!(
			(status, body),
			(StatusCode::SERVICE_UNAVAILABLE, json!({"error":code}))
		);
		assert_eq!(meter.work().failure(), Some(stop));
	}
}

async fn failures_are_told_apart(db: &mut sqlx::PgConnection) -> anyhow::Result<()> {
	sqlx::query("SET statement_timeout='20ms'")
		.execute(&mut *db)
		.await?;
	for (sql, code) in [
		("SELECT pg_sleep(5)", "galaxy_query_timeout"),
		("SELECT missing_column", "galaxy_query_unavailable"),
	] {
		let error = sqlx::query(sql).execute(&mut *db).await.unwrap_err();
		let error = anyhow::Error::new(error).context("private query details");
		let (status, Json(body)) = query_failure(&error);
		assert_eq!(
			(status, body),
			(StatusCode::SERVICE_UNAVAILABLE, json!({"error": code}))
		);
		let (status, Json(body)) = failure(SearchError::Execution(error));
		assert_eq!(
			(status, body),
			(StatusCode::SERVICE_UNAVAILABLE, json!({"error": code}))
		);
	}
	let (_, Json(body)) = query_failure(&sqlx::Error::PoolTimedOut.into());
	assert_eq!(body, json!({"error": "galaxy_query_busy"}));
	Ok(())
}

#[test]
fn shadow_pilot_only_accepts_explicit_bounded_systems_walks() {
	use crate::search_metrics::SearchMetrics;
	use search::governor::{Limits, Shadow};
	assert!(eligible_for_shadow(br#"{"center":[0,0,0],"radius_ly":50}"#));
	for body in [
		json!({"center":[0,0,0]}),
		json!({"near_system":"Sol","radius_ly":50}),
		json!({"radius_ly":50}),
		json!({"center":[0,0,0],"radius_ly":-1}),
		json!({"center":[0,0,0],"radius_ly":50,"filter":{"name_prefix":"S"}}),
	] {
		assert!(!eligible_for_shadow(body.to_string().as_bytes()));
	}
	let account = uuid::Uuid::new_v4();
	assert!(
		SearchMetrics::default()
			.systems_observer(account, || panic!(
				"disabled policy must not inspect the request"
			))
			.is_none()
	);
	let shadow = Shadow::new(Limits {
		account_capacity_ms: 10,
		global_capacity_ms: 100,
		account_refill_ms_per_second: 10,
		global_refill_ms_per_second: 100,
		cost_per_cell_ms: 1,
		account_concurrency: 1,
		global_concurrency: 2,
		accounts: 2,
		receipts: 2,
		pressure_after_pool_wait: Duration::from_millis(50),
	})
	.unwrap();
	let metrics = SearchMetrics::new().with_shadow(shadow.clone());
	drop(metrics.systems_observer(account, || true).unwrap());
	assert_eq!(shadow.report().operations, 0);
}

#[test]
fn a_confirmed_center_has_the_system_and_its_evidence() {
	use crate::galaxy::center_of;
	let location =
		json!({"star_pos_ly": [1.5, -2, 3], "system_address": "10477373803", "system": "Sol"});
	let context = json!({"confirmed_location": location, "transport_gap": false});
	let center = center_of(&context).unwrap();
	assert_eq!(center.position_ly, [1.5, -2.0, 3.0]);
	assert_eq!(center.address.unwrap().to_string(), "10477373803");
	assert_eq!(
		center.evidence,
		json!({"kind": "last_confirmed_commander", "location": location, "transport_gap": false})
	);
	// A search needs only the position, but a route begins in a system.
	let nameless = json!({"confirmed_location": {"star_pos_ly": [0, 0, 0]}});
	assert_eq!(center_of(&nameless).unwrap().address, None);
	for context in [
		json!({}),
		json!({"confirmed_location": null}),
		json!({"confirmed_location": {"system_address": "10477373803"}}),
		json!({"confirmed_location": {"star_pos_ly": [0, 0]}}),
	] {
		let (status, Json(body)) = center_of(&context).unwrap_err();
		assert_eq!(status, StatusCode::CONFLICT, "{context}");
		let error = body["error"].as_str().unwrap();
		assert!(error.starts_with("center_unavailable"), "{error}");
	}
}
