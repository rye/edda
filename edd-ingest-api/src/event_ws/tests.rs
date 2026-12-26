use crate::{App, Credentials, Store, dashboard, http_boundary, routes, store_reads, tests::Temp};
use axum::{
	Router,
	body::Body,
	http::{Request, StatusCode, header},
};
use edd_domain::CommanderId;
use edd_events::{Hub, JournalEvent, MAX_FRAME_BYTES, MAX_SUBSCRIBERS, StateSnapshot};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
	net::SocketAddr,
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};
use tokio::{
	net::{TcpListener, TcpStream},
	sync::watch,
	task::JoinHandle,
	time::timeout,
};
use tokio_tungstenite::{
	MaybeTlsStream, WebSocketStream, connect_async,
	tungstenite::{Error, Message, client::IntoClientRequest, protocol::frame::coding::CloseCode},
};
use tower::ServiceExt;

const COMMANDER: &str = "/v1/commander/events/ws";
const DASHBOARD: &str = "/v1/dashboard/events/ws";
pub(crate) const COLLECTOR: &str = "synthetic-transport-test-token";
pub(crate) const READER: &str = "synthetic-private-test-token";
const PREVIOUS: &str = "synthetic-previous-reader-token";
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(crate) struct Fixture {
	_temp: Temp,
	pub(crate) address: SocketAddr,
	pub(crate) routes: Router,
	pub(crate) hub: Hub,
	pub(crate) shutdown: watch::Sender<bool>,
	server: JoinHandle<anyhow::Result<()>>,
}

impl Fixture {
	async fn new(previous_deadline: Option<Instant>) -> Self {
		Self::with_dashboard(true, previous_deadline).await
	}

	pub(crate) async fn with_dashboard(
		trusted_devices: bool,
		previous_deadline: Option<Instant>,
	) -> Self {
		let options = dashboard::Options {
			trusted_devices,
			..Default::default()
		};
		Self::with_options(&options, previous_deadline).await
	}

	pub(crate) async fn with_options(
		options: &dashboard::Options,
		previous_deadline: Option<Instant>,
	) -> Self {
		let temp = Temp::new();
		let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		let hub = Hub::new(10);
		let (shutdown, receiver) = watch::channel(false);
		let mut credentials = Credentials::new(COLLECTOR, READER, None, false).unwrap();
		if let Some(deadline) = previous_deadline {
			credentials.reader = credentials
				.reader
				.with_previous_for_test(PREVIOUS, deadline);
		}
		let app = App {
			store: Arc::new(Mutex::new(store)).into(),
			read_slots: store_reads::slots(),
			freshness: None,
			credentials,
			commander_id: CommanderId::new("synthetic").unwrap(),
			collector_id: Arc::new("collector".into()),
			hub: hub.clone(),
			shutdown: receiver.clone(),
		};
		let routes = routes::router(app.clone())
			.merge(dashboard::router_with_options(app, None, None, options).unwrap());
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let address = listener.local_addr().unwrap();
		let server = tokio::spawn(http_boundary::serve(
			listener,
			routes.clone(),
			receiver,
			None,
		));
		Self {
			_temp: temp,
			address,
			routes,
			hub,
			shutdown,
			server,
		}
	}

	pub(crate) async fn connect(
		&self,
		path: &str,
		headers: &[(&str, &str)],
	) -> Result<Client, Error> {
		let mut request = format!("ws://{}{path}", self.address)
			.into_client_request()
			.unwrap();
		for &(name, value) in headers {
			request.headers_mut().append(
				header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
				value.parse().unwrap(),
			);
		}
		let (socket, response) = timeout(IO_TIMEOUT, connect_async(request)).await.unwrap()?;
		assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
		Ok(socket)
	}

	async fn commander(&self) -> Client {
		self.connect(COMMANDER, &[("authorization", &bearer(READER))])
			.await
			.unwrap()
	}

