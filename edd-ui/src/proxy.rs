//! Streams requests, responses and web sockets between the browser and the API.
use crate::{assets::json, stopped};
use anyhow::Result;
use axum::{
	body::{Body, Bytes},
	extract::{ConnectInfo, Request},
	http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
	response::Response,
};
use futures_util::StreamExt;
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use reqwest::{Client, Url};
use std::{
	net::SocketAddr,
	pin::Pin,
	sync::{Mutex, PoisonError},
	task::{Context, Poll},
	time::Duration,
};
use tokio::{sync::watch, time::timeout};

const CONNECT: Duration = Duration::from_secs(5);
const FORWARDED: HeaderName = HeaderName::from_static("x-forwarded-for");
/// Below it, the API limits how much each caller may ask for.
const PUBLIC: &str = "/v1/public/";
/// Fields about one connection, or about the proxy chain, which end here.
const DROPPED: [&str; 16] = [
	"connection",
	"keep-alive",
	"proxy-authenticate",
	"proxy-authorization",
	"proxy-connection",
	"te",
	"trailer",
	"transfer-encoding",
	"upgrade",
	"expect",
	"forwarded",
	"x-forwarded-for",
	"x-forwarded-host",
	"x-forwarded-port",
	"x-forwarded-proto",
	"host",
];

pub(crate) struct Proxy {
	client: Client,
	shutdown: watch::Receiver<bool>,
}

/// A dashboard route: the browser reaches it under this server's origin and
/// access policy, so both headers are replaced.
pub(crate) struct Identity {
	pub(crate) authorization: Option<HeaderValue>,
}

impl Proxy {
	pub(crate) fn new(shutdown: watch::Receiver<bool>) -> Result<Self> {
		Ok(Self {
			// Bodies pass through as encoded. A proxy from the environment would
			// see the reader token, and upgrades need HTTP/1.
			client: edd_reader_client::client_builder()
				.no_proxy()
				.no_gzip()
				.no_brotli()
				.no_deflate()
				.no_zstd()
				.http1_only()
				.connect_timeout(CONNECT)
				.build()?,
			shutdown,
		})
	}

	pub(crate) async fn forward(
		&self,
		mut request: Request,
		url: Url,
		identity: Option<Identity>,
	) -> Response {
		let upgrade = is_websocket(request.headers());
		let mut headers = upstream_headers(request.headers(), &url, identity);
		if url.path().starts_with(PUBLIC)
			&& let Some(callers) = callers(&request)
		{
			headers.insert(FORWARDED, callers);
		}
		if !upgrade {
			let (parts, body) = request.into_parts();
			let mut outgoing = self.client.request(parts.method, url).headers(headers);
			if !http_body::Body::is_end_stream(&body) {
				outgoing = outgoing.body(reqwest::Body::wrap(Upload(Mutex::new(body))));
			}
			return match outgoing.send().await {
				Ok(response) => self.response(response),
				Err(_) => unavailable(),
			};
		}
		let valid = request.method() == Method::GET
			&& request.headers().contains_key(header::SEC_WEBSOCKET_KEY)
			&& request
				.headers()
				.get(header::SEC_WEBSOCKET_VERSION)
				.is_some_and(|version| version == "13");
		let Some(client) = request
			.extensions_mut()
			.remove::<OnUpgrade>()
			.filter(|_| valid)
		else {
			return json(
				StatusCode::BAD_REQUEST,
				r#"{"error":"invalid_websocket_upgrade"}"#,
			);
		};
		mark_upgrade(&mut headers);
		let outgoing = self.client.get(url).headers(headers).send();
		let Ok(Ok(upstream)) = timeout(CONNECT, outgoing).await else {
			return unavailable();
		};
		if upstream.status() != StatusCode::SWITCHING_PROTOCOLS {
			return self.response(upstream);
		}
		// Both ends speak the same WebSocket, so frames pass through unread.
		let mut response = Response::new(Body::empty());
		*response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
		*response.headers_mut() = end_to_end(upstream.headers());
		mark_upgrade(response.headers_mut());
		let shutdown = self.shutdown.clone();
		tokio::spawn(async move {
			let bridge = async {
				let (Ok(client), Ok(mut upstream)) = tokio::join!(client, upstream.upgrade())
				else {
					return;
				};
				let _ =
					tokio::io::copy_bidirectional(&mut TokioIo::new(client), &mut upstream).await;
			};
			tokio::select! {
				() = bridge => {}
				() = stopped(shutdown) => {}
			}
		});
		response
	}

	fn response(&self, upstream: reqwest::Response) -> Response {
		let (mut parts, body) = axum::http::Response::from(upstream).into_parts();
		parts.headers = end_to_end(&parts.headers);
		let events = parts
			.headers
			.get(header::CONTENT_TYPE)
			.is_some_and(|value| value.as_bytes().starts_with(b"text/event-stream"));
		let mut body = Body::new(body);
		if events {
			// An event stream never ends by itself, which would delay shutdown.
			let stop = Box::pin(stopped(self.shutdown.clone()));
			body = Body::from_stream(body.into_data_stream().take_until(stop));
		}
		Response::from_parts(parts, body)
	}
}

