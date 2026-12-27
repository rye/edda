use super::*;
use crate::{
	companion, dashboard,
	startup::all_routes,
	tests::{Temp, batch, query_test_app, rec},
};
use axum::{
	body::{Body, to_bytes},
	http::Method,
};
use edd_journal_protocol::CompanionSnapshot;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, time::Duration};

const READER: &str = "synthetic-reader-audience-token";
const COLLECTORS: [&str; 2] = [
	"synthetic-collector-of-one-token",
	"synthetic-collector-of-two-token",
];
const INTERESTS: [&str; 2] = [
	"synthetic-interest-of-one-token",
	"synthetic-interest-of-two-token",
];
/// The commanders, and a system that only their own journal names.
const COMMANDERS: [(&str, &str); 2] = [("one", "Alpha Fixture"), ("two", "Beta Fixture")];

/// The routes that read no commander's data unless a request names one. Any
/// other route has to be in a router that [`routes`] picks.
const SHARED: &[&str] = &[
	"/dashboard",
	"/dashboard/",
	"/dashboard/app.js",
	"/dashboard/commander.js",
	"/dashboard/galaxy.js",
	"/dashboard/icons/icon-180.png",
	"/dashboard/icons/icon-192.png",
	"/dashboard/icons/icon-512.png",
	"/dashboard/icons/icon.svg",
	"/dashboard/manifest.webmanifest",
	"/dashboard/pwa.js",
	"/dashboard/session",
	"/dashboard/style.css",
	"/dashboard/sw.js",
	"/dashboard/voice.js",
	"/health",
	"/health/live",
	"/health/reader",
	"/health/ready",
	"/v1/commanders",
	// These belong to an account, whatever commander it looks at.
	"/v1/dashboard/bookmarks",
	"/v1/dashboard/bookmarks/remove",
	"/v1/dashboard/colony-plans",
	"/v1/dashboard/colony-plans/remove",
	"/v1/dashboard/commanders",
	"/v1/dashboard/database",
	// These belong to an account. A request for a new one may name a commander.
	"/v1/dashboard/deep-searches",
	"/v1/dashboard/deep-searches/{id}",
	"/v1/dashboard/deep-searches/{id}/rerun",
	"/v1/dashboard/deep-searches/{id}/resume",
	"/v1/dashboard/deep-searches/{id}/stop",
	"/v1/dashboard/eddn",
	"/v1/dashboard/eddn/capture",
	"/v1/dashboard/galaxy/coverage",
	"/v1/dashboard/galaxy/density",
	"/v1/dashboard/galaxy/imports",
	"/v1/dashboard/galaxy/public-search",
	"/v1/dashboard/galaxy/query-performance",
	"/v1/dashboard/galaxy/search-requests",
	"/v1/dashboard/galaxy/tiles",
	"/v1/dashboard/galaxy/write-timing",
	"/v1/dashboard/maintenance",
	// It reads the journal of the commander that a request names, and refuses one that has
	// to name one and doesn't.
	"/v1/dashboard/search/galaxy/grand-tour",
	"/v1/dashboard/search/galaxy/names",
	"/v1/dashboard/search/galaxy/{kind}",
	// Its answers and changes name the commander, which the route looks up itself.
	"/v1/dashboard/stances",
	"/v1/galaxy/search/grand-tour",
	"/v1/galaxy/search/{kind}",
	"/v1/galaxy/system/{address}",
	"/v1/galaxy/systems",
	"/v1/galaxy/systems:batch",
	"/v1/inspector/eddn",
];

struct Fixture {
	temps: [Temp; 2],
	commanders: Commanders,
	router: Router,
	/// The paths of the routers that a commander is picked for.
	private: BTreeSet<String>,
	/// Streams last until this is dropped.
	_running: tokio::sync::watch::Sender<bool>,
}

fn paths(router: &Router) -> BTreeSet<String> {
	format!("{router:?}")
		.split('"')
		// The fallback has two paths of its own.
		.filter(|text| text.starts_with('/') && *text != "/" && !text.contains("fallback"))
		.map(str::to_owned)
		.collect()
}

