//! Routes and public reports of the same systems, in both orders of arrival.
use super::*;
use crate::{
	App,
	tests::{Temp, query_test_app, typed_galaxy},
};
use axum::{
	Router,
	body::{Body, to_bytes},
	http::{Request, StatusCode},
};
use chrono::TimeDelta;
use edd_galaxy_model::{eddn, names::address_of};
use edd_galaxy_search::{CatalogEntry, CatalogState};
use edd_journal_protocol::CompanionSnapshot;
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tower::ServiceExt;

const COLLECTOR: &str = "synthetic-collector-audience-token";
const READER: &str = "synthetic-reader-audience-token";
const PATH: &str = "/v1/commander/routes/reconnaissance";
pub(crate) const PLACE: [f64; 3] = [-251.25, 130.75, 294.6875];

/// A generated name, which gives its system an address and a place.
pub(crate) fn name(number: u32) -> String {
	format!("Col 359 Sector IL-V c3-{number}")
}

pub(crate) fn address(number: u32) -> u64 {
	address_of(&name(number)).unwrap().to_i64().unsigned_abs()
}

/// `NavRoute.json` through these addresses.
pub(crate) fn plotted(timestamp: &str, addresses: &[u64]) -> String {
	let route: Vec<_> = addresses
		.iter()
		.map(|address| {
			let number = (0..20).find(|number| self::address(*number) == *address);
			let name = number.map_or_else(|| format!("Synthetic {address}"), name);
			json!({"StarSystem": name, "SystemAddress": address, "StarPos": PLACE, "StarClass": "K"})
		})
		.collect();
	json!({"timestamp": timestamp, "event": "NavRoute", "Route": route}).to_string()
}

pub(crate) fn snapshot(content: &str, captured_at_unix: u64) -> CompanionSnapshot {
	CompanionSnapshot {
		schema_version: 1,
		collector_id: "collector".into(),
		name: "NavRoute.json".into(),
		captured_at_unix,
		sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
		content: content.into(),
	}
}

async fn upload(router: &Router, timestamp: DateTime<Utc>, addresses: &[u64]) {
	let content = plotted(&timestamp.to_rfc3339(), addresses);
	let snapshot = snapshot(&content, crate::now());
	let request = Request::post("/v1/collector/files")
		.header("authorization", format!("Bearer {COLLECTOR}"))
		.header("content-type", "application/json")
		.body(Body::from(serde_json::to_vec(&snapshot).unwrap()))
		.unwrap();
	let status = router.clone().oneshot(request).await.unwrap().status();
	assert_eq!(status, StatusCode::OK);
}

async fn get(router: &Router, token: &str, query: &str) -> (StatusCode, Value) {
	let request = Request::get(format!("{PATH}{query}"))
		.header("authorization", format!("Bearer {token}"))
		.body(Body::empty())
		.unwrap();
	let response = router.clone().oneshot(request).await.unwrap();
	assert_eq!(response.headers()["cache-control"], "no-store");
	let status = response.status();
	let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
	(status, serde_json::from_slice(&body).unwrap())
}

/// The current route, once its systems are looked up in the background.
async fn checked(router: &Router) -> Value {
	for _ in 0..200 {
		let (status, answer) = get(router, READER, "").await;
		assert_eq!(status, StatusCode::OK);
		if answer["baseline"]["status"] == "complete" {
			return answer;
		}
		tokio::time::sleep(Duration::from_millis(25)).await;
	}
	panic!("the route was not looked up");
}

fn classes(answer: &Value) -> Vec<&str> {
	let waypoints = answer["page"]["rows"].as_array().unwrap().iter();
	waypoints.map(|at| at["class"].as_str().unwrap()).collect()
}

fn app(temp: &Temp, galaxy: Option<GalaxyReader>) -> (App, Router) {
	let app = query_test_app(temp);
	let companion = crate::companion::routes(temp.0.join("companion"), &app, galaxy).unwrap();
	(app, companion.routes)
}

/// The message that a program sends when a route is plotted.
pub(crate) fn public_route(numbers: &[u32]) -> eddn::Message {
	let stops: Vec<_> = numbers
		.iter()
		.map(|number| {
			json!({"StarSystem": name(*number), "SystemAddress": address(*number),
				"StarPos": PLACE, "StarClass": "K"})
		})
		.collect();
	message(
		"navroute/1",
		&json!({"timestamp": Utc::now().to_rfc3339(), "Route": stops}),
	)
}

pub(crate) fn message(schema: &str, content: &Value) -> eddn::Message {
	let envelope = json!({"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
		"header": {"gameversion": "4.5.0.0", "uploaderID": "example"}, "message": content});
	eddn::read(envelope.to_string().as_bytes()).unwrap()
}