	async fn sse(&self, query: &str) -> axum::response::Response {
		self.routes
			.clone()
			.oneshot(
				Request::get(format!("/v1/commander/events{query}"))
					.header(header::AUTHORIZATION, bearer(READER))
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap()
	}
}

impl Drop for Fixture {
	fn drop(&mut self) {
		self.shutdown.send_replace(true);
		self.server.abort();
	}
}

pub(crate) fn bearer(token: &str) -> String {
	format!("Bearer {token}")
}

pub(crate) fn rejected(result: Result<Client, Error>, expected: StatusCode) {
	let Err(Error::Http(response)) = result else {
		panic!("expected HTTP rejection, got {result:?}");
	};
	assert_eq!(response.status(), expected);
}

async fn next(socket: &mut Client, wait: Duration) -> Message {
	timeout(wait, socket.next())
		.await
		.unwrap()
		.unwrap()
		.unwrap()
}

pub(crate) async fn text(socket: &mut Client) -> String {
	let Message::Text(text) = next(socket, IO_TIMEOUT).await else {
		panic!("expected JSON text");
	};
	text.to_string()
}

async fn json_frame(socket: &mut Client) -> Value {
	serde_json::from_str(&text(socket).await).unwrap()
}

pub(crate) async fn assert_close(socket: &mut Client, expected: CloseCode) {
	let Message::Close(Some(frame)) = next(socket, IO_TIMEOUT).await else {
		panic!("expected a WebSocket close frame");
	};
	assert_eq!(frame.code, expected, "{}", frame.reason);
	// Tungstenite queues the peer's close reply automatically.
	let _ = socket.flush().await;
}

async fn sse_text(sse: &mut axum::body::BodyDataStream) -> String {
	sse_data(sse, "event: edda\ndata: ").await
}

pub(crate) async fn sse_data(sse: &mut axum::body::BodyDataStream, prefix: &str) -> String {
	let bytes = timeout(IO_TIMEOUT, sse.next())
		.await
		.unwrap()
		.unwrap()
		.unwrap();
	std::str::from_utf8(&bytes)
		.unwrap()
		.strip_prefix(prefix)
		.unwrap()
		.strip_suffix("\n\n")
		.unwrap()
		.to_owned()
}

async fn assert_parity(
	socket: &mut Client,
	sse: &mut axum::body::BodyDataStream,
	kind: &str,
) -> Value {
	let sse = sse_text(sse).await;
	assert_eq!(text(socket).await, sse);
	let frame: Value = serde_json::from_str(&sse).unwrap();
	assert_eq!(frame["type"], kind);
	frame
}

fn publish(hub: &Hub, sequence: u64, kind: &str) {
	assert!(hub.publish(JournalEvent {
		id: sequence.to_string(),
		sequence,
		kind: kind.into(),
		observed_at: None,
		received_at_unix: 0,
		system_address: Some(u64::MAX.to_string()),
		payload: json!({"event":kind,"SystemAddress":u64::MAX}),
		replay: false,
	}));
}

#[tokio::test]
async fn websocket_frames_match_sse_byte_for_byte() {
	let fixture = Fixture::new(None).await;
	publish(&fixture.hub, 11, "Location");
	let response = fixture.sse("?types=Location").await;
	assert_eq!(response.status(), StatusCode::OK);
	let mut sse = response.into_body().into_data_stream();
	let mut socket = fixture
		.connect(
			&format!("{COMMANDER}?types=Location"),
			&[("authorization", &bearer(READER))],
		)
		.await
		.unwrap();

	let ready = assert_parity(&mut socket, &mut sse, "ready").await;
	assert_eq!(
		ready,
		json!({"type":"ready","schema_version":1,"live_only":true,"latest_sequence":11})
	);
	publish(&fixture.hub, 12, "Bounty");
	publish(&fixture.hub, 13, "Location");
	let event = assert_parity(&mut socket, &mut sse, "event").await;
	assert_eq!(event["event"]["sequence"], 13);

	assert!(fixture.hub.snapshot(StateSnapshot {
		topic: "exploration".into(),
		sequence: 14,
		system_address: None,
		payload: json!({"opportunities":[]}),
	}));
	let snapshot = assert_parity(&mut socket, &mut sse, "snapshot").await;
	assert_eq!(snapshot["snapshot"]["sequence"], 14);
	// Oversized snapshots yield a coalesced invalidation and one lag notice.
	// This triggers lag on both transports without depending on socket buffers.
	assert!(!fixture.hub.snapshot(StateSnapshot {
		topic: "exploration".into(),
		sequence: 15,
		system_address: None,
		payload: json!({"oversized":"x".repeat(MAX_FRAME_BYTES)}),
	}));
	// An idle receiver may already be waiting for the snapshot when lag accrues.
	let mut ws_frames = [text(&mut socket).await, text(&mut socket).await];
	let mut sse_frames = [sse_text(&mut sse).await, sse_text(&mut sse).await];
	ws_frames.sort();
	sse_frames.sort();
	assert_eq!(ws_frames, sse_frames);
	assert!(ws_frames.iter().any(|frame| {
		serde_json::from_str::<Value>(frame).unwrap() == json!({"type":"lagged","dropped":1})
	}));
}

#[tokio::test]
async fn websocket_handshake_enforces_reader_audience_and_stream_options() {
	let fixture = Fixture::new(None).await;
	rejected(
		fixture
			.connect(COMMANDER, &[("authorization", &bearer(COLLECTOR))])
			.await,
		StatusCode::UNAUTHORIZED,
	);
	rejected(
		fixture
			.connect(
				&format!("{COMMANDER}?types=bad%20type"),
				&[("authorization", &bearer(READER))],
			)
			.await,
		StatusCode::BAD_REQUEST,
	);
	rejected(
		fixture
			.connect(
				COMMANDER,
				&[("authorization", &bearer(READER)), ("last-event-id", "10")],
			)
			.await,
		StatusCode::BAD_REQUEST,
	);
	let mut socket = fixture.commander().await;
	assert_eq!(json_frame(&mut socket).await["type"], "ready");
}

#[tokio::test]
async fn dashboard_websocket_requires_matching_origin() {
	let fixture = Fixture::new(None).await;
	let origin = format!("http://{}", fixture.address);
	for headers in [
		vec![],
		vec![("origin", "http://unrelated.example")],
		vec![("origin", "null")],
		vec![
			("origin", origin.as_str()),
			("origin", "http://unrelated.example"),
		],
		vec![
			("origin", origin.as_str()),
			("sec-fetch-site", "cross-site"),
		],
	] {
		rejected(
			fixture.connect(DASHBOARD, &headers).await,
			StatusCode::FORBIDDEN,
		);
	}
	let mut socket = fixture
		.connect(DASHBOARD, &[("origin", &origin)])
		.await
		.unwrap();
	assert_eq!(json_frame(&mut socket).await["type"], "ready");
}

#[tokio::test]
async fn websocket_and_sse_share_capacity_and_subscribe_replaces_filter_at_capacity() {
	let fixture = Fixture::new(None).await;
	let mut sse = Vec::new();
	for _ in 0..MAX_SUBSCRIBERS {
		let response = fixture.sse("").await;
		assert_eq!(response.status(), StatusCode::OK);
		sse.push(response);
	}
	rejected(
		fixture
			.connect(COMMANDER, &[("authorization", &bearer(READER))])
			.await,
		StatusCode::TOO_MANY_REQUESTS,
	);
	drop(sse);
	let mut sockets = Vec::new();
	for _ in 0..MAX_SUBSCRIBERS {
		sockets.push(fixture.commander().await);
	}
	assert_eq!(
		fixture.sse("").await.status(),
		StatusCode::TOO_MANY_REQUESTS
	);

	let socket = &mut sockets[0];
	assert_eq!(json_frame(socket).await["type"], "ready");
	socket
		.send(Message::Text(
			r#"{"v":1,"type":"subscribe","types":["FSDJump"]}"#.into(),
		))
		.await
		.unwrap();
	assert_eq!(json_frame(socket).await["latest_sequence"], 10);
	publish(&fixture.hub, 11, "Location");
	publish(&fixture.hub, 12, "FSDJump");
	assert_eq!(json_frame(socket).await["event"]["sequence"], 12);
	assert_eq!(
		fixture.sse("").await.status(),
		StatusCode::TOO_MANY_REQUESTS
	);

	socket
		.send(Message::Text(
			r#"{"v":1,"type":"subscribe","types":[]}"#.into(),
		))
		.await
		.unwrap();
	assert_eq!(json_frame(socket).await["latest_sequence"], 12);
	publish(&fixture.hub, 13, "Location");
	assert_eq!(json_frame(socket).await["event"]["sequence"], 13);
}

#[tokio::test]
async fn websocket_closes_for_invalid_or_oversized_client_messages() {
	let fixture = Fixture::new(None).await;
	let invalid_text = [
		r#"{"v":2,"type":"subscribe","types":[]}"#.into(),
		r#"{"v":1,"type":"unknown","types":[]}"#.into(),
		r#"{"v":1,"type":"subscribe","types":[],"extra":true}"#.into(),
		r#"{"v":1,"type":"subscribe","types":["Location,Scan"]}"#.into(),
		r#"{"v":1,"type":"subscribe","types":[""]}"#.into(),
		json!({"v":1,"type":"subscribe","types":vec!["Location";65]}).to_string(),
		"{".into(),
	];
	let boundary = format!(
		r#"{{"v":1,"type":"subscribe","types":[]}}{}"#,
		" ".repeat(4096)
	);
	let boundary = &boundary[..4096];
	for message in invalid_text
		.into_iter()
		.map(|text| Message::Text(text.into()))
		.chain([
			Message::Binary(vec![0].into()),
			Message::Text(format!("{boundary} ").into()),
		]) {
		let mut socket = fixture.commander().await;
		assert_eq!(json_frame(&mut socket).await["type"], "ready");
		socket.send(message).await.unwrap();
		assert_close(&mut socket, CloseCode::Policy).await;
	}
	let mut socket = fixture.commander().await;
	assert_eq!(json_frame(&mut socket).await["type"], "ready");
	socket.send(Message::Text(boundary.into())).await.unwrap();
	assert_eq!(json_frame(&mut socket).await["type"], "ready");
}

#[tokio::test]
async fn websocket_pings_and_shuts_down_cleanly() {
	let mut fixture = Fixture::new(None).await;
	let mut socket = fixture.commander().await;
	assert_eq!(json_frame(&mut socket).await["type"], "ready");
	socket
		.send(Message::Ping(vec![1, 2, 3].into()))
		.await
		.unwrap();
	assert_eq!(
		next(&mut socket, IO_TIMEOUT).await,
		Message::Pong(vec![1, 2, 3].into())
	);
	assert!(matches!(
		next(&mut socket, super::EVENT_KEEPALIVE + IO_TIMEOUT).await,
		Message::Ping(_)
	));
	socket.flush().await.unwrap(); // Automatic Pong.
	fixture.shutdown.send_replace(true);
	assert_close(&mut socket, CloseCode::Away).await;
	timeout(IO_TIMEOUT, &mut fixture.server)
		.await
		.unwrap()
		.unwrap()
		.unwrap();
}

#[tokio::test]
async fn websocket_closes_when_the_reader_overlap_deadline_expires() {
	let fixture = Fixture::new(Some(Instant::now() + Duration::from_secs(2))).await;
	let mut socket = fixture
		.connect(COMMANDER, &[("authorization", &bearer(PREVIOUS))])
		.await
		.unwrap();
	assert_eq!(json_frame(&mut socket).await["type"], "ready");
	assert_close(&mut socket, CloseCode::Policy).await;
	rejected(
		fixture
			.connect(COMMANDER, &[("authorization", &bearer(PREVIOUS))])
			.await,
		StatusCode::UNAUTHORIZED,
	);
}
