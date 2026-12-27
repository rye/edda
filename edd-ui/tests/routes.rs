//! Requests to the router itself: no listener, upstream or database.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use axum::{
	Router,
	body::{Body, to_bytes},
	http::{Request, Response},
};
use flate2::read::GzDecoder;
use std::{io::Read, path::Path};
use tokio::sync::watch;
use tower::ServiceExt;

const TOKEN: &str = "synthetic-reader-token-0123456789";

fn router(args: &[&str]) -> Router {
	let input = ["edd-ui", "--no-config"].iter().chain(args);
	let settings = edd_ui::Settings::parse_from(input.map(Into::into).collect()).unwrap();
	settings.router(watch::channel(false).1).unwrap()
}

async fn send(app: &Router, method: &str, path: &str, headers: &[(&str, &str)]) -> Response<Body> {
	let mut request = Request::builder().method(method).uri(path);
	for (name, value) in headers {
		request = request.header(*name, *value);
	}
	let request = request.body(Body::empty()).unwrap();
	app.clone().oneshot(request).await.unwrap()
}

async fn text(response: Response<Body>) -> String {
	let bytes = to_bytes(response.into_body(), 16 << 20).await.unwrap();
	String::from_utf8(bytes.to_vec()).unwrap()
}

fn token_file(directory: &Path) -> String {
	let path = directory.join("reader.token");
	std::fs::write(&path, format!("{TOKEN}\n")).unwrap();
	format!("--reader-token-file={}", path.display())
}

#[tokio::test]
async fn serves_the_react_pages_and_their_assets() {
	let app = router(&[]);
	for path in [
		"/",
		"/explorer",
		"/account",
		"/enroll",
		"/confirm",
		"/pair",
		"/backend/query-performance",
		"/system/18446744073709551615",
		"/station/128000001",
	] {
		let response = send(&app, "GET", path, &[]).await;
		assert_eq!(response.status(), 200, "{path}");
		assert_eq!(response.headers()["cache-control"], "no-cache");
		assert!(response.headers().contains_key("content-security-policy"));
		assert!(text(response).await.contains("/app.js\"></script>"));
	}
	for path in [
		"/next/legacy-bridge.js",
		"/sw.js",
		"/manifest.webmanifest",
		"/dashboard/icons/icon.svg",
		"/dashboard/app.js",
	] {
		let response = send(&app, "GET", path, &[]).await;
		assert_eq!(response.status(), 200, "{path}");
		assert!(!text(response).await.is_empty(), "{path}");
	}
	let legacy = text(send(&app, "GET", "/dashboard", &[]).await).await;
	assert!(legacy.contains("/next/legacy-bridge.js"));
	let moved = send(&app, "GET", "/ingest?a=1", &[]).await;
	assert_eq!(moved.status(), 302);
	assert_eq!(moved.headers()["location"], "/backend/ingest?a=1");
	for (method, path) in [
		("GET", "/missing"),
		("GET", "/backend/Bad"),
		("GET", "/system/Sol"),
		("GET", "/station/"),
		// Names of an earlier build, which has to say so and must not get other contents.
		("GET", "/next/app.js"),
		("GET", "/next/0123456789abcdef/app.js"),
		("POST", "/"),
	] {
		assert_eq!(send(&app, method, path, &[]).await.status(), 404, "{path}");
	}
}

/// The paths of the build's files that a page names.
async fn named(app: &Router) -> Vec<String> {
	let page = text(send(app, "GET", "/explorer", &[]).await).await;
	let paths = page.split('"').filter(|part| part.starts_with("/next/"));
	paths.map(Into::into).collect()
}