impl Fixture {
	fn new(count: usize) -> Self {
		Self::with_options(count, &dashboard::Options::default())
	}

	fn with_options(count: usize, options: &dashboard::Options) -> Self {
		let temps = [Temp::new(), Temp::new()];
		let (running, shutdown) = tokio::sync::watch::channel(false);
		let entries: Vec<_> = (0..count)
			.map(|index| {
				let mut app = query_test_app(&temps[index]);
				let (id, system) = COMMANDERS[index];
				app.commander_id = CommanderId::new(id).unwrap();
				app.collector_id = Arc::new("collector".into());
				app.credentials =
					Credentials::new(COLLECTORS[index], READER, Some(INTERESTS[index]), false)
						.unwrap();
				app.shutdown = shutdown.clone();
				app.store.lock().unwrap().attach_hub(app.hub.clone());
				let place = json!({"timestamp": "2026-05-10T00:00:00Z", "event": "Location",
					"StarSystem": system, "SystemAddress": index + 1, "StarPos": [index, 2, 3]});
				app.store
					.lock()
					.unwrap()
					.ingest(batch(vec![rec(1, &place.to_string())]))
					.unwrap();
				let root = temps[index].0.join("companion");
				let companion = companion::routes(root, &app, None).unwrap();
				Entry {
					companion: Some(companion),
					..app.into()
				}
			})
			.collect();
		let commanders = Commanders::new(Credential::new(READER), entries);
		let spool = Some(temps[0].0.clone());
		let router = all_routes(&commanders, spool, None, None, options).unwrap();
		let entry = &commanders.all()[0];
		let app = entry.app.clone().unwrap();
		let companion = entry.companion.as_ref().unwrap();
		let private = private_router(app.clone())
			.merge(Dashboard::private_router(Credential::new(READER), app))
			.merge(companion.dashboard(Credential::new(READER)))
			.merge(companion.routes.clone());
		Self {
			private: paths(&private),
			temps,
			commanders,
			router,
			_running: running,
		}
	}

	async fn call(&self, method: Method, path: &str, token: &str, body: Body) -> Response {
		let request = Request::builder()
			.method(method)
			.uri(path)
			.header("authorization", format!("Bearer {token}"))
			.header("content-type", "application/json")
			.body(body)
			.unwrap();
		self.router.clone().oneshot(request).await.unwrap()
	}

	async fn get(&self, path: &str) -> Response {
		self.call(Method::GET, path, READER, Body::empty()).await
	}

	/// Uploads a file that the game keeps beside the journal.
	async fn put_file(&self, index: usize, name: &str, content: &Value) {
		let content = content.to_string();
		let snapshot = CompanionSnapshot {
			schema_version: 1,
			collector_id: "collector".into(),
			name: name.into(),
			captured_at_unix: 1,
			sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
			content,
		};
		let body = serde_json::to_vec(&snapshot).unwrap();
		let path = "/v1/collector/files";
		let answer = self.call(Method::POST, path, COLLECTORS[index], body.into());
		let answer = answer.await;
		assert_eq!(answer.status(), StatusCode::OK);
		assert_eq!(answer.headers()[HEADER], COMMANDERS[index].0);
	}

	async fn upload(&self, token: &str, line: &str, sequence: u64) -> Response {
		let body = serde_json::to_vec(&batch(vec![rec(sequence, line)])).unwrap();
		self.call(Method::POST, "/v1/collector/events", token, body.into())
			.await
	}
}

async fn text(response: Response) -> String {
	let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
	String::from_utf8(bytes.to_vec()).unwrap()
}

async fn error(response: Response) -> (StatusCode, String) {
	let status = response.status();
	let body: Value = serde_json::from_str(&text(response).await).unwrap();
	(status, body["error"].as_str().unwrap().to_owned())
}

/// A stream answers without end, so only its headers are read here.
fn is_stream(path: &str) -> bool {
	[
		"/events",
		"/events/ws",
		"/announcements",
		"/announcements/ws",
	]
	.iter()
	.any(|end| path.ends_with(end))
}

