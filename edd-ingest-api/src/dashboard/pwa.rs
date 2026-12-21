use super::secured;
use axum::{Router, http::header, routing::get};

const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
const SERVICE_WORKER: &str = include_str!("sw.js");
const ASSETS: &[(&str, &str, &[u8])] = &[
	(
		"/dashboard/manifest.webmanifest",
		"application/manifest+json",
		include_bytes!("manifest.webmanifest"),
	),
	("/dashboard/pwa.js", JAVASCRIPT, include_bytes!("pwa.js")),
	(
		"/dashboard/icons/icon.svg",
		"image/svg+xml",
		include_bytes!("icons/icon.svg"),
	),
	(
		"/dashboard/icons/icon-180.png",
		"image/png",
		include_bytes!("icons/icon-180.png"),
	),
	(
		"/dashboard/icons/icon-192.png",
		"image/png",
		include_bytes!("icons/icon-192.png"),
	),
	(
		"/dashboard/icons/icon-512.png",
		"image/png",
		include_bytes!("icons/icon-512.png"),
	),
];

pub(super) fn router() -> Router {
	let mut router = Router::new().route(
		"/dashboard/sw.js",
		get(|| async {
			secured((
				[
					(header::CONTENT_TYPE.as_str(), JAVASCRIPT),
					("service-worker-allowed", "/dashboard"),
				],
				SERVICE_WORKER,
			))
		}),
	);
	for &(path, content_type, body) in ASSETS {
		router = router.route(
			path,
			get(move || async move { secured(([(header::CONTENT_TYPE, content_type)], body)) }),
		);
	}
	router
}

#[cfg(test)]
#[path = "pwa_tests.rs"]
mod tests;
