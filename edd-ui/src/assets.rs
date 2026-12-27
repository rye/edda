//! Pages, scripts and icons compiled into the program.
use axum::{
	body::Body,
	http::{HeaderName, HeaderValue, StatusCode, header},
	response::Response,
};
use std::path::Path;

pub(crate) const APP_JS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app.js"));
pub(crate) const APP_CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/app.css"));
pub(crate) const ORRERY_JS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/orrery.js"));
pub(crate) const SERVICE_WORKER: &str = include_str!("../../apps/edd-ui/src/next/sw.js");
pub(crate) const LEGACY_BRIDGE: &str = include_str!("../../apps/edd-ui/src/next/legacy-bridge.js");
pub(crate) const PAGE: &str = include_str!("../../apps/edd-ui/src/next/page.html");
pub(crate) const MANIFEST: &str = include_str!("../../apps/edd-ui/src/next/manifest.json");

// Only these original loops and cue samples are public map assets.
pub(crate) fn map_sound(path: &str) -> Option<&'static [u8]> {
	macro_rules! sample {
		($name:literal) => {
			include_bytes!(concat!(
				"../../apps/edd-ui/src/next/explorer/audio/",
				$name,
				".mp3"
			))
		};
	}
	Some(match path {
		"/next/audio/bed.mp3" => sample!("bed"),
		"/next/audio/spark.mp3" => sample!("spark"),
		"/next/audio/flight.mp3" => sample!("flight"),
		"/next/audio/cello.mp3" => sample!("cello"),
		"/next/audio/pad.mp3" => sample!("pad"),
		"/next/audio/radio.mp3" => sample!("radio"),
		_ => return None,
	})
}

macro_rules! legacy {
	($($name:literal),* $(,)?) => {
		&[$(($name, include_bytes!(concat!("../../edd-ingest-api/src/dashboard/", $name)))),*]
	};
}

/// The legacy dashboard, as the Rust API serves it.
const LEGACY: &[(&str, &[u8])] = legacy![
	"index.html",
	"app.js",
	"commander.js",
	"galaxy.js",
	"pwa.js",
	"sw.js",
	"voice.js",
	"style.css",
	"manifest.webmanifest",
	"icons/icon.svg",
	"icons/icon-180.png",
	"icons/icon-192.png",
	"icons/icon-512.png",
];
pub(crate) const HTML: &str = "text/html; charset=utf-8";
const BRIDGE_TAG: &str = r#"<script src="/next/legacy-bridge.js" defer></script>"#;

const SECURITY: [(HeaderName, &str); 3] = [
	(header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
	(header::REFERRER_POLICY, "no-referrer"),
	(
		header::CONTENT_SECURITY_POLICY,
		"default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; manifest-src 'self'; worker-src 'self'",
	),
];

/// A `no-store` response with the dashboard's security headers.
pub(crate) fn secured(status: StatusCode, body: impl Into<Body>) -> Response {
	let mut response = Response::new(body.into());
	*response.status_mut() = status;
	let headers = response.headers_mut();
	for (name, value) in SECURITY {
		headers.insert(name, HeaderValue::from_static(value));
	}
	headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
	response
}

pub(crate) fn typed(content_type: &'static str, body: impl Into<Body>) -> Response {
	let mut response = secured(StatusCode::OK, body);
	response
		.headers_mut()
		.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
	response
}

pub(crate) fn json(status: StatusCode, body: impl Into<Body>) -> Response {
	let mut response = typed("application/json", body);
	*response.status_mut() = status;
	response
}

fn media_type(name: &str) -> Option<&'static str> {
	Some(match Path::new(name).extension()?.to_str()? {
		"html" => HTML,
		"js" => "text/javascript; charset=utf-8",
		"css" => "text/css; charset=utf-8",
		"webmanifest" => "application/manifest+json",
		"svg" => "image/svg+xml",
		"png" => "image/png",
		"ico" => "image/x-icon",
		"webp" => "image/webp",
		_ => return None,
	})
}