fn with(path: &str, query: &str) -> String {
	// An event wait and a file name have to be valid for the handler to answer.
	let path = path
		.replace("{name}", "Market.json")
		.replace("{id}", "0000");
	format!("{path}?{query}")
}

#[tokio::test]
async fn every_route_of_a_commander_needs_and_keeps_the_choice() {
	let fixture = Fixture::new(2);
	for (index, (_, system)) in COMMANDERS.into_iter().enumerate() {
		let market = json!({"timestamp": "2026-05-10T00:00:00Z", "event": "Market",
			"MarketID": index + 1, "StationName": format!("{system} Port"),
			"StarSystem": system, "Items": []});
		fixture.put_file(index, "Market.json", &market).await;
	}
	let shared: BTreeSet<_> = SHARED.iter().copied().map(str::to_owned).collect();
	assert_eq!(
		paths(&fixture.router),
		shared,
		"a route that reads a commander's data belongs in a private router"
	);
	let mut named = 0;
	for path in &fixture.private {
		if path.starts_with("/v1/collector/") || path.starts_with("/internal/") {
			continue;
		}
		let refused = fixture.get(&with(path, "commander=nobody")).await;
		assert_eq!(
			error(refused).await,
			(StatusCode::NOT_FOUND, "unknown_commander".into()),
			"{path}"
		);
		for ambiguous in [with(path, ""), with(path, "limit=1")] {
			assert_eq!(
				error(fixture.get(&ambiguous).await).await,
				(StatusCode::BAD_REQUEST, "commander_required".into()),
				"{path}"
			);
		}
		for query in ["commander=one&commander=two", "commander=%ff"] {
			assert_eq!(
				error(fixture.get(&with(path, query)).await).await,
				(StatusCode::BAD_REQUEST, "invalid_commander".into()),
				"{path}"
			);
		}
		for query in ["commander=one", "commander=nobody", ""] {
			let uri = with(path, query);
			let stranger = fixture.call(Method::GET, &uri, COLLECTORS[0], Body::empty());
			assert_eq!(
				error(stranger.await).await,
				(StatusCode::UNAUTHORIZED, "unauthorized".into()),
				"{path} tells only readers which commanders exist"
			);
		}
		let mut answers = Vec::new();
		for (id, _) in COMMANDERS {
			let response = fixture.get(&with(path, &format!("commander={id}"))).await;
			assert_eq!(response.headers()[HEADER], id, "{path}");
			let status = response.status();
			if is_stream(path) {
				answers.push((status, String::new()));
			} else {
				answers.push((status, text(response).await));
			}
		}
		assert_eq!(answers[0].0, answers[1].0, "{path}");
		for (index, (_, body)) in answers.iter().enumerate() {
			assert!(!body.contains(COMMANDERS[1 - index].1), "{path}");
			named += usize::from(body.contains(COMMANDERS[index].1));
		}
	}
	assert!(named >= 6, "the journals show in the answers");
}

#[tokio::test]
async fn a_tour_is_for_the_commander_that_a_request_names() {
	let fixture = Fixture::new(2);
	let ask = json!({"aim": "payday", "minutes": 60, "from_system": "Sol", "rules": {"jump_range_ly": 30}});
	for path in [
		"/v1/galaxy/search/grand-tour",
		"/v1/dashboard/search/galaxy/grand-tour",
	] {
		let call = async |query: &str, token: &str| {
			let body = ask.to_string().into();
			let path = format!("{path}{query}");
			fixture.call(Method::POST, &path, token, body).await
		};
		for (query, status, code) in [
			("", StatusCode::BAD_REQUEST, "commander_required"),
			(
				"?commander=nobody",
				StatusCode::NOT_FOUND,
				"unknown_commander",
			),
			// There is no galaxy database here.
			(
				"?commander=one",
				StatusCode::SERVICE_UNAVAILABLE,
				"typed_galaxy_unavailable",
			),
		] {
			assert_eq!(
				error(call(query, READER).await).await,
				(status, code.into()),
				"{path}{query}"
			);
		}
		let stranger = call("?commander=one", COLLECTORS[0]).await;
		assert_eq!(stranger.status(), StatusCode::UNAUTHORIZED);
	}
}

