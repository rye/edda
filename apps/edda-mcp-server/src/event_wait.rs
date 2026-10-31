//! Bounded live-only event consumption; no historical replay or raw tool output.
use crate::{Bridge, MAX_HTTP_BYTES, event_args::WaitArgs, sse};
use anyhow::{Context, Result, ensure};
use edda_events::{STREAM_SCHEMA_VERSION, StreamMessage};
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};
impl Bridge {
    pub(crate) async fn wait(&self, args: WaitArgs) -> Result<Value> {
        let _permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .context("too many concurrent bridge calls")?;
        let mut url = self.base.join("/v1/commander/events")?;
        url.query_pairs_mut()
            .append_pair("types", &args.types.join(","));
        let types = args.types.into_iter().collect::<BTreeSet<_>>();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(args.timeout_seconds);
        let response = tokio::time::timeout_at(
            deadline,
            self.http
                .get(url)
                .bearer_auth(self.token.as_str())
                .header("Accept", "text/event-stream")
                .send(),
        )
        .await
        .context("event stream did not connect before deadline")?
        .context("event stream request failed")?;
        ensure!(
            response.status().is_success(),
            "event stream returned HTTP {}; response body withheld",
            response.status()
        );
        ensure!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next() == Some("text/event-stream")),
            "server response is not an event stream"
        );
        let mut response = response;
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
                Ok(Err(_)) => {
                    reason = "disconnected";
                    break;
                }
                Ok(Ok(None)) => {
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
                            || event.payload.get("event").and_then(Value::as_str)
                                != Some(event.kind.as_str())
                        {
                            continue;
                        }
                        if let Some(narration) = edda_event_narration::narrate(&event.payload) {
                            summaries.push(json!({"id":event.id,"sequence":event.sequence,"kind":narration.kind,"summary":narration.text,"observed_at":event.observed_at,"received_at_unix":event.received_at_unix,"system_address":event.system_address}));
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
