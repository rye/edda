//! Opt-in public supply for construction hauls and per-requirement sources.
use super::*;
use crate::{
	Store, store_reads,
	tests::{Temp, batch, rec},
};
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use edd_domain::CommanderId;
use edd_events::Hub;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const READER: &str = "synthetic-reader-audience-token";
const COLLECTOR: &str = "synthetic-collector-audience-token";
const HAUL: &str = "/v1/commander/construction/haul";
const SOURCES: &str = "/v1/commander/construction/sources";

fn depot_router(temp: &Temp, galaxy: Option<crate::database::GalaxyReader>) -> Router {
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	store.ingest(batch(vec![
		rec(1, r#"{"event":"Docked","MarketID":42,"StationName":"Depot","StarSystem":"Depot System","SystemAddress":7}"#),
		rec(2, r#"{"event":"ColonisationConstructionDepot","MarketID":42,"timestamp":"2026-10-31T22:00:00Z","ResourcesRequired":[{"Name":"steel","RequiredAmount":20,"ProvidedAmount":5},{"Name":"titanium","RequiredAmount":9,"ProvidedAmount":0}]}"#),
	])).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(COLLECTOR, READER, None, false).unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(2),
		shutdown,
	};
	routes(temp.0.join("companion"), &app, galaxy)
		.unwrap()
		.routes
}

async fn upload_market(router: &Router) {
	let timestamp: chrono::DateTime<chrono::Utc> = std::time::SystemTime::now().into();
	let content = json!({
		"MarketID":u64::MAX, "StationName":"Supply", "StarSystem":"Synthetic",
		"timestamp":timestamp.to_rfc3339(),
		"Items":[{"Name":"$STEEL_NAME;","Stock":12,"BuyPrice":1}]
	})
	.to_string();
	let snapshot = CompanionSnapshot {
		schema_version: 1,
		collector_id: "collector".into(),
		name: "Market.json".into(),
		captured_at_unix: 1,
		sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
		content,
	};
	let upload = Request::post("/v1/collector/files")
		.header("authorization", format!("Bearer {COLLECTOR}"))
		.header("content-type", "application/json")
		.body(Body::from(serde_json::to_vec(&snapshot).unwrap()))
		.unwrap();
	assert_eq!(
		router.clone().oneshot(upload).await.unwrap().status(),
		StatusCode::OK
	);
}

async fn get(router: &Router, path: &str, token: &str) -> (StatusCode, Value) {
	let response = router
		.clone()
		.oneshot(
			Request::get(path)
				.header("authorization", format!("Bearer {token}"))
				.body(Body::empty())
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(response.headers()["cache-control"], "no-store", "{path}");
	let status = response.status();
	let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
	(status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn public_supply_is_opt_in_private_only_and_labeled_without_a_galaxy() {
	let temp = Temp::new();
	let router = depot_router(&temp, None);
	upload_market(&router).await;

	for path in [
		format!("{HAUL}?cargo_capacity=10&public_supply=true"),
		format!("{SOURCES}?market_id=42"),
	] {
		for token in [COLLECTOR, "unrecognized"] {
			assert_eq!(get(&router, &path, token).await.0, StatusCode::UNAUTHORIZED);
		}
	}
	for path in [
		format!("{HAUL}?cargo_capacity=10&min_pad=large"),
		format!("{HAUL}?cargo_capacity=10&public_supply=false&radius_ly=10"),
		format!("{HAUL}?cargo_capacity=10&public_supply=true&radius_ly=900"),
		format!("{HAUL}?cargo_capacity=10&public_supply=true&min_pad=huge"),
		format!("{SOURCES}?limit=11"),
		format!("{SOURCES}?cargo_capacity=10"),
		format!("{SOURCES}?market_id=42&station_name=Depot"),
	] {
		assert_eq!(
			get(&router, &path, READER).await.0,
			StatusCode::BAD_REQUEST,
			"{path}"
		);
	}

	let (status, default) = get(&router, &format!("{HAUL}?cargo_capacity=10"), READER).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(default["total_units"], 10);
	assert!(default.get("public_supply").is_none());
	assert!(default["market"].get("source").is_none());

	let (status, public) = get(
		&router,
		&format!("{HAUL}?cargo_capacity=10&public_supply=true"),
		READER,
	)
	.await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(public["status"], "ok");
	assert_eq!(public["market"]["source"], "private_snapshot");
	assert_eq!(public["load"], default["load"]);
	assert_eq!(public["public_supply"]["status"], "unavailable");
	assert_eq!(public["public_supply"]["reason"], "galaxy_not_configured");
	assert_eq!(public["requirements"][0]["status"], "supplied");
	assert_eq!(public["requirements"][1]["commodity"], "titanium");
	assert_eq!(public["requirements"][1]["status"], "incomplete_evidence");

	// A pad filter that cannot be checked never promises a private market.
	let (_, filtered) = get(
		&router,
		&format!("{HAUL}?cargo_capacity=10&public_supply=true&min_pad=large"),
		READER,
	)
	.await;
	assert_eq!(filtered["status"], "no_eligible_market");
	assert_eq!(filtered["load"], json!([]));
	assert_eq!(filtered["market_summaries"][0]["reason"], "dock_unverified");

	let (status, sources) = get(&router, &format!("{SOURCES}?commodity=steel"), READER).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(sources["status"], "ok");
	assert_eq!(sources["commodity_match"], true);
	let steel = &sources["requirements"][0];
	assert_eq!(steel["private"][0]["source"], "private_snapshot");
	assert_eq!(steel["private"][0]["up_to_units"], 12);
	assert_eq!(steel["public"], json!([]));
	assert_eq!(sources["public_supply"]["status"], "unavailable");

	let (_, unmatched) = get(&router, &format!("{SOURCES}?commodity=gold"), READER).await;
	assert_eq!(unmatched["commodity_match"], false);
	assert_eq!(unmatched["requirements"], json!([]));
	assert_eq!(unmatched["public_supply"]["status"], "not_needed");
	let (_, missing) = get(&router, &format!("{SOURCES}?market_id=43"), READER).await;
	assert_eq!(missing["status"], "no_report");
	assert_eq!(missing["requirements"], json!([]));
}

/// Runs the opt-in public mode against the typed tables. It needs an
/// isolated PostgreSQL server.
#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn public_markets_near_the_depot_respect_pad_and_source_labels() -> anyhow::Result<()> {
	use edd_galaxy_model::spansh;
	use edd_test_support::IsolatedPostgres;

	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql("CREATE ROLE construction_reader LOGIN")
		.execute(&mut db)
		.await?;
	edd_galaxy::grant_reader(&mut db, "construction_reader").await?;
	edd_galaxy_store::install(&mut db).await?;
	sqlx::raw_sql(
		"GRANT USAGE ON SCHEMA galaxy TO construction_reader;
		GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO construction_reader",
	)
	.execute(&mut db)
	.await?;
	let now = chrono::Utc::now();
	let recent = (now - chrono::TimeDelta::minutes(10)).to_rfc3339();
	let station = |id: u64, name: &str, pads: Value, steel: i32| {
		json!({
			"id": id, "name": name, "type": "Outpost", "updateTime": recent,
			"distanceToArrival": 50.0, "landingPads": pads,
			"market": {"updateTime": recent, "commodities": [{
				"symbol": "Steel", "buyPrice": 100, "sellPrice": 90, "supply": steel, "demand": 0,
			}]},
		})
	};
	let system = json!({
		"id64": 7, "name": "Depot System", "date": recent,
		"coords": {"x": 0, "y": 0, "z": 0},
		"stations": [
			station(42, "Depot", json!({"small": 1, "medium": 0, "large": 0}), 0),
			station(43, "Small Port", json!({"small": 2, "medium": 1, "large": 0}), 100),
			station(44, "Large Port", json!({"small": 2, "medium": 2, "large": 1}), 6),
		],
	});
	edd_galaxy_store::Writer::new(database.connect().await?)
		.await?
		.reports(vec![spansh::read(system.to_string().as_bytes())?])
		.await?;
	let pool = crate::database::GalaxyReader::with_options(
		database.options().username("construction_reader"),
		false,
	);
	let temp = Temp::new();
	check_depot_system_fallback(&pool).await?;
	let router = depot_router(&temp, Some(pool));
	upload_market(&router).await;

	let (status, haul) = get(
		&router,
		&format!("{HAUL}?cargo_capacity=50&public_supply=true"),
		READER,
	)
	.await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(haul["public_supply"]["status"], "searched", "{haul}");
	assert_eq!(haul["public_supply"]["center"]["source"], "public_station");
	assert_eq!(haul["market"]["source"], "public_market");
	assert_eq!(haul["market"]["market_id"], "43");
	assert_eq!(haul["total_units"], 15, "remaining demand bounds the load");
	assert_eq!(haul["requirements"][0]["public_candidates"], 2);
	assert_eq!(haul["requirements"][0]["private_candidates"], 1);
	assert_eq!(haul["requirements"][1]["status"], "no_known_supply");

	let (_, large) = get(
		&router,
		&format!("{HAUL}?cargo_capacity=50&public_supply=true&min_pad=large"),
		READER,
	)
	.await;
	assert_eq!(large["market"]["market_id"], "44");
	assert_eq!(large["total_units"], 6);
	assert_eq!(large["requirements"][0]["public_candidates"], 1);
	// The private snapshot's market is in no public report, so its pad is unknown.
	assert!(
		large["market_summaries"]
			.as_array()
			.unwrap()
			.iter()
			.any(|summary| summary["reason"] == "dock_unverified")
	);

	let (_, sources) = get(&router, &format!("{SOURCES}?min_pad=large"), READER).await;
	let public = sources["requirements"][0]["public"].as_array().unwrap();
	assert_eq!(public.len(), 1);
	assert_eq!(public[0]["market_id"], "44");
	assert_eq!(public[0]["largest_pad"], "large");
	assert!(public[0]["observed_at"].is_string());
	pg.stop().await?;
	Ok(())
}

async fn check_depot_system_fallback(pool: &crate::database::GalaxyReader) -> anyhow::Result<()> {
	// No public station for this depot. Resolve its docked system by address.
	let depot = construction_haul::Depot::from_view(json!({
		"site":{"market_id":"999","identity":{"system_address":"7"}},
		"snapshot":{"resources":[{"name":"steel","display_name":"Steel","remaining":15}]}
	}))?;
	let (context, markets) = construction_haul::gather(
		Some(pool.clone()),
		&depot,
		&mut [],
		construction_haul::PublicOptions::new(None, None, None, 10),
		construction_haul::Limits {
			cargo_capacity: 50,
			max_market_age_seconds: 3600,
		},
	)
	.await;
	assert_eq!(context.render()["center"]["source"], "depot_system");
	assert_eq!(markets.len(), 2);
	Ok(())
}