/// The dashboard reads them with its own credential, through the same routes.
#[tokio::test]
async fn the_hold_and_the_locker_are_those_of_the_chosen_commander() {
	let options = dashboard::Options {
		trusted_devices: true,
		..Default::default()
	};
	let fixture = Fixture::with_options(2, &options);
	let cargo =
		json!({"event":"Cargo","Vessel":"Ship","Count":3,"Inventory":[{"Name":"gold","Count":3}]});
	let locker = json!({"event":"ShipLocker","Items":[],"Components":[{"Name":"graphene","OwnerID":0,"Count":2}],
		"Consumables":[],"Data":[]});
	fixture.put_file(1, "Cargo.json", &cargo).await;
	fixture.put_file(1, "ShipLocker.json", &locker).await;
	for (index, (id, _)) in COMMANDERS.into_iter().enumerate() {
		for (path, rows) in [
			("cargo", "/items"),
			("ship-locker", "/categories/components"),
		] {
			let api = format!("/v1/commander/{path}?commander={id}");
			let dashboard = format!("/v1/dashboard/commander/{path}?commander={id}");
			let request = Request::get(&dashboard).body(Body::empty()).unwrap();
			let answer = fixture.router.clone().oneshot(request).await.unwrap();
			assert_eq!(answer.headers()[header::CACHE_CONTROL], "no-store");
			let answer = text(answer).await;
			assert_eq!(answer, text(fixture.get(&api).await).await);
			let answer: Value = serde_json::from_str(&answer).unwrap();
			let rows = answer.pointer(rows).unwrap();
			assert_eq!(rows.as_array().map(Vec::len), [None, Some(1)][index]);
			let refused = fixture.get(&format!("{api}&limit=1")).await;
			assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
		}
	}
}