/// One file name, or one in `icons/`. No name can leave the directory.
fn plain(asset: &str) -> bool {
	let name = asset.strip_prefix("icons/").unwrap_or(asset);
	name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
		&& name
			.bytes()
			.all(|ch| ch.is_ascii_alphanumeric() || b"_.-".contains(&ch))
}

/// Serves `/dashboard` and the files below it.
pub(crate) async fn legacy(directory: Option<&Path>, path: &str) -> Response {
	let missing = || secured(StatusCode::NOT_FOUND, Body::empty());
	let asset = match path.strip_prefix("/dashboard").unwrap_or(path) {
		"" | "/" => "index.html",
		rest => match rest.strip_prefix('/') {
			Some(asset) if plain(asset) && media_type(asset) != Some(HTML) => asset,
			_ => return missing(),
		},
	};
	let Some(media_type) = media_type(asset) else {
		return missing();
	};
	let body = match directory {
		Some(directory) => read(directory, asset).await,
		None => LEGACY
			.iter()
			.find(|(name, _)| *name == asset)
			.map(|(_, body)| body.to_vec()),
	};
	let Some(mut body) = body else {
		return missing();
	};
	if asset == "index.html" {
		bridge(&mut body);
	}
	let mut response = typed(media_type, body);
	if asset == "sw.js" {
		response.headers_mut().insert(
			"service-worker-allowed",
			HeaderValue::from_static("/dashboard"),
		);
	}
	response
}

/// Reads a regular file, refusing symbolic links below the directory.
async fn read(directory: &Path, asset: &str) -> Option<Vec<u8>> {
	let expected = tokio::fs::canonicalize(directory).await.ok()?.join(asset);
	let actual = tokio::fs::canonicalize(&expected).await.ok()?;
	if actual != expected || !tokio::fs::metadata(&actual).await.ok()?.is_file() {
		return None;
	}
	tokio::fs::read(actual).await.ok()
}

/// Adds the script that sends legacy tabs to their React pages.
fn bridge(page: &mut Vec<u8>) {
	let anchor = b"</head>";
	if let Some(at) = page.windows(anchor.len()).position(|part| part == anchor) {
		page.splice(at..at, BRIDGE_TAG.bytes());
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_legacy_file_is_built_in() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../edd-ingest-api/src/dashboard");
		for prefix in ["", "icons/"] {
			for entry in std::fs::read_dir(root.join(prefix)).unwrap() {
				let name = format!("{prefix}{}", entry.unwrap().file_name().to_str().unwrap());
				if media_type(&name).is_some() {
					assert!(
						LEGACY.iter().any(|(built_in, _)| *built_in == name),
						"{name}"
					);
				}
			}
		}
	}

	#[test]
	fn the_bundle_is_a_production_build() {
		let app = std::str::from_utf8(APP_JS).unwrap();
		assert!(app.contains("/v1/dashboard/"));
		assert!(!app.contains("jsxDEV"));
		// The 3D view is a script of its own.
		assert!(app.contains("/next/orrery.js"));
		assert!(!app.contains("#version 300 es\nprecision highp float;\nuniform vec3 right"));
		assert!(ORRERY_JS.len() < APP_JS.len());
		assert!(APP_CSS.contains("--background:"));
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn a_dashboard_directory_cannot_link_elsewhere() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path().join("root");
		std::fs::create_dir(&root).unwrap();
		std::fs::write(directory.path().join("secret.js"), "secret").unwrap();
		std::fs::write(root.join("app.js"), "app").unwrap();
		std::os::unix::fs::symlink("../secret.js", root.join("link.js")).unwrap();
		for (path, status) in [
			("/dashboard/app.js", 200),
			("/dashboard/link.js", 404),
			("/dashboard/../secret.js", 404),
			("/dashboard/style.css", 404),
		] {
			assert_eq!(legacy(Some(&root), path).await.status(), status, "{path}");
		}
	}
}
