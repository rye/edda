//! WebSocket transport for the live commander event stream.
use crate::{
	App,
	credentials::Authorization,
	dashboard,
	routes::{EVENT_KEEPALIVE, EventQuery, encode_event, subscribe_events},
};
use axum::{
	body::Bytes,
	extract::{
		Query, State, WebSocketUpgrade,
		ws::{CloseFrame, Message, WebSocket, close_code, rejection::WebSocketUpgradeRejection},
	},
	http::{HeaderMap, header},
	response::{IntoResponse, Response},
};
use edda_events::{Hub, Subscription};
use futures_util::SinkExt;
use serde::Deserialize;
use std::{future, time::Duration};
use tokio::time::{self, Instant, MissedTickBehavior};

const MAX_CLIENT_BYTES: usize = 4096;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
	Subscribe { v: u32, types: Vec<String> },
}

pub(crate) async fn commander_events(
	State(app): State<App>,
	headers: HeaderMap,
	Query(query): Query<EventQuery>,
	upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
	upgrade_events(app, &headers, query, upgrade).await
}

pub(crate) async fn dashboard_events(
	State(app): State<App>,
	headers: HeaderMap,
	Query(query): Query<EventQuery>,
	upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
	if !dashboard_origin_allowed(&headers) {
		return dashboard::origin_refused();
	}
	upgrade_events(app, &headers, query, upgrade).await
}

pub(crate) fn dashboard_origin_allowed(headers: &HeaderMap) -> bool {
	headers.get_all(header::ORIGIN).iter().count() == 1
		&& headers.get_all(header::HOST).iter().count() == 1
		&& dashboard::origin_matches_host(headers)
}

async fn upgrade_events(
	app: App,
	headers: &HeaderMap,
	query: EventQuery,
	upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
	let (subscription, authorization) = match subscribe_events(&app, headers, query).await {
		Ok(stream) => stream,
		Err(error) => return error.into_response(),
	};
	let upgrade = match upgrade {
		Ok(upgrade) => upgrade,
		Err(error) => return error.into_response(),
	};
	upgrade
		.max_message_size(MAX_CLIENT_BYTES)
		.max_frame_size(MAX_CLIENT_BYTES)
		.on_upgrade(move |socket| serve(socket, app, subscription, authorization))
}

async fn serve(
	mut socket: WebSocket,
	app: App,
	mut subscription: Subscription,
	authorization: Authorization,
) {
	let mut shutdown = app.shutdown.clone();
	let close = tokio::select! {
		biased;
		_ = shutdown.wait_for(|stopping| *stopping) => {
			Some(close_frame(close_code::AWAY, "server shutting down"))
		}
		() = wait_for_reader_expiry(authorization) => Some(expired()),
		close = forward(&mut socket, &app.hub, &mut subscription, authorization) => close,
	};
	drop(subscription);
	close_socket(&mut socket, close).await;
}

pub(crate) async fn wait_for_reader_expiry(authorization: Authorization) {
	if authorization.valid() {
		match authorization.deadline() {
			Some(deadline) => time::sleep_until(Instant::from_std(deadline)).await,
			None => future::pending().await,
		}
	}
}

pub(crate) async fn close_socket(socket: &mut WebSocket, close: Option<CloseFrame>) {
	if let Some(close) = close {
		let _ = time::timeout(CLOSE_TIMEOUT, async {
			if socket.send(Message::Close(Some(close))).await.is_ok() {
				while let Some(Ok(message)) = socket.recv().await {
					if matches!(message, Message::Close(_)) {
						break;
					}
				}
			}
		})
		.await;
	}
}

async fn forward(
	socket: &mut WebSocket,
	hub: &Hub,
	subscription: &mut Subscription,
	authorization: Authorization,
) -> Option<CloseFrame> {
	let ready = encode_event(&subscription.recv().await?)?;
	socket.send(Message::Text(ready.into())).await.ok()?;
	let mut ping = time::interval_at(Instant::now() + EVENT_KEEPALIVE, EVENT_KEEPALIVE);
	ping.set_missed_tick_behavior(MissedTickBehavior::Skip);
	loop {
		let outgoing = tokio::select! {
			incoming = socket.recv() => match incoming? {
				Ok(Message::Text(text)) => {
					let Ok(Command::Subscribe { v: 1, types }) = serde_json::from_str(text.as_str()) else {
						return Some(close_frame(close_code::POLICY, "invalid subscribe message"));
					};
					match hub.replace_subscription(subscription, types) {
						Ok(()) => Message::Text(encode_event(&subscription.recv().await?)?.into()),
						Err("invalid_event_types") => return Some(close_frame(close_code::POLICY, "invalid event types")),
						Err(_) => return Some(close_frame(close_code::ERROR, "event hub unavailable")),
					}
				}
				Ok(Message::Ping(_)) => {
					// Tungstenite queues the Pong automatically.
					socket.flush().await.ok()?;
					continue;
				}
				Ok(Message::Pong(_)) => continue,
				Ok(Message::Close(_)) => {
					let _ = socket.flush().await; // Send the automatic close reply.
					return None;
				}
				Ok(Message::Binary(_)) | Err(_) => {
					return Some(close_frame(close_code::POLICY, "invalid or oversized client message"));
				}
			},
			message = subscription.recv() => Message::Text(encode_event(&message?)?.into()),
			_ = ping.tick() => Message::Ping(Bytes::new()),
		};
		if !authorization.valid() {
			return Some(expired());
		}
		socket.send(outgoing).await.ok()?;
	}
}

fn expired() -> CloseFrame {
	close_frame(close_code::POLICY, "reader credential expired")
}

pub(crate) fn close_frame(code: u16, reason: &'static str) -> CloseFrame {
	CloseFrame {
		code,
		reason: reason.into(),
	}
}

#[cfg(test)]
pub(crate) mod tests;