pub(crate) fn unavailable() -> Response {
	json(
		StatusCode::BAD_GATEWAY,
		r#"{"error":"upstream_unavailable"}"#,
	)
}

pub(crate) fn is_websocket(headers: &HeaderMap) -> bool {
	headers
		.get(header::UPGRADE)
		.is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
}

fn mark_upgrade(headers: &mut HeaderMap) {
	headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
	headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
}

fn end_to_end(source: &HeaderMap) -> HeaderMap {
	let mut headers = source.clone();
	for value in source.get_all(header::CONNECTION) {
		for name in value.to_str().unwrap_or_default().split(',') {
			if let Ok(name) = name.trim().parse::<HeaderName>() {
				headers.remove(name);
			}
		}
	}
	for name in DROPPED {
		headers.remove(name);
	}
	headers
}

fn upstream_headers(source: &HeaderMap, url: &Url, identity: Option<Identity>) -> HeaderMap {
	let mut headers = end_to_end(source);
	// Connection must not be able to drop the fields that the API checks.
	for name in [
		header::AUTHORIZATION,
		header::ORIGIN,
		HeaderName::from_static("sec-fetch-site"),
	] {
		headers.remove(&name);
		for value in source.get_all(&name) {
			headers.append(&name, value.clone());
		}
	}
	if let Some(Identity { authorization }) = identity {
		if headers.contains_key(header::ORIGIN)
			&& let Ok(origin) = url.origin().ascii_serialization().parse()
		{
			headers.insert(header::ORIGIN, origin);
		}
		headers.remove(header::AUTHORIZATION);
		if let Some(value) = authorization {
			headers.insert(header::AUTHORIZATION, value);
		}
	}
	headers
}

/// Adds who asked this server to the list that came along. The first ones can be made
/// up, which the API knows: it believes only what proxies that it trusts have added.
fn callers(request: &Request) -> Option<HeaderValue> {
	let ConnectInfo(peer) = request.extensions().get::<ConnectInfo<SocketAddr>>()?;
	let mut callers = Vec::new();
	for earlier in request.headers().get_all(FORWARDED) {
		callers.extend_from_slice(earlier.as_bytes());
		callers.extend_from_slice(b", ");
	}
	callers.extend_from_slice(peer.ip().to_canonical().to_string().as_bytes());
	HeaderValue::from_bytes(&callers).ok()
}

/// A request body that can be shared between threads, as reqwest requires.
struct Upload(Mutex<Body>);

impl http_body::Body for Upload {
	type Data = Bytes;
	type Error = axum::Error;

	fn poll_frame(
		mut self: Pin<&mut Self>,
		cx: &mut Context<'_>,
	) -> Poll<Option<Result<http_body::Frame<Bytes>, axum::Error>>> {
		let body = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
		Pin::new(body).poll_frame(cx)
	}

	fn is_end_stream(&self) -> bool {
		let body = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		http_body::Body::is_end_stream(&*body)
	}

	fn size_hint(&self) -> http_body::SizeHint {
		let body = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		http_body::Body::size_hint(&*body)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn connection_fields_stay_here_and_checked_ones_survive() {
		let mut source = HeaderMap::new();
		for (name, value) in [
			("connection", "x-hop, authorization, origin"),
			("x-hop", "1"),
			("x-end", "1"),
			("host", "ui.example.test"),
			("x-forwarded-for", "192.0.2.1"),
			("authorization", "Bearer browser"),
			("origin", "http://ui.example.test"),
			("sec-fetch-site", "cross-site"),
		] {
			source.insert(name, value.parse().unwrap());
		}
		let url = Url::parse("https://api.example.test/v1/x").unwrap();
		let plain = upstream_headers(&source, &url, None);
		assert_eq!(plain["authorization"], "Bearer browser");
		assert_eq!(plain["origin"], "http://ui.example.test");
		assert_eq!(plain["x-end"], "1");
		assert_eq!(plain.len(), 4);
		let identity = Identity {
			authorization: None,
		};
		let dashboard = upstream_headers(&source, &url, Some(identity));
		assert!(!dashboard.contains_key("authorization"));
		assert_eq!(dashboard["origin"], "https://api.example.test");
		assert_eq!(dashboard["sec-fetch-site"], "cross-site");
	}

	#[test]
	fn whoever_asks_is_the_last_of_the_callers() {
		let ask = |forwarded: &[&'static str]| {
			let mut request = Request::new(Body::empty());
			let peer = SocketAddr::from(([192, 0, 2, 1], 4711));
			request.extensions_mut().insert(ConnectInfo(peer));
			for line in forwarded {
				let line = HeaderValue::from_static(line);
				request.headers_mut().append(FORWARDED, line);
			}
			callers(&request).unwrap()
		};
		assert_eq!(ask(&[]), "192.0.2.1");
		assert_eq!(
			ask(&["127.0.0.1", "203.0.113.9, ::1"]),
			"127.0.0.1, 203.0.113.9, ::1, 192.0.2.1"
		);
		assert!(callers(&Request::new(Body::empty())).is_none());
	}
}
