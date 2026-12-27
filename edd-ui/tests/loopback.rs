//! The whole server against a synthetic API, both on ephemeral loopback ports.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use axum::{
	Router,
	body::{Body, Bytes},
	extract::{Path, Request, State},
	http::{HeaderMap, StatusCode, header},
	response::{IntoResponse, Response},
	routing::{any, get, post},
};
use flate2::read::GzDecoder;
use futures_util::{StreamExt, stream};
use hyper_util::rt::TokioIo;
use std::{
	convert::Infallible,
	io::Read as _,
	net::SocketAddr,
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
	time::Duration,
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	sync::watch,
	task::JoinHandle,
	time::timeout,
};

const TOKEN: &str = "synthetic-reader-token-0123456789";
const COOKIE: &str = "__Host-eddington_session=synthetic";
const ADMIN: &str = "__Host-eddington_session=administrator";
const SYSTEM: &str = r#"{"kind":"planet","name":"Synthetic 1"},"#;
const SOON: Duration = Duration::from_secs(4);

/// Reports the headers that the access rules depend on.
async fn echo(headers: HeaderMap) -> String {
	["authorization", "origin", "host"]
		.map(|name| {
			headers
				.get(name)
				.map_or("-", |value| value.to_str().unwrap())
				.to_owned()
		})
		.join("|")
}

/// Answers with what it was asked, and with what the access rules depend on.
async fn public_search(headers: HeaderMap, body: String) -> (StatusCode, String) {
	let callers = headers.get_all("x-forwarded-for").iter();
	let callers: Vec<_> = callers.map(|value| value.to_str().unwrap()).collect();
	let callers = callers.join(";");
	let answer = format!("{}|{callers}|{body}", echo(headers).await);
	(StatusCode::FORBIDDEN, answer)
}

async fn events() -> Response {
	let first = stream::iter([Ok::<_, Infallible>(Bytes::from_static(b"data: 1\n\n"))]);
	(
		[(header::CONTENT_TYPE, "text/event-stream")],
		Body::from_stream(first.chain(stream::pending())),
	)
		.into_response()
}

/// Accepts any upgrade and echoes its bytes.
async fn upgrade(mut request: Request) -> Response {
	let upgrade = request
		.extensions_mut()
		.remove::<hyper::upgrade::OnUpgrade>()
		.unwrap();
	tokio::spawn(async move {
		let (mut read, mut write) = tokio::io::split(TokioIo::new(upgrade.await.unwrap()));
		let _ = tokio::io::copy(&mut read, &mut write).await;
	});
	(
		StatusCode::SWITCHING_PROTOCOLS,
		[
			(header::CONNECTION, "Upgrade"),
			(header::UPGRADE, "websocket"),
			(header::SEC_WEBSOCKET_ACCEPT, "synthetic"),
		],
	)
		.into_response()
}

struct Fixture {
	ui: SocketAddr,
	api: SocketAddr,
	asked: Arc<AtomicUsize>,
	stop: watch::Sender<bool>,
	server: JoinHandle<anyhow::Result<()>>,
	_directory: tempfile::TempDir,
}

/// The API's answer about a session, which counts the questions.
async fn session(State(asked): State<Arc<AtomicUsize>>, headers: HeaderMap) -> StatusCode {
	asked.fetch_add(1, Ordering::Relaxed);
	let good = headers.get("cookie").is_some_and(|value| value == COOKIE)
		&& headers
			.get("sec-fetch-site")
			.is_none_or(|site| site == "same-origin");
	if good {
		StatusCode::NO_CONTENT
	} else {
		StatusCode::UNAUTHORIZED
	}
}

