use super::now;
use crate::event_ws::tests::{
	COLLECTOR, Fixture, READER, assert_close, bearer, rejected, sse_data, text,
};
use axum::{
	body::Body,
	http::{Request, StatusCode, header},
	response::Response,
};
use edda_events::{JournalEvent, MAX_SUBSCRIBERS, StateSnapshot};
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, protocol::frame::coding::CloseCode};
use tower::ServiceExt;

const SSE: &str = "/v1/dashboard/announcements";
const WS: &str = "/v1/dashboard/announcements/ws";
const DATA: &str = "event: announcement\ndata: ";

async fn get(fixture: &Fixture, path: &str, credential: Option<&str>) -> Response {
	let mut request = Request::get(path);
	if let Some(credential) = credential {
		request = request.header(header::AUTHORIZATION, bearer(credential));
	}
	fixture
		.routes
		.clone()
		.oneshot(request.body(Body::empty()).unwrap())
		.await
		.unwrap()
}

#[tokio::test]
async fn websocket_matches_bearer_sse_including_retraction() {
	let fixture = Fixture::with_dashboard(false, None).await;
	let origin = format!("http://{}", fixture.address);
	let mut socket = fixture
		.connect(
			WS,
			&[("origin", &origin), ("authorization", &bearer(READER))],
		)
		.await
		.unwrap();
	let response = get(&fixture, SSE, Some(READER)).await;
	assert_eq!(response.status(), StatusCode::OK);
	let mut sse = response.into_body().into_data_stream();
	let ready = sse_data(&mut sse, DATA).await;
	assert_eq!(text(&mut socket).await, ready);
	assert_eq!(
		serde_json::from_str::<Value>(&ready).unwrap(),
		json!({
			"type":"ready", "schema_version":edda_events::STREAM_SCHEMA_VERSION,
			"live_only":true, "latest_sequence":10
		})
	);

	let at = chrono::DateTime::from_timestamp(i64::try_from(now()).unwrap(), 0)
		.unwrap()
		.to_rfc3339();
	assert!(fixture.hub.snapshot(StateSnapshot {
		topic: "exploration".into(),
		sequence: 11,
		system_address: Some("42".into()),
		payload: json!({"opportunities":[{
			"id":"bio:fixture", "evidence_key":"facts", "rule_version":1, "system_address":"42",
			"body_id":7, "body_name":"Example", "biological_signals":2, "was_mapped":false,
			"footfall_status":"reported_absent", "reason_codes":[], "observed_at":at,
			"source_sequence":11, "evidence_change_sequence":11, "evidence_change_observed_at":at,
			"landable_observed_at":at, "biology_observed_at":at, "explanation":"", "speech_text":""
		}]}),
	}));
	let speak = sse_data(&mut sse, DATA).await;
	assert_eq!(text(&mut socket).await, speak);
	assert_eq!(
		serde_json::from_str::<Value>(&speak).unwrap()["priority"],
		1
	);

	assert!(fixture.hub.publish(JournalEvent {
		id: "departure".into(),
		sequence: 12,
		kind: "FSDJump".into(),
		observed_at: Some(at),
		received_at_unix: now(),
		system_address: Some("43".into()),
		replay: false,
		payload: json!({"event":"FSDJump","StarSystem":"Next","SystemAddress":43}),
	}));
	let retract = sse_data(&mut sse, DATA).await;
	assert_eq!(text(&mut socket).await, retract);
	assert_eq!(
		serde_json::from_str::<Value>(&retract).unwrap(),
		json!({
			"type":"retract", "id":"bio:fixture:facts"
		})
	);
	let jump = sse_data(&mut sse, DATA).await;
	assert_eq!(text(&mut socket).await, jump);
	assert_eq!(
		serde_json::from_str::<Value>(&jump).unwrap()["id"],
		"departure"
	);

	socket
		.send(Message::Text("subscribe".into()))
		.await
		.unwrap();
	assert_close(&mut socket, CloseCode::Policy).await;
}

#[tokio::test]
async fn routes_enforce_reader_or_trusted_origin() {
	let fixture = Fixture::with_dashboard(false, None).await;
	assert_eq!(
		get(&fixture, SSE, None).await.status(),
		StatusCode::UNAUTHORIZED
	);
	assert_eq!(
		get(&fixture, SSE, Some(COLLECTOR)).await.status(),
		StatusCode::UNAUTHORIZED
	);
	let origin = format!("http://{}", fixture.address);
	rejected(
		fixture.connect(WS, &[("origin", &origin)]).await,
		StatusCode::UNAUTHORIZED,
	);
	rejected(
		fixture
			.connect(
				WS,
				&[("origin", &origin), ("authorization", &bearer(COLLECTOR))],
			)
			.await,
		StatusCode::UNAUTHORIZED,
	);

	let fixture = Fixture::with_dashboard(true, None).await;
	rejected(fixture.connect(WS, &[]).await, StatusCode::FORBIDDEN);
	rejected(
		fixture
			.connect(WS, &[("origin", "https://other.invalid")])
			.await,
		StatusCode::FORBIDDEN,
	);
	let origin = format!("http://{}", fixture.address);
	let mut socket = fixture.connect(WS, &[("origin", &origin)]).await.unwrap();
	assert_eq!(
		serde_json::from_str::<Value>(&text(&mut socket).await).unwrap()["type"],
		"ready"
	);
	assert_eq!(get(&fixture, SSE, None).await.status(), StatusCode::OK);
	fixture.shutdown.send_replace(true);
	assert_close(&mut socket, CloseCode::Away).await;
}

#[tokio::test]
async fn voice_transports_share_event_subscriber_cap() {
	let fixture = Fixture::with_dashboard(true, None).await;
	let origin = format!("http://{}", fixture.address);
	let mut slots = Vec::new();
	for _ in 0..MAX_SUBSCRIBERS - 1 {
		let response = get(&fixture, "/v1/dashboard/events", None).await;
		assert_eq!(response.status(), StatusCode::OK);
		slots.push(response);
	}
	let voice = get(&fixture, SSE, None).await;
	assert_eq!(voice.status(), StatusCode::OK);
	rejected(
		fixture.connect(WS, &[("origin", &origin)]).await,
		StatusCode::TOO_MANY_REQUESTS,
	);
	drop(voice);
	let mut socket = fixture.connect(WS, &[("origin", &origin)]).await.unwrap();
	let _ = text(&mut socket).await;
	assert_eq!(
		get(&fixture, SSE, None).await.status(),
		StatusCode::TOO_MANY_REQUESTS
	);
	assert_eq!(
		get(&fixture, "/v1/dashboard/events", None).await.status(),
		StatusCode::TOO_MANY_REQUESTS
	);
}