/// Without a token, through the same routes that the API serves.
#[tokio::test]
async fn a_trusted_dashboard_keeps_the_choice() {
	let options = dashboard::Options {
		trusted_devices: true,
		..Default::default()
	};
	let fixture = Fixture::with_options(2, &options);
	let get = async |path: &str| {
		let request = Request::builder().uri(path).body(Body::empty()).unwrap();
		fixture.router.clone().oneshot(request).await.unwrap()
	};
	for (id, system) in COMMANDERS {
		let own = get(&format!("/v1/dashboard/commander/context?commander={id}")).await;
		assert_eq!(own.headers()[HEADER], id);
		assert!(text(own).await.contains(system));
	}
	for (query, code) in [
		("", "commander_required"),
		("?commander=x", "unknown_commander"),
	] {
		let refused = get(&format!("/v1/dashboard/events{query}")).await;
		assert_eq!(error(refused).await.1, code);
	}
	let outside = get("/v1/commander/context?commander=one").await;
	assert_eq!(outside.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_scanner_holds_back_only_the_announcements_of_its_commander() {
	let fixture = Fixture::new(2);
	let at = chrono::DateTime::from_timestamp(i64::try_from(crate::now()).unwrap(), 0)
		.unwrap()
		.to_rfc3339();
	let status = json!({"timestamp": at, "event": "Status", "GuiFocus": 9});
	fixture.put_file(1, "Status.json", &status).await;
	let list = fixture.commanders.all();
	assert!(!list[0].voice.is_scanning());
	assert!(list[1].voice.is_scanning());
}

#[tokio::test]
async fn a_single_commander_needs_no_choice() {
	let fixture = Fixture::new(1);
	for path in [
		"/v1/commander/context",
		"/v1/commander/context?commander=one",
		"/v1/commander/context?%63ommander=on%65",
		"/v1/dashboard/commander/context",
		"/v1/commander/ranks?commander=one",
	] {
		let response = fixture.get(path).await;
		assert_eq!(response.status(), StatusCode::OK, "{path}");
		assert_eq!(response.headers()[HEADER], "one");
	}
	let refused = fixture
		.get("/v1/commander/ranks?commander=one&other=1")
		.await;
	assert_eq!(error(refused).await.1, "invalid_ranks_query");
	assert_eq!(
		fixture.get("/v1/nothing").await.status(),
		StatusCode::NOT_FOUND
	);
	let list = text(fixture.get("/v1/commanders").await).await;
	assert_eq!(
		list,
		r#"{"commanders":[{"id":"one","is_available":true,"name":"one"}]}"#
	);
}

#[tokio::test]
async fn a_credential_uploads_and_shares_the_position_of_its_own_commander_only() {
	let fixture = Fixture::new(2);
	let jump = r#"{"timestamp":"2026-05-11T00:00:00Z","event":"FSDJump","StarSystem":"Gamma Fixture","SystemAddress":9,"StarPos":[9,9,9]}"#;
	let accepted = fixture.upload(COLLECTORS[1], jump, 2).await;
	assert_eq!(accepted.status(), StatusCode::OK);
	assert_eq!(accepted.headers()[HEADER], "two");
	for (index, moved) in [(0, false), (1, true)] {
		let id = COMMANDERS[index].0;
		let path = format!("/v1/commander/context?commander={id}");
		let place = text(fixture.get(&path).await).await;
		assert_eq!(place.contains("Gamma Fixture"), moved);
		let interest = fixture.call(
			Method::GET,
			"/internal/v1/commander-interest",
			INTERESTS[index],
			Body::empty(),
		);
		let interest: Value = serde_json::from_str(&text(interest.await).await).unwrap();
		assert_eq!(interest["commander_id"], id);
	}
	for token in [READER, INTERESTS[0], "wrong"] {
		let refused = fixture.upload(token, jump, 3).await;
		assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
	}
}

#[tokio::test]
async fn an_event_reaches_only_the_streams_of_its_commander() {
	let fixture = Fixture::new(2);
	let mut streams = Vec::new();
	for (id, _) in COMMANDERS {
		let path = format!("/v1/commander/events?types=Docked&commander={id}");
		let mut stream = fixture.get(&path).await.into_body().into_data_stream();
		stream.next().await.unwrap().unwrap();
		streams.push(stream);
	}
	let docked = |station| {
		format!(
			r#"{{"timestamp":"2026-05-11T00:00:00Z","event":"Docked","StationName":"{station}"}}"#
		)
	};
	for (index, station) in [(1, "Second Port"), (0, "First Port")] {
		let accepted = fixture.upload(COLLECTORS[index], &docked(station), 2).await;
		assert_eq!(accepted.status(), StatusCode::OK);
	}
	for (stream, station) in streams.iter_mut().zip(["First Port", "Second Port"]) {
		let frame = loop {
			let frame = stream.next().await.unwrap().unwrap();
			let frame = String::from_utf8_lossy(&frame).into_owned();
			if frame.contains("Docked") {
				break frame;
			}
		};
		assert!(frame.contains(station), "{frame}");
		let more = tokio::time::timeout(Duration::from_millis(50), stream.next()).await;
		assert!(more.is_err(), "and the only one");
	}
}

#[tokio::test]
async fn searches_need_a_commander_only_for_what_the_journal_knows() {
	let fixture = Fixture::new(2);
	for path in [
		"/v1/galaxy/search/bodies",
		"/v1/dashboard/search/galaxy/bodies",
	] {
		for (filter, query, expected) in [
			(json!({"hide_completed": true}), "", "commander_required"),
			(
				json!({"hide_completed": true}),
				"?commander=nobody",
				"unknown_commander",
			),
			(
				json!({"hide_completed": true}),
				"?commander=two",
				"typed_galaxy_unavailable",
			),
			(json!({}), "?commander=nobody", "unknown_commander"),
			(json!({}), "", "typed_galaxy_unavailable"),
		] {
			let body = json!({"center": [0, 0, 0], "filter": filter}).to_string();
			let path = format!("{path}{query}");
			let response = fixture.call(Method::POST, &path, READER, body.into()).await;
			assert_eq!(error(response).await.1, expected, "{path}");
		}
	}
	for path in ["/v1/inspector/eddn", "/v1/dashboard/eddn"] {
		assert_eq!(
			error(fixture.get(path).await).await,
			(StatusCode::BAD_REQUEST, "commander_required".into())
		);
		let named = fixture.get(&format!("{path}?commander=one")).await;
		assert_ne!(named.status(), StatusCode::BAD_REQUEST);
		assert_eq!(named.headers()[HEADER], "one");
		let all = fixture.get(&format!("{path}?scope=all")).await;
		assert_ne!(all.status(), StatusCode::BAD_REQUEST);
		assert!(!all.headers().contains_key(HEADER));
	}
}

#[tokio::test]
async fn a_commander_that_cannot_be_opened_does_not_stop_the_others() {
	let fixture = Fixture::new(2);
	let all = fixture.commanders.all();
	let mut entries: Vec<Entry> = all.iter().map(|entry| Entry::clone(entry)).collect();
	(entries[0].app, entries[0].companion) = (None, None);
	let commanders = Commanders::new(Credential::new(READER), entries);
	let fixture = Fixture {
		router: all_routes(
			&commanders,
			None,
			None,
			None,
			&dashboard::Options::default(),
		)
		.unwrap(),
		commanders,
		..fixture
	};
	let refused = (
		StatusCode::SERVICE_UNAVAILABLE,
		"commander_unavailable".to_owned(),
	);
	let line = r#"{"timestamp":"2026-05-11T00:00:00Z","event":"Music"}"#;
	for path in ["/v1/commander/context", "/v1/dashboard/commander/context"] {
		let one = fixture.get(&format!("{path}?commander=one")).await;
		assert_eq!(error(one).await, refused);
		let two = fixture.get(&format!("{path}?commander=two")).await;
		assert_eq!(two.status(), StatusCode::OK);
	}
	assert_eq!(
		error(fixture.upload(COLLECTORS[0], line, 2).await).await,
		refused
	);
	for (filter, expected) in [
		(json!({}), "typed_galaxy_unavailable"),
		(json!({"hide_completed": true}), "commander_unavailable"),
	] {
		let body = json!({"center": [0, 0, 0], "filter": filter}).to_string();
		let path = "/v1/galaxy/search/bodies?commander=one";
		let response = fixture.call(Method::POST, path, READER, body.into()).await;
		assert_eq!(error(response).await.1, expected);
	}
	// A tour needs no journal if it has a start.
	for (start, expected) in [
		(json!("Sol"), "typed_galaxy_unavailable"),
		(Value::Null, "commander_unavailable"),
	] {
		let mut tour = json!({"aim": "payday", "minutes": 60, "rules": {"jump_range_ly": 40}});
		if !start.is_null() {
			tour["from_system"] = start;
		}
		let path = "/v1/galaxy/search/grand-tour?commander=one";
		let body = tour.to_string().into();
		let response = fixture.call(Method::POST, path, READER, body).await;
		assert_eq!(error(response).await.1, expected);
	}
	let accepted = fixture.upload(COLLECTORS[1], line, 2).await;
	assert_eq!(accepted.status(), StatusCode::OK);
	assert_eq!(fixture.get("/health/ready").await.status(), StatusCode::OK);
	let list = text(fixture.get("/v1/dashboard/commanders").await).await;
	assert!(list.contains(r#""id":"one","is_available":false"#));
	drop(fixture.temps);
}

#[test]
fn commanders_never_share_a_credential() {
	let own = |index: usize| {
		Credentials::new(COLLECTORS[index], READER, Some(INTERESTS[index]), false).unwrap()
	};
	Credentials::check_independent(&[own(0), own(1)]).unwrap();
	let mut same = own(1);
	same.collector = own(0).collector;
	assert!(Credentials::check_independent(&[own(0), same]).is_err());
	let mut reader = own(1);
	reader.interest = Some(Credential::new(READER));
	assert!(Credentials::check_independent(&[own(0), reader]).is_err());
}
