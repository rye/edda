use super::SERVICE_WORKER;
use crate::dashboard::shell_router;
use axum::{
	Router,
	body::{Body, to_bytes},
	http::{Request, StatusCode, header},
	response::Response,
};
use serde_json::Value;
use tower::ServiceExt;

async fn get(router: &Router, path: &str) -> Response {
	let response = router
		.clone()
		.oneshot(Request::get(path).body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::OK, "{path}");
	response
}

fn assert_static_headers(response: &Response, content_type: &str) {
	let headers = response.headers();
	assert_eq!(headers[header::CONTENT_TYPE], content_type);
	assert_eq!(headers[header::CACHE_CONTROL], "no-store");
	assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
	assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
	assert_eq!(
		headers[header::CONTENT_SECURITY_POLICY],
		"default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; manifest-src 'self'; worker-src 'self'"
	);
}

#[tokio::test]
async fn install_resources_are_served_with_restrictive_headers() {
	let router = shell_router();
	let worker = get(&router, "/dashboard/sw.js").await;
	assert_static_headers(&worker, "text/javascript; charset=utf-8");
	assert_eq!(worker.headers()["service-worker-allowed"], "/dashboard");
	assert_eq!(
		to_bytes(worker.into_body(), 65536).await.unwrap(),
		SERVICE_WORKER.as_bytes()
	);
	let script = get(&router, "/dashboard/pwa.js").await;
	assert_static_headers(&script, "text/javascript; charset=utf-8");

	let page = get(&router, "/dashboard").await;
	assert_static_headers(&page, "text/html; charset=utf-8");
	let html = to_bytes(page.into_body(), 65536).await.unwrap();
	let html = std::str::from_utf8(&html).unwrap();
	for tag in [
		r#"<link rel="manifest" href="/dashboard/manifest.webmanifest">"#,
		r#"<link rel="apple-touch-icon" href="/dashboard/icons/icon-180.png">"#,
		r##"<meta name="theme-color" content="#0d1116">"##,
		r#"<script src="/dashboard/pwa.js" defer></script>"#,
		r#"id="api-offline" class="notice warning" role="status" hidden"#,
	] {
		assert!(html.contains(tag), "{tag}");
	}

	let response = get(&router, "/dashboard/manifest.webmanifest").await;
	assert_static_headers(&response, "application/manifest+json");
	assert!(!response.headers().contains_key("service-worker-allowed"));
	let manifest: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
	for (key, value) in [
		("id", "/dashboard"),
		("name", "Eddington Observatory"),
		("short_name", "Observatory"),
		("start_url", "/dashboard"),
		("scope", "/dashboard"),
		("display", "standalone"),
		("theme_color", "#0d1116"),
		("background_color", "#0d1116"),
	] {
		assert_eq!(manifest[key], value, "{key}");
	}

	let icons = manifest["icons"].as_array().unwrap();
	for size in ["any", "192x192", "512x512"] {
		assert!(icons.iter().any(|icon| {
			icon["sizes"] == size
				&& icon["purpose"]
					.as_str()
					.unwrap()
					.split_ascii_whitespace()
					.any(|purpose| purpose == "any")
		}));
	}
	for icon in icons {
		let response = get(&router, icon["src"].as_str().unwrap()).await;
		let content_type = icon["type"].as_str().unwrap();
		assert_static_headers(&response, content_type);
		let size = icon["sizes"].as_str().unwrap();
		if let Some((width, height)) = size.split_once('x') {
			assert_png_dimensions(response, width.parse().unwrap(), height.parse().unwrap()).await;
		} else {
			assert_eq!(content_type, "image/svg+xml");
		}
	}
	let touch_icon = get(&router, "/dashboard/icons/icon-180.png").await;
	assert_static_headers(&touch_icon, "image/png");
	assert_png_dimensions(touch_icon, 180, 180).await;
}

async fn assert_png_dimensions(response: Response, width: u32, height: u32) {
	let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
	assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
	assert_eq!(&bytes[12..16], b"IHDR");
	assert_eq!(&bytes[16..20], &width.to_be_bytes());
	assert_eq!(&bytes[20..24], &height.to_be_bytes());
}

#[tokio::test]
async fn service_worker_only_caches_allowlisted_static_routes() {
	let (_, paths) = SERVICE_WORKER.split_once("const SHELL_PATHS = ").unwrap();
	let (paths, _) = paths.split_once(';').unwrap();
	let paths: Vec<String> = serde_json::from_str(paths).unwrap();
	assert!(SERVICE_WORKER.contains(r#"CACHE_PREFIX + "v7""#));
	assert_eq!(
		paths,
		[
			"/dashboard",
			"/dashboard/",
			"/dashboard/app.js",
			"/dashboard/commander.js",
			"/dashboard/galaxy.js",
			"/dashboard/pwa.js",
			"/dashboard/voice.js",
			"/dashboard/style.css",
			"/dashboard/manifest.webmanifest",
			"/dashboard/icons/icon.svg",
			"/dashboard/icons/icon-180.png",
			"/dashboard/icons/icon-192.png",
			"/dashboard/icons/icon-512.png",
		],
	);
	let router = shell_router();
	for path in paths {
		assert!(path == "/dashboard" || path.starts_with("/dashboard/"));
		assert!(!path.contains("/v1/") && !path.starts_with("/dashboard/session"));
		get(&router, &path).await;
	}
	let (_, fetch_handler) = SERVICE_WORKER
		.split_once(r#"addEventListener("fetch""#)
		.unwrap();
	assert!(fetch_handler.contains(
		r#"if (request.method !== "GET" || url.origin !== self.location.origin ||
		url.search || !SHELL_PATHS.includes(url.pathname)) return;
	event.respondWith(networkFirst(request));"#
	));
}
