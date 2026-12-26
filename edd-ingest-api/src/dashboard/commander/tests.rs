use super::super::{Options, router, router_with_options};
use crate::{App, Credentials, Store, routes, store_reads};
use axum::{
	Router,
	body::{Body, to_bytes},
	http::{Request, StatusCode, header},
	response::Response,
};
use edd_commander::StoredRecord;
use edd_journal_protocol::JournalRecord;
use serde_json::{Value, json};
use std::{
	fs,
	path::PathBuf,
	sync::{Arc, Mutex},
};
use tower::ServiceExt;

const READER: &str = "Bearer synthetic-reader-audience-token";
const HOST: &str = "eddington.local:8733";

struct Scratch(PathBuf);

impl Drop for Scratch {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

fn app(scratch: &Scratch) -> App {
	let mut store = Store::open(scratch.0.clone(), "collector".into()).unwrap();
	for (index, value) in [
		json!({"event":"Location","StarSystem":"Synthetic","StarPos":[0,1,2],"SystemAddress":u64::MAX}),
		json!({"event":"Materials","Raw":[{"Name":"Iron","Count":0}],"Encoded":[]}),
		json!({"event":"Scan","SystemAddress":u64::MAX,"BodyID":u64::MAX,"BodyName":"Synthetic 1","Landable":true}),
		json!({"event":"SAASignalsFound","SystemAddress":u64::MAX,"BodyID":u64::MAX,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":1}]}),
		json!({"event":"ColonisationConstructionDepot","MarketID":u64::MAX,"ConstructionProgress":0.5,"ConstructionComplete":false,"ConstructionFailed":false,"ResourcesRequired":[{"Name":"$steel_name;","RequiredAmount":10,"ProvidedAmount":5}]}),
		json!({"event":"ApproachBody","SystemAddress":u64::MAX,"BodyID":u64::MAX}),
		json!({"event":"SyntheticUnsupportedEvent"}),
	]
	.into_iter()
	.enumerate()
	{
		let sequence = index as u64 + 1;
		store.journal.read(
			&StoredRecord {
				record: JournalRecord {
					sequence,
					event_id: format!("synthetic-{sequence}"),
					file_id: "synthetic-journal".into(),
					byte_offset: sequence * 100,
					raw_line: format!("{value}\n"),
				},
				// Fix age status across both HTTP reads regardless of wall-clock rollover.
				received_at_unix: u64::MAX,
			},
		)
		.unwrap();
		store.received_through = sequence;
	}
	with_store(store)
}

fn with_store(store: Store) -> App {
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: edd_domain::CommanderId::new("fixture").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: edd_events::Hub::new(0),
		shutdown,
	}
}

async fn send(router: &Router, request: axum::http::request::Builder) -> Response {
	router
		.clone()
		.oneshot(request.body(Body::empty()).unwrap())
		.await
		.unwrap()
}

/// The reads that the regular commander API answers with the same handler.
const ALIASES: [(&str, &str); 12] = [
	("profile", "/coverage/processed_through"),
	("wealth?limit=250", "/coverage/processed_through"),
	("ranks", "/coverage/processed_through"),
	("factions?limit=100", "/coverage/processed_through"),
	("engineers", "/coverage/processed_through"),
	("ships?view=ships&limit=50", "/coverage/processed_through"),
	("ships?view=modules", "/coverage/processed_through"),
	("ships?view=stored_modules", "/coverage/processed_through"),
	("missions?view=ended", "/coverage/processed_through"),
	("community-goals", "/coverage/processed_through"),
	("powerplay", "/coverage/processed_through"),
	("system-survey", "/coverage/processed_through"),
];

/// Without the server's clock, which can move between two reads.
fn timeless(mut body: Value) -> Value {
	for owner in ["", "/missions"] {
		if let Some(Value::Object(fields)) = body.pointer_mut(owner) {
			fields.remove("as_of");
		}
	}
	body
}

async fn body(response: Response) -> Value {
	serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn commander_wrappers_share_reader_responses_and_enforce_dashboard_origin() {
	let scratch =
		Scratch(std::env::temp_dir().join(format!("edd-commander-{}", uuid::Uuid::new_v4())));
	let app = app(&scratch);
	let legacy = router(app.clone(), None, None);
	let trusted = router_with_options(
		app.clone(),
		None,
		None,
		&Options {
			trusted_devices: true,
			..Default::default()
		},
	)
	.unwrap()
	.merge(routes::router(app));

	for (route, pointer, value) in [
		(
			"context",
			"/confirmed_location/system_address",
			json!(u64::MAX.to_string()),
		),
		("inventory", "/materials/Raw/iron", json!(0)),
		("opportunities", "/opportunities/0/body_id", json!(u64::MAX)),
		(
			"body-context",
			"/current_body/identity/body_id",
			json!(u64::MAX.to_string()),
		),
		(
			"construction?view=sites",
			"/sites/0/construction_progress",
			json!(0.5),
		),
		(
			"construction?market_id=18446744073709551615",
			"/snapshot/resources/0/remaining",
			json!(5),
		),
	]
	.into_iter()
	.chain(ALIASES.map(|(route, pointer)| (route, pointer, json!("7"))))
	{
		let reader_path = format!("/v1/commander/{route}");
		let dashboard_path = format!("/v1/dashboard/commander/{route}");
		assert_eq!(
			send(&trusted, Request::get(&reader_path)).await.status(),
			StatusCode::UNAUTHORIZED,
			"{route}"
		);
		assert_eq!(
			send(&legacy, Request::get(&dashboard_path)).await.status(),
			StatusCode::UNAUTHORIZED,
			"{route}"
		);
		let reader = send(
			&trusted,
			Request::get(&reader_path).header(header::AUTHORIZATION, READER),
		)
		.await;
		assert_eq!(reader.status(), StatusCode::OK, "{route}");
		let expected = timeless(body(reader).await);
		assert_eq!(expected.pointer(pointer), Some(&value), "{route}");
		let bearer = send(
			&legacy,
			Request::get(&dashboard_path).header(header::AUTHORIZATION, READER),
		)
		.await;
		assert_eq!(bearer.status(), StatusCode::OK, "{route}");
		assert_eq!(timeless(body(bearer).await), expected, "{route}");
		let same_origin = send(
			&trusted,
			Request::get(&dashboard_path)
				.header(header::HOST, HOST)
				.header(header::ORIGIN, format!("http://{HOST}"))
				.header("sec-fetch-site", "same-origin"),
		)
		.await;
		assert_eq!(same_origin.status(), StatusCode::OK, "{route}");
		assert_eq!(timeless(body(same_origin).await), expected, "{route}");

		let wrong_origin = Request::get(&dashboard_path)
			.header(header::HOST, HOST)
			.header(header::ORIGIN, "http://other.local:8733")
			.header("sec-fetch-site", "same-site");
		let cross_site = Request::get(&dashboard_path)
			.header(header::HOST, HOST)
			.header("sec-fetch-site", "cross-site");
		for request in [wrong_origin, cross_site] {
			let response = send(&trusted, request).await;
			assert_eq!(response.status(), StatusCode::FORBIDDEN, "{route}");
			assert_eq!(body(response).await["error"], "dashboard_origin_refused");
		}
	}
}

/// An alias refuses the same queries as the read behind it.
#[tokio::test]
async fn aliases_refuse_unusable_queries() {
	let scratch =
		Scratch(std::env::temp_dir().join(format!("edd-commander-{}", uuid::Uuid::new_v4())));
	let router = router(app(&scratch), None, None);
	for route in [
		"profile?limit=1",
		"ranks?limit=1",
		"ships?limit=51",
		"ships?unknown=1",
		"missions?limit=51",
		"community-goals?limit=1",
		"powerplay?limit=1",
		"system-survey?limit=1",
	] {
		let path = format!("/v1/dashboard/commander/{route}");
		let response = send(
			&router,
			Request::get(&path).header(header::AUTHORIZATION, READER),
		)
		.await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
	}
}

#[tokio::test]
async fn unsold_data_alias_reads_only_the_totals() {
	let scratch =
		Scratch(std::env::temp_dir().join(format!("edd-commander-{}", uuid::Uuid::new_v4())));
	let mut store = Store::open(scratch.0.clone(), "collector".into()).unwrap();
	store
		.ingest(crate::tests::batch(vec![crate::tests::unsold_scan(
			1,
			u64::MAX,
			"Synthetic",
		)]))
		.unwrap();
	let app = with_store(store);
	let legacy = router(app.clone(), None, None).merge(routes::router(app.clone()));
	let trusted = router_with_options(
		app.clone(),
		None,
		None,
		&Options {
			trusted_devices: true,
			..Default::default()
		},
	)
	.unwrap();
	let alias = "/v1/dashboard/commander/unsold-data";

	assert_eq!(
		send(&legacy, Request::get(alias)).await.status(),
		StatusCode::UNAUTHORIZED
	);
	let reader = send(
		&legacy,
		Request::get("/v1/commander/unsold-data").header(header::AUTHORIZATION, READER),
	)
	.await;
	assert_eq!(reader.status(), StatusCode::OK);
	let mut expected = body(reader).await;
	assert_eq!(
		expected["page"]["rows"][0]["system_address"],
		u64::MAX.to_string()
	);
	assert!(expected["unsold"].is_object());
	let expected_object = expected.as_object_mut().unwrap();
	expected_object.remove("page");
	expected_object["limits"]
		.as_object_mut()
		.unwrap()
		.remove("page_rows");

	// The query string can't select a view or a page.
	for path in [
		alias.to_owned(),
		format!("{alias}?view=sales&limit=50"),
		format!("{alias}?view=lost_systems&offset=1"),
		format!("{alias}?unknown=1"),
	] {
		let response = send(
			&legacy,
			Request::get(&path).header(header::AUTHORIZATION, READER),
		)
		.await;
		assert_eq!(response.status(), StatusCode::OK, "{path}");
		assert_eq!(
			response.headers().get(header::CACHE_CONTROL).unwrap(),
			"no-store",
			"{path}"
		);
		let totals = body(response).await;
		assert!(totals.get("page").is_none(), "{path}");
		assert_eq!(totals, expected, "{path}");
	}

	let same_origin = send(
		&trusted,
		Request::get(alias)
			.header(header::HOST, HOST)
			.header(header::ORIGIN, format!("http://{HOST}"))
			.header("sec-fetch-site", "same-origin"),
	)
	.await;
	assert_eq!(same_origin.status(), StatusCode::OK);
	assert_eq!(body(same_origin).await, expected);
	let wrong_origin = send(
		&trusted,
		Request::get(alias)
			.header(header::HOST, HOST)
			.header(header::ORIGIN, "http://other.local:8733")
			.header("sec-fetch-site", "same-site"),
	)
	.await;
	assert_eq!(wrong_origin.status(), StatusCode::FORBIDDEN);
	// Trust covers only the alias: the full read still needs the reader token.
	let trusted = trusted.merge(routes::router(app));
	assert_eq!(
		send(&trusted, Request::get("/v1/commander/unsold-data"))
			.await
			.status(),
		StatusCode::UNAUTHORIZED
	);
}

#[tokio::test]
async fn commander_script_uses_the_dashboard_asset_headers() {
	let scratch =
		Scratch(std::env::temp_dir().join(format!("edd-commander-{}", uuid::Uuid::new_v4())));
	let router = router(app(&scratch), None, None);
	let response = send(&router, Request::get("/dashboard/commander.js")).await;
	assert_eq!(response.status(), StatusCode::OK);
	let headers = response.headers();
	assert_eq!(
		headers[header::CONTENT_TYPE],
		"text/javascript; charset=utf-8"
	);
	assert_eq!(headers[header::CACHE_CONTROL], "no-store");
	assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
	assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
	assert!(
		headers[header::CONTENT_SECURITY_POLICY]
			.to_str()
			.unwrap()
			.contains("script-src 'self'")
	);
	assert_eq!(
		to_bytes(response.into_body(), 64 * 1024).await.unwrap(),
		include_str!("../commander.js").as_bytes(),
	);
}