#[tokio::test]
async fn scripts_and_styles_are_compressed_and_kept() {
	let app = router(&[]);
	let paths = named(&app).await;
	assert!(paths.len() >= 3, "{paths:?}");
	for path in &paths {
		let plain = send(&app, "GET", path, &[]).await;
		assert!(!plain.headers().contains_key("content-encoding"));
		let plain = to_bytes(plain.into_body(), 16 << 20).await.unwrap();
		for (accepted, coding) in [
			("gzip, deflate, br, zstd", Some("br")),
			("gzip", Some("gzip")),
			("GZIP;q=0.5, br;q=0", Some("gzip")),
			("*", Some("br")),
			("br;q=0, *;q=0.1", Some("gzip")),
			("identity", None),
			("gzip;q=0, zstd", None),
			("brotli", None),
			("", None),
		] {
			let request = [("accept-encoding", accepted)];
			let response = send(&app, "GET", path, &request).await;
			assert_eq!(response.status(), 200, "{path}");
			let headers = response.headers().clone();
			assert_eq!(
				headers
					.get("content-encoding")
					.map(|value| value.to_str().unwrap()),
				coding,
				"{path} {accepted}"
			);
			assert_eq!(headers["vary"], "accept-encoding");
			assert_eq!(
				headers["cache-control"],
				"public, max-age=31536000, immutable"
			);
			let css = path.contains("/app.css");
			let expected = if css { "text/css" } else { "text/javascript" };
			let kind = headers["content-type"].to_str().unwrap();
			assert!(kind.starts_with(expected), "{path} {kind}");
			let body = to_bytes(response.into_body(), 16 << 20).await.unwrap();
			match coding {
				None => assert_eq!(body, plain),
				Some(_) => assert!(body.len() * 2 < plain.len(), "{path} {accepted}"),
			}
			if coding == Some("gzip") {
				let mut unpacked = Vec::new();
				GzDecoder::new(&*body).read_to_end(&mut unpacked).unwrap();
				assert_eq!(unpacked, plain);
			}
			let head = send(&app, "HEAD", path, &request).await;
			assert_eq!(
				head.headers().get("content-encoding"),
				headers.get("content-encoding")
			);
			assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
		}
	}
}

#[tokio::test]
async fn the_page_is_asked_for_each_time() {
	let app = router(&[]);
	let page = send(&app, "GET", "/explorer", &[]).await;
	let tag = page.headers()["etag"].to_str().unwrap().to_owned();
	let weak = format!("\"other\", W/{tag}");
	for (known, status) in [(tag.as_str(), 304), (&weak, 304), ("\"other\"", 200)] {
		let answer = send(&app, "GET", "/search", &[("if-none-match", known)]).await;
		assert_eq!(answer.status(), status, "{known}");
		assert_eq!(answer.headers()["etag"], tag.as_str());
		assert_eq!(answer.headers()["cache-control"], "no-cache");
		assert!(answer.headers().contains_key("content-security-policy"));
		assert_eq!(text(answer).await.is_empty(), status == 304);
	}
}

#[tokio::test]
async fn only_public_files_are_kept() {
	let app = router(&[]);
	for path in [
		"/manifest.webmanifest",
		"/dashboard/icons/icon.svg",
		"/next/audio/bed.mp3",
	] {
		let response = send(&app, "GET", path, &[]).await;
		assert_eq!(
			response.headers()["cache-control"],
			"public, max-age=86400",
			"{path}"
		);
	}
	for path in [
		"/sw.js",
		"/dashboard",
		"/dashboard/app.js",
		"/dashboard/icons/missing.png",
		"/dashboard/session",
		"/next/0123456789abcdef/app.js",
		"/next/audio/unknown.mp3",
		"/v1/dashboard/galaxy/explorer",
		"/v1/dashboard/galaxy/eddn-status",
		"/v1/dashboard/events",
		"/v1/account",
		"/health/ready",
	] {
		let response = send(&app, "GET", path, &[("accept-encoding", "br, gzip")]).await;
		assert_eq!(response.headers()["cache-control"], "no-store", "{path}");
		assert!(!response.headers().contains_key("content-encoding"));
	}
}

#[tokio::test]
async fn map_sounds_are_available_separately_from_the_shell() {
	let app = router(&[]);
	for name in ["bed", "spark", "flight", "cello", "pad", "radio"] {
		let path = format!("/next/audio/{name}.mp3");
		let response = send(&app, "GET", &path, &[]).await;
		assert_eq!(response.status(), 200);
		assert_eq!(response.headers()["content-type"], "audio/mpeg");
		assert!(
			!to_bytes(response.into_body(), 256 << 10)
				.await
				.unwrap()
				.is_empty()
		);
		let head = send(&app, "HEAD", &path, &[]).await;
		assert_eq!(head.status(), 200);
		assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
	}
	assert_eq!(
		send(&app, "GET", "/next/audio/unknown.mp3", &[])
			.await
			.status(),
		404
	);
}

