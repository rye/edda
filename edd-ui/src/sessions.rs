//! What only the API knows: whether it has accounts, and whether a browser is signed in.
use crate::proxy::Proxy;
use axum::{
	body::Body,
	extract::Request,
	http::{HeaderMap, HeaderName, header},
	response::Response,
};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::{
	collections::HashMap,
	sync::{Mutex, PoisonError},
	time::{Duration, Instant},
};

/// A page asks for several feeds at once, and the explorer for many tiles.
const REUSE: Duration = Duration::from_secs(2);
const MAX_REMEMBERED: usize = 1024;
/// How long an answer about the API itself counts.
const REUSE_API: Duration = Duration::from_secs(10);
const PATIENCE: Duration = Duration::from_secs(3);
const MAX_ANSWER: usize = 4096;
/// What the API judges a request by.
const JUDGED: [HeaderName; 3] = [
	header::COOKIE,
	header::ORIGIN,
	HeaderName::from_static("sec-fetch-site"),
];

/// Recent requests that the API found to be signed in, by a digest of what it judged.
#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<[u8; 32], Instant>>);

/// What a session has to be allowed to do, by the address that answers it.
#[derive(Clone, Copy)]
pub(crate) enum Need {
	SignedIn,
	/// Read how the installation runs. An earlier API has no answer, which refuses.
	Maintenance,
}

impl Need {
	const fn path(self) -> &'static str {
		match self {
			Self::SignedIn => "/v1/account/session",
			Self::Maintenance => "/v1/account/session/maintenance",
		}
	}
}

impl Sessions {
	/// Asks the API about the request's session. Its refusal is the response to send.
	#[expect(
		clippy::result_large_err,
		reason = "the error is the response, and is sent at once"
	)]
	pub(crate) async fn check(
		&self,
		proxy: &Proxy,
		upstream: &Url,
		headers: &HeaderMap,
		need: Need,
	) -> Result<(), Response> {
		let mut asked = Request::new(Body::empty());
		let mut digest = Sha256::new_with_prefix(need.path());
		for name in JUDGED {
			for value in headers.get_all(&name) {
				digest.update(name.as_str());
				digest.update(value.len().to_be_bytes());
				digest.update(value);
				asked.headers_mut().append(&name, value.clone());
			}
		}
		let key = digest.finalize().into();
		if self.knows(&key) {
			return Ok(());
		}
		let mut url = upstream.clone();
		url.set_path(need.path());
		url.set_query(None);
		let response = proxy.forward(asked, url, None).await;
		// Anything else, such as a redirect or an API without accounts, is no session.
		if response.status() != axum::http::StatusCode::NO_CONTENT {
			return Err(if response.status().is_success() {
				crate::proxy::unavailable()
			} else {
				response
			});
		}
		self.remember(key);
		Ok(())
	}

	/// After a change to an account, its sessions may have ended.
	pub(crate) fn forget(&self) {
		self.0
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.clear();
	}

	fn knows(&self, key: &[u8; 32]) -> bool {
		let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		known.get(key).is_some_and(|at| at.elapsed() < REUSE)
	}

	fn remember(&self, key: [u8; 32]) {
		let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		if known.len() >= MAX_REMEMBERED {
			known.retain(|_, at| at.elapsed() < REUSE);
		}
		if known.len() < MAX_REMEMBERED {
			known.insert(key, Instant::now());
		}
	}
}

/// Whether the API has accounts, for a dashboard that was started without them.
#[derive(Default)]
pub(crate) struct ApiAccounts(Mutex<Option<(Instant, bool)>>);

impl ApiAccounts {
	/// An API that can't be reached keeps its last answer, and counts as having
	/// no accounts if there is none.
	pub(crate) async fn exist(&self, proxy: &Proxy, upstream: &Url) -> bool {
		let last = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
		if let Some((at, exist)) = last
			&& at.elapsed() < REUSE_API
		{
			return exist;
		}
		let before = last.is_some_and(|(_, exist)| exist);
		let exist = ask(proxy, upstream).await.unwrap_or(before);
		if exist && !before {
			eprintln!(
				"warning: the API has accounts, but this dashboard was started without them, so it refuses all requests for data. Set accounts = true in [edd-ui], and start it again"
			);
		}
		*self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), exist));
		exist
	}
}

async fn ask(proxy: &Proxy, upstream: &Url) -> Option<bool> {
	let mut url = upstream.clone();
	url.set_path("/dashboard/session");
	url.set_query(None);
	let answer = async {
		let response = proxy.forward(Request::new(Body::empty()), url, None).await;
		axum::body::to_bytes(response.into_body(), MAX_ANSWER)
			.await
			.ok()
	};
	let answer = tokio::time::timeout(PATIENCE, answer).await.ok()??;
	let answer: serde_json::Value = serde_json::from_slice(&answer).ok()?;
	answer.get("accounts")?.as_bool()
}