/// A visit that counts the bodies.
pub(crate) fn honk(number: u32, at: DateTime<Utc>) -> eddn::Message {
	message(
		"fssdiscoveryscan/1",
		&json!({"timestamp": at.to_rfc3339(), "StarSystem": name(number), "SystemAddress": address(number),
			"StarPos": PLACE, "BodyCount": 7, "NonBodyCount": 0}),
	)
}

pub(crate) struct Catalog {
	pub(crate) pg: IsolatedPostgres,
	db: sqlx::PgConnection,
	pub(crate) writer: edd_galaxy_store::Writer,
	pub(crate) reader: GalaxyReader,
}

/// 1 is surveyed to its count and 2 lacks bodies. Nobody reported any other.
pub(crate) async fn catalog() -> anyhow::Result<Catalog> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::query("CREATE ROLE route_reader LOGIN")
		.execute(&mut db)
		.await?;
	let at = "2025-06-01T00:00:00Z";
	let system = |number, total| {
		json!({"id64": address(number), "name": name(number), "date": at, "bodyCount": total,
			"coords": {"x": PLACE[0], "y": PLACE[1], "z": PLACE[2]},
			"bodies": [{"id64": address(number), "bodyId": 0, "name": name(number), "type": "Star",
				"subType": "K (Yellow-Orange) Star", "updateTime": at}]})
	};
	typed_galaxy(
		&mut db,
		database.connect().await?,
		"route_reader",
		&[system(1, 1), system(2, 9)],
	)
	.await?;
	// Both stars were scanned then. A whole dump was stored long ago.
	sqlx::query("UPDATE galaxy.body SET scanned_at = $1::text::timestamptz")
		.bind(at)
		.execute(&mut db)
		.await?;
	sqlx::query(
		"INSERT INTO galaxy.progress (task, step, done_at) VALUES
			('load', 0, '2025-06-30'), ('verified-stream fixture', 1, '2025-07-01')",
	)
	.execute(&mut db)
	.await?;
	let reader = GalaxyReader::with_options(database.options().username("route_reader"), false);
	Ok(Catalog {
		writer: edd_galaxy_store::Writer::new(database.connect().await?).await?,
		pg,
		db,
		reader,
	})
}

