//! Pages, scripts and icons compiled into the program.
use axum::{
	body::Body,
	http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
	response::Response,
};
use std::{path::Path, sync::LazyLock};

/// A script or style sheet of this build. Its path has a hash of the build.
struct Bundled {
	path: &'static str,
	plain: &'static [u8],
	brotli: &'static [u8],
	gzip: &'static [u8],
}

const BUNDLE: &[Bundled] = include!(concat!(env!("OUT_DIR"), "/dashboard/files.rs"));
const PAGE: &str = include_str!(concat!(env!("OUT_DIR"), "/dashboard/page.html"));
pub(crate) const SERVICE_WORKER: &str = include_str!(concat!(env!("OUT_DIR"), "/dashboard/sw.js"));
pub(crate) const LEGACY_BRIDGE: &str = include_str!("../../apps/edd-ui/src/next/legacy-bridge.js");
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
const HTML: &str = "text/html; charset=utf-8";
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

/// Lets the browser keep a public file without asking again.
fn kept(mut response: Response, policy: &'static str) -> Response {
	response
		.headers_mut()
		.insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
	response
}

/// For icons, sounds and the manifest, whose paths stay the same when they change.
pub(crate) fn daily(response: Response) -> Response {
	kept(response, "public, max-age=86400")
}

/// The page, which the browser asks about each time, so that an update shows at once.
pub(crate) fn page(headers: &HeaderMap) -> Response {
	static TAG: LazyLock<String> = LazyLock::new(|| {
		let build = BUNDLE[0].path.split('/').nth(2);
		format!("\"{}\"", build.expect("a file is in its build's directory"))
	});
	// A proxy may have made the tag a weak one.
	let known = headers
		.get_all(header::IF_NONE_MATCH)
		.iter()
		.any(|tags| tags.to_str().is_ok_and(|tags| tags.contains(TAG.as_str())));
	let mut response = if known {
		secured(StatusCode::NOT_MODIFIED, Body::empty())
	} else {
		typed(HTML, PAGE)
	};
	let tag = HeaderValue::from_static(TAG.as_str());
	response.headers_mut().insert(header::ETAG, tag);
	kept(response, "no-cache")
}

/// Whether the client takes a content coding: by its own name, or else by `*`.
pub(crate) fn accepts(headers: &HeaderMap, coding: &str) -> bool {
	let quality = |wanted: &str| {
		headers
			.get_all(header::ACCEPT_ENCODING)
			.iter()
			.filter_map(|value| value.to_str().ok())
			.flat_map(|value| value.split(','))
			.find_map(|item| {
				let (name, parameter) = item.split_once(';').unwrap_or((item, "q=1"));
				let quality = parameter.trim().strip_prefix("q=")?.parse::<f32>().ok()?;
				name.trim().eq_ignore_ascii_case(wanted).then_some(quality)
			})
	};
	quality(coding)
		.or_else(|| quality("*"))
		.is_some_and(|quality| quality > 0.0)
}

/// A script or style sheet of this build, in the smallest form that the client takes.
pub(crate) fn bundled(path: &str, headers: &HeaderMap) -> Option<Response> {
	let file = BUNDLE.iter().find(|file| file.path == path)?;
	let (coding, body) = if accepts(headers, "br") {
		(Some("br"), file.brotli)
	} else if accepts(headers, "gzip") {
		(Some("gzip"), file.gzip)
	} else {
		(None, file.plain)
	};
	let mut response = kept(
		typed(media_type(path)?, body),
		"public, max-age=31536000, immutable",
	);
	let headers = response.headers_mut();
	headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
	if let Some(coding) = coding {
		headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
	}
	Some(response)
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
	if asset.starts_with("icons/") {
		response = daily(response);
	}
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
		let text = |file: &Bundled| std::str::from_utf8(file.plain).unwrap().to_owned();
		let (first, later): (Vec<_>, Vec<_>) =
			BUNDLE.iter().partition(|file| PAGE.contains(file.path));
		let [first, later] =
			[first, later].map(|files| files.into_iter().map(text).collect::<String>());
		assert!(first.contains("/v1/dashboard/"));
		assert!(first.contains("--background:"));
		assert!(!first.contains("jsxDEV") && !later.contains("jsxDEV"));
		// The 3D view and Maintenance load when somebody opens them.
		for part in ["uniform float glare", "Write speed"] {
			assert!(!first.contains(part) && later.contains(part), "{part}");
		}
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