#[tokio::test]
async fn trusted_mode_refuses_other_sites() {
	let app = router(&[]);
	let feed = "/v1/dashboard/galaxy/eddn-status";
	let response = send(&app, "GET", feed, &[]).await;
	assert_eq!(response.status(), 200);
	assert_eq!(text(response).await, r#"{"status":"not_configured"}"#);
	let same = [("host", "ui.test"), ("origin", "http://ui.test")];
	let other = [("host", "ui.test"), ("origin", "http://evil.test")];
	let maintenance = "/v1/dashboard/maintenance";
	for (method, path, headers, status) in [
		("GET", feed, &same[..], 200),
		("GET", feed, &other, 403),
		("GET", feed, &[("sec-fetch-site", "cross-site")], 403),
		("POST", feed, &same, 405),
		("POST", maintenance, &[], 403),
		("POST", maintenance, &other, 403),
		// Allowed, but there is no upstream.
		("POST", maintenance, &same, 502),
		("GET", "/v1/dashboard/events", &[], 502),
		("GET", "/health/ready", &[], 502),
	] {
		let response = send(&app, method, path, headers).await;
		assert_eq!(response.status(), status, "{method} {path} {headers:?}");
	}
}

#[tokio::test]
async fn token_mode_requires_the_reader_token_once() {
	let directory = tempfile::tempdir().unwrap();
	let app = router(&[
		"--dashboard-trusted-devices=false",
		&token_file(directory.path()),
	]);
	let feed = "/v1/dashboard/galaxy/explorer";
	let good = format!("Bearer {TOKEN}");
	let wrong = format!("Bearer {TOKEN}x");
	for (headers, status) in [
		(&[][..], 401),
		(&[("authorization", wrong.as_str())], 401),
		(&[("authorization", TOKEN)], 401),
		(&[("authorization", good.as_str())], 200),
		(
			&[
				("authorization", good.as_str()),
				("authorization", good.as_str()),
			],
			401,
		),
	] {
		let response = send(&app, "GET", feed, headers).await;
		assert_eq!(response.status(), status, "{headers:?}");
	}
	assert_eq!(
		send(&app, "GET", "/v1/dashboard/events", &[])
			.await
			.status(),
		401
	);
	let session = text(send(&app, "GET", "/dashboard/session", &[]).await).await;
	assert_eq!(session, r#"{"trusted_devices":false,"accounts":false}"#);
}

#[tokio::test]
async fn refuses_paths_that_a_url_would_rewrite() {
	let app = router(&[]);
	for path in [
		"/v1/x/../dashboard/maintenance",
		"/v1/x/%2e%2e/dashboard/maintenance",
		"/v1/./dashboard/maintenance",
	] {
		assert_eq!(send(&app, "POST", path, &[]).await.status(), 400, "{path}");
	}
}

#[tokio::test]
async fn validates_explorer_requests() {
	let app = router(&[]);
	let explorer = "/v1/dashboard/galaxy/explorer";
	for (suffix, status) in [
		("", 200),
		("?formats=1%2C2", 200),
		("?formats=3", 400),
		("?formats=1&formats=2", 400),
		("/tiles/1/0/0/0", 404),
		("/tiles/1/0/1/0", 400),
	] {
		let response = send(&app, "GET", &format!("{explorer}{suffix}"), &[]).await;
		assert_eq!(response.status(), status, "{suffix}");
	}
}

#[test]
fn an_unusable_token_file_stops_token_mode() {
	let directory = tempfile::tempdir().unwrap();
	let path = directory.path().join("short.token");
	std::fs::write(&path, "short").unwrap();
	let input = [
		"edd-ui",
		"--no-config",
		"--no-dashboard-trusted-devices",
		"--reader-token-file",
		path.to_str().unwrap(),
	];
	let settings = edd_ui::Settings::parse_from(input.map(Into::into).to_vec()).unwrap();
	settings.router(watch::channel(false).1).unwrap_err();
}
