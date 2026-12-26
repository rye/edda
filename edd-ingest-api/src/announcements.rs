//! Live, per-connection dashboard announcement streams.
use crate::footfall::{Sources, Stream as Subscription};
use crate::{
	App,
	credentials::Authorization,
	dashboard,
	event_ws::{close_frame, close_socket, dashboard_origin_allowed},
	routes::{
		EVENT_KEEPALIVE, EventQuery, HttpError, encode_event, receive_event, subscribe_events,
	},
};
use axum::{Extension, extract::Query};
use axum::{
	body::Bytes,
	extract::{
		State, WebSocketUpgrade,
		ws::{CloseFrame, Message, WebSocket, close_code, rejection::WebSocketUpgradeRejection},
	},
	http::HeaderMap,
	response::{
		IntoResponse, Response, Sse,
		sse::{Event, KeepAlive},
	},
};
use edd_announcements::{Config, Policy, RecentIds};
use edd_events::StreamMessage;
use futures_util::SinkExt;
use std::{
	collections::VecDeque,
	convert::Infallible,
	time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::{self, Instant, MissedTickBehavior};

struct Feed {
	policy: Policy,
	lagged: bool,
}

impl Feed {
	fn new(config: Config) -> Self {
		Self {
			policy: Policy::with_seen(config, now(), RecentIds::default()),
			lagged: false,
		}
	}

	fn encode(&mut self, frame: &StreamMessage) -> anyhow::Result<VecDeque<String>> {
		let commands = self.policy.commands(frame, now())?;
		self.lagged = matches!(frame, StreamMessage::Lagged { .. });
		if matches!(frame, StreamMessage::Ready { .. }) {
			return Ok(encode_event(frame).into_iter().collect());
		}
		commands
			.iter()
			.map(|command| Ok(serde_json::to_string(command)?))
			.collect()
	}
}

fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs()
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct Options {
	#[serde(default)]
	no_footfall: bool,
}

async fn subscribe(
	voice: Option<Extension<Sources>>,
	options: Options,
	app: &App,
	session: Option<Extension<edd_accounts::Guard>>,
	headers: &HeaderMap,
) -> Result<(Subscription, Authorization, Feed), HttpError> {
	let config = Config {
		no_footfall: options.no_footfall,
		..Config::default()
	};
	let query = EventQuery {
		types: Some(
			config
				.subscriptions()
				.into_iter()
				.collect::<Vec<_>>()
				.join(","),
		),
	};
	let (subscription, authorization) = subscribe_events(app, headers, session, query).await?;
	Ok((
		Subscription::new(
			subscription,
			voice.filter(|_| !config.no_footfall).map(|v| v.0),
		),
		authorization,
		Feed::new(config),
	))
}

pub(crate) async fn sse(
	voice: Option<Extension<Sources>>,
	Query(options): Query<Options>,
	State(app): State<App>,
	session: Option<Extension<edd_accounts::Guard>>,
	headers: HeaderMap,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, HttpError> {
	let (subscription, authorization, feed) =
		subscribe(voice, options, &app, session, &headers).await?;
	let stream = futures_util::stream::unfold(
		(
			subscription,
			app.shutdown.clone(),
			authorization,
			feed,
			VecDeque::new(),
		),
		|(mut subscription, mut shutdown, authorization, mut feed, mut pending)| async move {
			let mut stop = shutdown.clone();
			tokio::select! {
				biased;
				_ = stop.wait_for(|stopping| *stopping) => None,
				() = authorization.ended() => None,
				result = async {
					loop {
						if !authorization.valid() || *shutdown.borrow() {
							return None;
						}
						if let Some(data) = pending.pop_front() {
							return Some(Event::default().event("announcement").data(data));
						}
						if feed.lagged {
							return None;
						}
						let frame = receive_event(&mut subscription, &mut shutdown).await?;
						pending = feed.encode(&frame).ok()?;
					}
				} => result.map(|event| (Ok(event), (subscription, shutdown, authorization, feed, pending))),
			}
		},
	);
	Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(EVENT_KEEPALIVE).text("edd-live")))
}

pub(crate) async fn websocket(
	voice: Option<Extension<Sources>>,
	Query(options): Query<Options>,
	State(app): State<App>,
	session: Option<Extension<edd_accounts::Guard>>,
	headers: HeaderMap,
	upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
	if !dashboard_origin_allowed(&headers) {
		return dashboard::origin_refused();
	}
	let (subscription, authorization, feed) =
		match subscribe(voice, options, &app, session, &headers).await {
			Ok(stream) => stream,
			Err(error) => return error.into_response(),
		};
	let upgrade = match upgrade {
		Ok(upgrade) => upgrade,
		Err(error) => return error.into_response(),
	};
	upgrade
		.max_message_size(4096)
		.max_frame_size(4096)
		.on_upgrade(move |socket| serve(socket, app, subscription, authorization, feed))
}

async fn serve(
	mut socket: WebSocket,
	app: App,
	mut subscription: Subscription,
	authorization: Authorization,
	mut feed: Feed,
) {
	let mut shutdown = app.shutdown.clone();
	let close = tokio::select! {
		biased;
		_ = shutdown.wait_for(|stopping| *stopping) => {
			Some(close_frame(close_code::AWAY, "server shutting down"))
		}
		() = authorization.ended() => {
			Some(close_frame(close_code::POLICY, "reader credential expired"))
		}
		close = forward(&mut socket, &mut subscription, &mut feed) => close,
	};
	drop(subscription);
	close_socket(&mut socket, close).await;
}

async fn forward(
	socket: &mut WebSocket,
	subscription: &mut Subscription,
	feed: &mut Feed,
) -> Option<CloseFrame> {
	let Some(ready @ StreamMessage::Ready { .. }) = subscription.recv().await else {
		return Some(close_frame(close_code::ERROR, "event hub unavailable"));
	};
	let Some(ready) = feed
		.encode(&ready)
		.ok()
		.and_then(|mut frames| frames.pop_front())
	else {
		return Some(close_frame(
			close_code::ERROR,
			"invalid event stream watermark",
		));
	};
	socket.send(Message::Text(ready.into())).await.ok()?;
	let mut ping = time::interval_at(Instant::now() + EVENT_KEEPALIVE, EVENT_KEEPALIVE);
	ping.set_missed_tick_behavior(MissedTickBehavior::Skip);
	loop {
		tokio::select! {
			biased;
			incoming = socket.recv() => match incoming? {
				Ok(Message::Ping(_)) => socket.flush().await.ok()?,
				Ok(Message::Pong(_)) => {}
				Ok(Message::Close(_)) => {
					let _ = socket.flush().await;
					return None;
				}
				_ => return Some(close_frame(close_code::POLICY, "only WebSocket control frames are accepted")),
			},
			_ = ping.tick() => socket.send(Message::Ping(Bytes::new())).await.ok()?,
			frame = subscription.recv() => {
				let Some(frame) = frame else {
					return Some(close_frame(close_code::ERROR, "event hub unavailable"));
				};
				let Ok(messages) = feed.encode(&frame) else {
					return Some(close_frame(close_code::ERROR, "invalid event stream frame"));
				};
				for message in messages {
					socket.send(Message::Text(message.into())).await.ok()?;
				}
				if feed.lagged {
					return Some(close_frame(close_code::ERROR, "event stream lagged"));
				}
			}
		}
	}
}

#[cfg(test)]
mod tests;