async fn maintenance_session(headers: HeaderMap) -> (StatusCode, &'static str) {
	if headers.get("cookie").is_some_and(|value| value == ADMIN) {
		(StatusCode::NO_CONTENT, "")
	} else {
		(StatusCode::FORBIDDEN, r#"{"error":"admin_required"}"#)
	}
}

async fn fixture() -> Fixture {
	with_options(&[], false).await
}

async fn with_options(options: &[&str], api_has_accounts: bool) -> Fixture {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let api = listener.local_addr().unwrap();
	let asked = Arc::new(AtomicUsize::new(0));
	let routes = Router::new()
		.route("/v1/dashboard/eddn", get(echo))
		.route("/v1/commander/context", get(echo))
		.route("/v1/dashboard/commander/unsold-data", get(echo))
		.route("/v1/commander/unsold-data", get(echo))
		.route("/v1/collector/events", post(|body: Bytes| async { body }))
		.route("/v1/public/search/systems", post(public_search))
		.route(
			"/v1/galaxy/system/{address}",
			get(|Path(address): Path<u64>| async move {
				if address == 0 {
					return Err(StatusCode::NOT_FOUND);
				}
				Ok(([(header::CACHE_CONTROL, "no-store")], SYSTEM.repeat(1000)))
			}),
		)
		.route("/v1/dashboard/events", get(events))
		.route("/v1/dashboard/events/ws", any(upgrade))
		.route(
			"/dashboard/session",
			get(move || async move { format!(r#"{{"accounts":{api_has_accounts}}}"#) }),
		)
		.route("/v1/account/sign-out", post(|body: Bytes| async { body }))
		.route(
			"/v1/account/session",
			get(session).with_state(Arc::clone(&asked)),
		)
		.route("/v1/account/session/maintenance", get(maintenance_session));
	tokio::spawn(async move { axum::serve(listener, routes).await });

	let directory = tempfile::tempdir().unwrap();
	let token = directory.path().join("reader.token");
	std::fs::write(&token, TOKEN).unwrap();
	let settings = edd_ui::Settings::parse_from(
		[
			"edd-ui",
			"--no-config",
			&format!("--upstream=http://{api}"),
			&format!("--reader-token-file={}", token.display()),
		]
		.into_iter()
		.chain(options.iter().copied())
		.map(Into::into)
		.collect(),
	)
	.unwrap();
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let ui = listener.local_addr().unwrap();
	let (stop, stopping) = watch::channel(false);
	Fixture {
		ui,
		api,
		asked,
		stop,
		server: tokio::spawn(settings.serve(listener, stopping)),
		_directory: directory,
	}
}

impl Fixture {
	fn get(&self, path: &str) -> reqwest::RequestBuilder {
		client().get(format!("http://{}{path}", self.ui))
	}

	async fn ends(self) {
		timeout(SOON, self.server).await.unwrap().unwrap().unwrap();
	}
}

fn client() -> reqwest::Client {
	reqwest::Client::builder()
		.no_proxy()
		.no_gzip()
		.build()
		.unwrap()
}

async fn text(request: reqwest::RequestBuilder) -> String {
	request.send().await.unwrap().text().await.unwrap()
}

#[tokio::test]
async fn proxies_under_the_right_identity() {
	let fixture = fixture().await;
	let (ui, api) = (fixture.ui, fixture.api);
	let origin = format!("http://{ui}");
	let dashboard = fixture
		.get("/v1/dashboard/eddn")
		.header("origin", &origin)
		.bearer_auth("from-the-browser");
	assert_eq!(
		text(dashboard).await,
		format!("Bearer {TOKEN}|http://{api}|{api}")
	);
	// The unsold-data card reads its dashboard alias under the server's credential.
	let unsold = fixture
		.get("/v1/dashboard/commander/unsold-data")
		.header("origin", &origin);
	assert_eq!(
		text(unsold).await,
		format!("Bearer {TOKEN}|http://{api}|{api}")
	);
	// Other routes never receive the server's credential.
	for path in ["/v1/commander/context", "/v1/commander/unsold-data"] {
		assert_eq!(
			text(fixture.get(path)).await,
			format!("-|-|{api}"),
			"{path}"
		);
	}
	let upload = vec![b'x'; 300_000];
	let echoed = client()
		.post(format!("{origin}/v1/collector/events"))
		.body(upload.clone())
		.send()
		.await
		.unwrap();
	assert_eq!(echoed.bytes().await.unwrap(), upload);
	fixture.stop.send(true).unwrap();
	fixture.ends().await;
}

#[tokio::test]
async fn only_public_facts_about_a_system_are_compressed() {
	let fixture = fixture().await;
	let ask = |path: &str, coding: &str| {
		let request = fixture.get(path).header("accept-encoding", coding);
		async { request.send().await.unwrap() }
	};
	let system = "/v1/galaxy/system/1";
	for (path, coding, packed) in [
		(system, "br, gzip", true),
		(system, "br", false),
		("/v1/galaxy/system/0", "gzip", false),
		("/v1/dashboard/eddn", "gzip", false),
		("/v1/commander/context", "gzip", false),
	] {
		let answer = ask(path, coding).await;
		let encoding = answer.headers().get("content-encoding");
		assert_eq!(encoding.is_some(), packed, "{path} {coding}");
	}
	let answer = ask(system, "gzip").await;
	assert_eq!(answer.headers()["cache-control"], "no-store");
	assert_eq!(answer.headers()["vary"], "accept-encoding");
	let packed = answer.bytes().await.unwrap();
	assert!(packed.len() * 10 < SYSTEM.len() * 1000);
	let mut unpacked = String::new();
	GzDecoder::new(&*packed)
		.read_to_string(&mut unpacked)
		.unwrap();
	assert_eq!(unpacked, SYSTEM.repeat(1000));
	fixture.stop.send(true).unwrap();
	fixture.ends().await;
}

#[tokio::test]
async fn worker_status_needs_permission_to_read_maintenance() {
	let fixture = with_options(&["--accounts"], true).await;
	let status = "/v1/dashboard/galaxy/eddn-status";
	// An answer about the session alone does not open it.
	let tiles = fixture.get("/v1/dashboard/galaxy/explorer");
	let tiles = tiles.header("cookie", COOKIE).send().await.unwrap();
	assert_eq!(tiles.status(), 200);
	for (cookie, expected) in [(COOKIE, 403), (ADMIN, 200), (COOKIE, 403)] {
		for method in [reqwest::Method::GET, reqwest::Method::HEAD] {
			let answer = client()
				.request(method, format!("http://{}{status}", fixture.ui))
				.header("cookie", cookie)
				.send()
				.await
				.unwrap();
			assert_eq!(answer.status(), expected, "{cookie}");
		}
	}
	let refused = text(fixture.get(status).header("cookie", COOKIE)).await;
	assert_eq!(refused, r#"{"error":"admin_required"}"#);
	fixture.stop.send(true).unwrap();
	fixture.ends().await;
}

#[tokio::test]
async fn accounts_need_a_session_that_the_api_confirms() {
	let fixture = with_options(&["--accounts"], true).await;
	let native = "/v1/dashboard/galaxy/explorer";
	let proxied = "/v1/dashboard/eddn";
	for path in [native, proxied] {
		for request in [
			fixture.get(path),
			fixture.get(path).bearer_auth(TOKEN),
			fixture.get(path).header("cookie", "other=1"),
			fixture
				.get(path)
				.header("cookie", COOKIE)
				.header("sec-fetch-site", "cross-site"),
		] {
			assert_eq!(request.send().await.unwrap().status(), 401, "{path}");
		}
	}
	let asked = fixture.asked.load(Ordering::Relaxed);
	for path in [native, native, proxied] {
		let answer = fixture.get(path).header("cookie", COOKIE).send().await;
		assert_eq!(answer.unwrap().status(), 200, "{path}");
	}
	// One page's requests share an answer.
	assert_eq!(fixture.asked.load(Ordering::Relaxed), asked + 1);
	// The API judges the browser's own origin, and never sees the server's token.
	let request = fixture
		.get(proxied)
		.header("cookie", COOKIE)
		.header("origin", "https://ui.example.test");
	assert_eq!(
		text(request).await,
		format!("-|https://ui.example.test|{}", fixture.api)
	);
	assert_eq!(
		text(fixture.get("/dashboard/session")).await,
		r#"{"trusted_devices":false,"accounts":true}"#
	);
	// After a change, the API is asked again.
	let asked = fixture.asked.load(Ordering::Relaxed);
	let sign_out = |body: Vec<u8>| {
		client()
			.post(format!("http://{}/v1/account/sign-out", fixture.ui))
			.body(body)
			.send()
	};
	let echoed = sign_out(b"{}".to_vec()).await.unwrap();
	assert_eq!(echoed.bytes().await.unwrap(), "{}");
	let answer = fixture.get(native).header("cookie", COOKIE).send().await;
	assert_eq!(answer.unwrap().status(), 200);
	assert_eq!(fixture.asked.load(Ordering::Relaxed), asked + 1);
	// A body that the API would refuse doesn't reach it.
	let large = sign_out(vec![b'x'; 65 * 1024]).await.unwrap();
	assert_eq!(large.status(), 400);
	fixture.stop.send(true).unwrap();
	fixture.ends().await;
}

#[tokio::test]
async fn public_searches_are_answered_by_the_api_alone() {
	for (options, api_has_accounts) in [
		(&["--accounts"][..], true),
		(&[], true),
		(&[], false),
		(&["--no-dashboard-trusted-devices"], false),
	] {
		let fixture = with_options(options, api_has_accounts).await;
		// Nobody is asked for a session, and the server's own token stays here. The
		// answer is the one that a direct request gets, a refusal too.
		// Only the caller's address is added, for the limits of each caller.
		for (server, callers) in [
			(fixture.ui, "192.0.2.1, 127.0.0.1"),
			(fixture.api, "192.0.2.1"),
		] {
			let answer = client()
				.post(format!("http://{server}/v1/public/search/systems"))
				.header("x-forwarded-for", "192.0.2.1")
				.header("connection", "x-forwarded-for")
				.body(r#"{"limit":1}"#)
				.send()
				.await
				.unwrap();
			assert_eq!(answer.status(), 403, "{options:?}");
			let expected = format!("-|-|{}|{callers}|{{\"limit\":1}}", fixture.api);
			assert_eq!(answer.text().await.unwrap(), expected, "{options:?}");
		}
		assert_eq!(fixture.asked.load(Ordering::Relaxed), 0);
		fixture.stop.send(true).unwrap();
		fixture.ends().await;
	}
}

#[tokio::test]
async fn a_dashboard_without_accounts_is_closed_when_the_api_has_them() {
	for options in [&[][..], &["--no-dashboard-trusted-devices"]] {
		let fixture = with_options(options, true).await;
		for path in ["/v1/dashboard/galaxy/explorer", "/v1/dashboard/eddn"] {
			let answer = fixture.get(path).bearer_auth(TOKEN).send().await.unwrap();
			assert_eq!(answer.status(), 403, "{path} {options:?}");
		}
		// Tools hold the reader token themselves, and the API checks it.
		let tool = fixture.get("/v1/commander/context").bearer_auth("tool");
		assert_eq!(text(tool).await, format!("Bearer tool|-|{}", fixture.api));
		fixture.stop.send(true).unwrap();
		fixture.ends().await;
	}
}

#[tokio::test]
async fn shutdown_ends_open_event_streams() {
	let fixture = fixture().await;
	let mut events = fixture.get("/v1/dashboard/events").send().await.unwrap();
	assert_eq!(events.chunk().await.unwrap().unwrap(), "data: 1\n\n");
	fixture.stop.send(true).unwrap();
	assert!(
		timeout(SOON, events.chunk())
			.await
			.unwrap()
			.unwrap()
			.is_none()
	);
	fixture.ends().await;
}

#[tokio::test]
async fn bridges_web_sockets_until_the_sender_is_dropped() {
	let fixture = fixture().await;
	let ui = fixture.ui;
	let open = async |origin: &str| {
		let mut socket = TcpStream::connect(ui).await.unwrap();
		let request = format!(
			"GET /v1/dashboard/events/ws HTTP/1.1\r\nHost: {ui}\r\nOrigin: {origin}\r\n\
			Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
			Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
		);
		socket.write_all(request.as_bytes()).await.unwrap();
		let mut head = Vec::new();
		while !head.ends_with(b"\r\n\r\n") {
			head.push(timeout(SOON, socket.read_u8()).await.unwrap().unwrap());
		}
		(socket, String::from_utf8(head).unwrap())
	};
	let (_, refused) = open("http://evil.test").await;
	assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
	let (mut socket, accepted) = open(&format!("http://{ui}")).await;
	assert!(accepted.starts_with("HTTP/1.1 101"), "{accepted}");
	assert!(accepted.contains("synthetic"));
	socket.write_all(b"frame").await.unwrap();
	let mut frame = [0; 5];
	timeout(SOON, socket.read_exact(&mut frame))
		.await
		.unwrap()
		.unwrap();
	assert_eq!(&frame, b"frame");
	let Fixture { stop, server, .. } = fixture;
	drop(stop);
	timeout(SOON, server).await.unwrap().unwrap().unwrap();
	timeout(SOON, socket.read_u8()).await.unwrap().unwrap_err();
}