impl Catalog {
	pub(crate) async fn stored(&mut self) -> anyhow::Result<Vec<i64>> {
		Ok(
			sqlx::query_scalar("SELECT address FROM galaxy.system ORDER BY address")
				.fetch_all(&mut self.db)
				.await?,
		)
	}
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL route baseline proof"]
async fn a_plot_before_its_public_report_keeps_what_was_missing() -> anyhow::Result<()> {
	let mut catalog = catalog().await?;
	let temp = Temp::new();
	let (own, router) = app(&temp, Some(catalog.reader.clone()));
	let before = catalog.stored().await?;
	let plot = Utc::now();
	let route = [1, 2, 3, 4, 3].map(address);
	upload(&router, plot, &route).await;
	let first = checked(&router).await;
	let expected = [
		// Dated facts without a pre-plot mark could have arrived late.
		"uncertain",
		"uncertain",
		"not_in_catalog",
		"not_in_catalog",
		"not_in_catalog",
	];
	assert_eq!(classes(&first), expected);
	assert_eq!(first["summary"]["classes"]["not_in_catalog"]["jumps"], 3);
	assert_eq!(first["summary"]["classes"]["not_in_catalog"]["systems"], 2);
	assert_eq!(first["page"]["rows"][1]["catalog"]["reported_total"], 9);
	assert_eq!(
		first["page"]["rows"][1]["catalog"]["state"],
		"missing_bodies"
	);
	assert_eq!(
		first["page"]["rows"][1]["catalog"]["last_reported_at"],
		"2025-06-01T00:00:00Z"
	);
	assert_eq!(
		first["baseline"]["catalog"]["dump_loaded_at"],
		"2025-07-01T00:00:00Z"
	);
	assert_eq!(
		catalog.stored().await?,
		before,
		"a private route stays out of the public catalog"
	);

	// Now the same route becomes public, and somebody counts the bodies.
	let later = Utc::now();
	catalog
		.writer
		.messages(vec![public_route(&[1, 2, 3, 4, 3]), honk(4, later)])
		.await?;
	assert_eq!(catalog.stored().await?.len(), 4);
	let (_, second) = get(&router, READER, "").await;
	assert_eq!(second, first);
	// So it does after a restart, which looks for routes without a baseline.
	drop((own, router));
	let (_app, again) = app(&temp, Some(catalog.reader.clone()));
	assert_eq!(checked(&again).await, first);
	catalog.pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL route baseline proof"]
async fn a_plot_after_a_public_report_claims_only_what_is_older() -> anyhow::Result<()> {
	let mut catalog = catalog().await?;
	let temp = Temp::new();
	let (_app, router) = app(&temp, Some(catalog.reader.clone()));

	// 5 is public before the mark, and 6 after it.
	catalog.writer.messages(vec![public_route(&[5])]).await?;
	catalog.reader.mark().await?;
	catalog.writer.messages(vec![public_route(&[6])]).await?;
	// The same names again change nothing, so 5 keeps its age.
	catalog.writer.messages(vec![public_route(&[5, 6])]).await?;
	let plot = Utc::now() + TimeDelta::seconds(MARGIN + 5);
	catalog
		.writer
		.messages(vec![honk(1, plot + TimeDelta::seconds(9))])
		.await?;
	let route = [1, 5, 6, 7, 2].map(address);
	upload(&router, plot, &route).await;
	let answer = checked(&router).await;
	assert_eq!(
		classes(&answer),
		// The synthetic plot time is ahead of the check, so even the absence
		// of 7 only establishes its absence at the earlier check.
		[
			"uncertain",
			"route_only",
			"uncertain",
			"uncertain",
			"survey_incomplete"
		]
	);
	let because = |index: usize| &answer["page"]["rows"][index]["uncertain_because"];
	assert_eq!(because(0), "reported_since_plot");
	assert!(because(1).is_null());
	assert_eq!(because(2), "may_have_come_from_plot");
	assert_eq!(answer["page"]["rows"][2]["catalog"]["route_only"], true);

	// The report of the plot itself comes last.
	catalog
		.writer
		.messages(vec![public_route(&[1, 5, 6, 7, 2])])
		.await?;
	assert_eq!(get(&router, READER, "").await.1, answer);

	// A second plot, just after the mark: only the earlier check knows about 7.
	let next = plot + TimeDelta::seconds(30);
	upload(&router, next, &[5, 7].map(address)).await;
	let second = checked(&router).await;
	assert_eq!(classes(&second), ["route_only", "uncertain"]);
	assert_eq!(
		second["page"]["rows"][1]["absent_at_earlier_check"],
		answer["page"]["rows"][3]["checked_at"]
	);
	assert_eq!(
		second["summary"]["absent_at_earlier_check"],
		json!({"jumps": 1, "systems": 1})
	);
	let id = answer["route"]["route_id"].as_str().unwrap();
	let encoded = id.replace('+', "%2B").replace(':', "%3A");
	let (status, both) = get(&router, READER, &format!("?compare_to={encoded}")).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(both["compared_with"]["summary"], answer["summary"]);
	assert_eq!(both["compared_with"]["shared_systems"], 2);
	catalog.pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL route baseline proof"]
async fn a_catalog_that_is_not_whole_or_not_there_proves_no_absence() -> anyhow::Result<()> {
	let mut catalog = catalog().await?;
	// An interrupted load can have an unbroken prefix. Neither a missing
	// receipt nor a receipt for a different number of batches proves EOF.
	for sql in [
		"DELETE FROM galaxy.progress WHERE task LIKE 'verified-stream %'",
		"INSERT INTO galaxy.progress (task, step, done_at) \
		VALUES ('verified-stream fixture', 2, '2025-07-01')",
	] {
		sqlx::query(sql).execute(&mut catalog.db).await?;
		let read = catalog
			.reader
			.catalog(&[3], Utc::now(), ANSWER_BYTES)
			.await?;
		assert!(read.dump_loaded_at.is_none());
	}
	// A batch of the dump is missing.
	sqlx::query(
		"INSERT INTO galaxy.progress (task, step, done_at) \
		VALUES ('load', 2, '2025-07-01')",
	)
	.execute(&mut catalog.db)
	.await?;
	let temp = Temp::new();
	let (_app, router) = app(&temp, Some(catalog.reader.clone()));
	upload(&router, Utc::now(), &[1, 3].map(address)).await;
	let answer = checked(&router).await;
	assert_eq!(classes(&answer), ["uncertain", "uncertain"]);
	assert_eq!(
		answer["page"]["rows"][1]["uncertain_because"],
		"catalog_incomplete"
	);

	// The answer is refused as a whole when it is too large.
	let addresses = [1, 2].map(|number| i64::try_from(address(number)).unwrap());
	let too_small = catalog.reader.catalog(&addresses, Utc::now(), 100).await;
	assert!(too_small.err().is_some());
	catalog.pg.stop().await?;

	// The database is gone. The upload succeeds, and the route stays uncertain.
	upload(&router, Utc::now(), &[2, 3].map(address)).await;
	tokio::time::sleep(Duration::from_millis(100)).await;
	let (status, answer) = get(&router, READER, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(answer["baseline"]["status"], "pending");
	assert_eq!(classes(&answer), ["uncertain", "uncertain"]);
	Ok(())
}

#[tokio::test]
async fn each_commander_and_audience_has_routes_of_its_own() {
	let (first, second) = (Temp::new(), Temp::new());
	let (_, first_router) = app(&first, None);
	let (_, second_router) = app(&second, None);
	upload(&first_router, Utc::now(), &[1, 2].map(address)).await;
	let (_, own) = get(&first_router, READER, "").await;
	assert_eq!(own["baseline"]["status"], "not_configured");
	assert_eq!(classes(&own), ["uncertain", "uncertain"]);
	let id = own["route"]["route_id"].as_str().unwrap();
	let id = id.replace('+', "%2B").replace(':', "%3A");
	let named = format!("?route_id={id}");
	assert_eq!(get(&first_router, READER, &named).await.0, StatusCode::OK);

	let (_, other) = get(&second_router, READER, "").await;
	assert_eq!(other["current_status"], "never_captured");
	assert!(other["route"].is_null());
	for query in [named.clone(), format!("?compare_to={id}")] {
		let (status, body) = get(&second_router, READER, &query).await;
		assert_eq!(status, StatusCode::NOT_FOUND);
		assert_eq!(body, json!({"error": "route_not_found"}));
	}
	for token in [
		COLLECTOR,
		"synthetic-interest-audience-token",
		"unrecognized",
	] {
		let (status, body) = get(&first_router, token, "").await;
		assert_eq!(status, StatusCode::UNAUTHORIZED);
		assert_eq!(body, json!({"error": "unauthorized"}));
	}
	for query in [
		"?limit=0".to_owned(),
		"?limit=65".into(),
		"?route_id=".into(),
		"?commander_name=x".into(),
		format!("?route_id={id}&compare_to={id}"),
	] {
		let (status, _) = get(&first_router, READER, &query).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
	}
}

fn pending(route_id: &str, plotted_at: i64, addresses: &[i64]) -> Pending {
	Pending {
		route_id: route_id.into(),
		plotted_at,
		addresses: addresses.into(),
	}
}

fn answer(at: i64, systems: &[i64]) -> CatalogRead {
	let at = DateTime::from_timestamp(at, 0).unwrap();
	let entry = CatalogEntry {
		stored_before_mark: false,
		updated_at: None,
		oldest_report_at: None,
		state: CatalogState::Undated,
		reported_total: None,
		cataloged: 0,
		lacking_detail: 0,
		route_only: true,
	};
	CatalogRead {
		checked_at: at,
		dump_loaded_at: Some(at),
		merged_at: None,
		systems: systems
			.iter()
			.map(|address| (*address, entry.clone()))
			.collect::<HashMap<_, _>>(),
	}
}

#[test]
fn an_answer_never_replaces_an_earlier_one() {
	let mut stored = RouteBaselines::default();
	add(
		&mut stored,
		&pending("a", 1000, &[1, 2]),
		&answer(1003, &[2]),
	);
	add(
		&mut stored,
		&pending("a", 1000, &[1, 3]),
		&answer(5000, &[1, 3]),
	);
	let route = find(&stored, "a").unwrap();
	assert!(route.systems[&1].known.is_none());
	assert_eq!(route.systems[&1].check, 0);
	assert_eq!(route.systems[&3].check, 1);
	assert!(!route.systems[&2].known.as_ref().unwrap().stored_before_plot);

	// What another check found a minute before a plot was there before it.
	add(
		&mut stored,
		&pending("b", 1063, &[1, 2]),
		&answer(1070, &[1, 2]),
	);
	add(&mut stored, &pending("c", 1062, &[2]), &answer(1070, &[2]));
	let found = |route, address: u64| &find(&stored, route).unwrap().systems[&address];
	assert!(found("b", 2).known.as_ref().unwrap().stored_before_plot);
	assert!(!found("c", 2).known.as_ref().unwrap().stored_before_plot);
	assert_eq!(found("b", 1).absent_at, Some(1003));
	assert!(!found("b", 1).known.as_ref().unwrap().stored_before_plot);
	assert!(stored.valid());

	evict(&mut stored);
	assert!(find(&stored, "a").is_none());
	assert_eq!(stored.evicted_through, Some(1000));
}

#[test]
fn a_fast_clock_moves_the_plot_back() {
	use edd_journal_protocol::route_history::RouteSnapshotObservation;

	for (captured, received, expected) in [(1000, 1000, 60), (1000, 1030, 60), (1030, 1000, 30)] {
		let observation = RouteSnapshotObservation {
			snapshot: snapshot(&plotted("1970-01-01T00:01:00Z", &[1]), captured),
			received_at_unix: received,
		};
		let route = FileRoute::parse(&observation).unwrap();
		assert_eq!(plotted_at(&route), expected);
	}
}
