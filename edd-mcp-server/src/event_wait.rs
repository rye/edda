//! Bounded live-only event consumption; no historical replay or raw tool output.
use crate::{
	Bridge, MAX_HTTP_BYTES, commander::refused_stream, event_args::WaitArgs,
	private_api::bounded_json, sse,
};
use anyhow::{Context, Result, ensure};
use edd_events::{JournalEvent, RecentPage, STREAM_SCHEMA_VERSION, StreamMessage};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
/// A refused event stream. The response body is withheld.
#[derive(Debug, thiserror::Error)]
#[error("event stream returned HTTP {0}; response body withheld")]
pub(crate) struct UpstreamStatus(pub(crate) u16);

impl Bridge {
	pub(crate) async fn connect_events(
		&self,
		url: reqwest::Url,
		deadline: tokio::time::Instant,
	) -> Result<reqwest::Response> {
		let response = tokio::time::timeout_at(
			deadline,
			self.authorize(self.http.get(url))
				.header("Accept", "text/event-stream")
				.send(),
		)
		.await
		.context("event stream did not connect before deadline")?
		.context("event stream request failed")?;
		let status = response.status();
		if !status.is_success() {
			let body = tokio::time::timeout_at(deadline, bounded_json(response, 4096)).await;
			let body = body.ok().and_then(Result::ok);
			return Err(refused_stream(status, body.as_ref()));
		}
		self.commander.note(&response)?;
		ensure!(
			response
				.headers()
				.get("content-type")
				.and_then(|v| v.to_str().ok())
				.is_some_and(|v| v.split(';').next() == Some("text/event-stream")),
			"server response is not an event stream"
		);
		Ok(response)
	}

	pub(crate) async fn wait(&self, args: WaitArgs) -> Result<Value> {
		let _permit = Arc::clone(&self.slots)
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		let mut url = self.base.join("/v1/commander/events")?;
		url.query_pairs_mut()
			.append_pair("types", &args.types.join(","));
		let types = args.types.into_iter().collect::<BTreeSet<_>>();
		let deadline = tokio::time::Instant::now() + Duration::from_secs(args.timeout_seconds);
		let mut response = self.connect_events(url, deadline).await?;
		let mut decoder = sse::Decoder::default();
		let mut cutoff = None;
		let mut summaries = Vec::new();
		let mut seen = BTreeSet::new();
		let mut dropped = 0;
		let mut reason = "deadline";
		let mut read_bytes = 0;
		'read: loop {
			let chunk = match tokio::time::timeout_at(deadline, response.chunk()).await {
				Err(_) => break,
				Ok(Err(_) | Ok(None)) => {
					reason = "disconnected";
					break;
				}
				Ok(Ok(Some(chunk))) => chunk,
			};
			read_bytes += chunk.len();
			ensure!(
				read_bytes <= 4 * MAX_HTTP_BYTES,
				"event wait input exceeds limit"
			);
			for data in decoder.feed(&chunk)? {
				let message: StreamMessage =
					serde_json::from_str(&data).context("invalid event-stream message")?;
				match message {
					StreamMessage::Ready {
						schema_version,
						live_only,
						latest_sequence,
					} => {
						ensure!(
							schema_version == STREAM_SCHEMA_VERSION && live_only,
							"event stream contract mismatch"
						);
						cutoff = Some(latest_sequence);
					}
					StreamMessage::Event { event } => {
						let first = cutoff.context("event stream omitted ready")?;
						if event.replay
							|| event.sequence <= first
							|| !types.contains(&event.kind)
							|| !seen.insert(event.id.clone())
						{
							continue;
						}
						if let Some(summary) = compact_event(event) {
							summaries.push(summary);
							if summaries.len() >= args.max_events {
								reason = "limit";
								break 'read;
							}
						}
					}
					StreamMessage::Lagged { dropped: n } => {
						dropped += n;
						reason = "lagged";
						break 'read;
					}
					StreamMessage::Snapshot { .. } => {}
				}
			}
		}
		ensure!(
			cutoff.is_some(),
			"event stream omitted ready before closing/deadline"
		);
		Ok(
			json!({"events":summaries,"live_only":true,"after_sequence":cutoff,"stop_reason":reason,"dropped":dropped,"requested_timeout_seconds":args.timeout_seconds,"delivery":"bounded client-initiated wait; no autonomous push or historical replay"}),
		)
	}
}

pub(crate) fn compact_recent_page(page: Value) -> Result<Value> {
	// Decode the upstream envelope so arbitrary fields cannot enter the tool result.
	let RecentPage {
		live_only_stream,
		ring,
		frames,
		next_after,
		has_more,
		gap,
	} = serde_json::from_value(page).context("invalid recent event page")?;
	let frames: Vec<_> = frames
		.into_iter()
		.filter_map(|frame| match frame {
			StreamMessage::Event { event } => compact_event(event),
			_ => None,
		})
		.collect();
	Ok(json!({
		"live_only_stream": live_only_stream,
		"ring": ring,
		"frames": frames,
		"next_after": next_after,
		"has_more": has_more,
		"gap": gap,
	}))
}

fn compact_event(event: JournalEvent) -> Option<Value> {
	if event.replay || event.payload.get("event").and_then(Value::as_str) != Some(&event.kind) {
		return None;
	}
	let narration = edd_event_narration::narrate(&event.payload)?;
	// Measure JSON bytes, including escapes. Some formatters aggregate repeated
	// signal reports and can produce long summaries even with bounded labels.
	let summary = if serde_json::to_vec(&narration.text).is_ok_and(|text| text.len() <= 1024) {
		narration.text
	} else {
		format!("Journal event {} received.", narration.kind)
	};
	// The API takes observed_at from journal text. Preserve short values as
	// supplied and omit oversized ones. At most 64 bytes expand to 386 in JSON.
	let observed_at = event.observed_at.filter(|timestamp| timestamp.len() <= 64);
	// Ingest emits a hex digest or a derived ASCII event ID under 128 bytes,
	// and a decimal u64 system address. With the bounded text and ASCII kind,
	// each serialized confirmation from ingest is under 2 KiB.
	Some(json!({
		"id": event.id,
		"sequence": event.sequence,
		"kind": narration.kind,
		"summary": summary,
		"observed_at": observed_at,
		"received_at_unix": event.received_at_unix,
		"system_address": event.system_address,
	}))
}
