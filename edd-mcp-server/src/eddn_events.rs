//! Compact, read-only view of the dashboard EDDN inspector for MCP clients.
//!
//! The route returns worker-acknowledged public EDDN observations with their
//! full message and envelope. This module keeps only bounded identity, time
//! and distance fields, never the uploader envelope or the worker's private
//! spool location, and turns the route's states into distinct tool states.
use crate::Bridge;
use anyhow::{Context, Result, bail, ensure};
use reqwest::StatusCode;
use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// The route reads up to 1 MiB of input and serializes both message and
/// envelope, plus up to 64 KiB of worker state, so a full page can exceed the
/// ordinary 1 MiB bridge read.
const MAX_ROUTE_BYTES: usize = 4 * 1024 * 1024;
/// Room left for page metadata within the 256 KiB MCP result.
const ROWS_BUDGET: usize = 200 * 1024;
/// The route's own page bound.
const MAX_ROWS: usize = 128;
/// Serialized bytes allowed for one text field, escapes included.
const TEXT_BYTES: usize = 96;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NearbyArgs {
	/// `nearby` (default) keeps events within `radius_ly` of the commander's
	/// last confirmed position; `all` returns every acknowledged event.
	#[serde(default)]
	pub(crate) scope: Scope,
	/// Radius in light years, 1–500 (default 50). Ignored by the route for `all`.
	#[schemars(range(min = 1.0, max = 500.0))]
	pub(crate) radius_ly: Option<f64>,
	/// `next.after` from a previous result, as a decimal string. Omit to
	/// start: a local spool then returns no rows, a database source its 128
	/// most recent retained rows. Requires `source`.
	pub(crate) after: Option<crate::event_args::EventCursor>,
	/// `next.source` from the same previous result. A cursor from another
	/// source is not applied; the result then reports `source_changed`.
	#[schemars(length(min = 1, max = 64))]
	pub(crate) source: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
	#[default]
	Nearby,
	All,
}

impl Scope {
	fn as_str(self) -> &'static str {
		match self {
			Self::Nearby => "nearby",
			Self::All => "all",
		}
	}
}

/// Builds the route path, rejecting what the route would reject and a cursor
/// that does not name its source.
pub(crate) fn route_path(args: NearbyArgs) -> Result<String> {
	let mut url = reqwest::Url::parse("http://route.invalid/v1/dashboard/eddn")?;
	{
		let mut query = url.query_pairs_mut();
		query.append_pair("scope", args.scope.as_str());
		if let Some(radius) = args.radius_ly {
			ensure!(
				radius.is_finite() && (1.0..=500.0).contains(&radius),
				"radius_ly must be a finite number from 1 to 500"
			);
			query.append_pair("radius_ly", &radius.to_string());
		}
		if let Some(source) = &args.source {
			ensure!(
				!source.is_empty()
					&& source.len() <= 64
					&& source.bytes().all(|b| b.is_ascii_alphanumeric()),
				"source must be the next.source value of a previous result"
			);
			query.append_pair("source", source);
		}
		if let Some(after) = args.after {
			ensure!(
				args.source.is_some(),
				"after requires source, so a cursor is never applied to another feed"
			);
			query.append_pair("after", &after.sequence()?.to_string());
		}
	}
	Ok(format!(
		"{}?{}",
		url.path(),
		url.query().unwrap_or_default()
	))
}

impl Bridge {
	pub(crate) async fn read_eddn_inspector(&self, args: NearbyArgs) -> Result<Value> {
		let path = route_path(args)?;
		let Ok(_permit) = Arc::clone(&self.slots).try_acquire_owned() else {
			return Ok(state("busy", "bridge_calls_busy"));
		};
		let response = self.send(self.http.get(self.base.join(&path)?)).await;
		let response = match response {
			Ok(response) => response,
			Err(error) if crate::private_api::timed_out(&error) => {
				return Ok(state("unavailable", "timeout"));
			}
			Err(_) => return Ok(state("unavailable", "transport_error")),
		};
		let status = response.status();
		if status.is_success() {
			return match read_bounded(response, MAX_ROUTE_BYTES).await {
				Ok(page) => compact(&page),
				Err(_) => Ok(state("unavailable", "invalid_response")),
			};
		}
		let body = read_bounded(response, 4096).await.ok();
		http_state(status, body.as_ref())
	}
}

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Value> {
	ensure!(
		response.content_length().is_none_or(|n| n <= limit as u64),
		"server response exceeds limit"
	);
	let mut bytes = Vec::new();
	while let Some(chunk) = response
		.chunk()
		.await
		.context("server response interrupted")?
	{
		ensure!(
			bytes.len() + chunk.len() <= limit,
			"server response exceeds limit"
		);
		bytes.extend_from_slice(&chunk);
	}
	serde_json::from_slice(&bytes).context("server returned invalid JSON")
}

fn state(state: &str, code: &str) -> Value {
	json!({"state":state, "code":code, "events":[]})
}

/// Turns a refused request into a tool state. Busy and unavailable stay
/// distinct; only known machine codes are relayed, because an upstream proxy
/// can return arbitrary JSON.
fn http_state(status: StatusCode, body: Option<&Value>) -> Result<Value> {
	if let Some(message) = crate::commander::refusal(status, body) {
		bail!(message);
	}
	let code = body.and_then(|body| body["error"].as_str());
	match (status, code) {
		// The API sends `FailureKind::Busy` as 429, and a full read pool as
		// unavailable (503) with a busy code.
		(
			StatusCode::TOO_MANY_REQUESTS,
			Some(code @ ("commander_writer_busy" | "market_reads_busy")),
		)
		| (
			StatusCode::SERVICE_UNAVAILABLE,
			Some(code @ ("store_read_busy" | "commander_reader_busy" | "commander_interest_busy")),
		) => Ok(state("busy", code)),
		(StatusCode::TOO_MANY_REQUESTS, _) => Ok(state("busy", "http_429")),
		(
			StatusCode::SERVICE_UNAVAILABLE,
			Some(
				code @ ("eddn_inspector_unavailable"
				| "store_read_timeout"
				| "store_read_worker_unavailable"
				| "store_restart_required"
				| "commander_reader_timeout"
				| "commander_reader_unavailable"
				| "commander_checkpoint_missing"
				| "commander_checkpoint_unavailable"),
			),
		) => Ok(state("unavailable", code)),
		(StatusCode::SERVICE_UNAVAILABLE, _) => Ok(state("unavailable", "http_503")),
		(StatusCode::UNAUTHORIZED, _) => bail!("reader credential refused"),
		(
			StatusCode::BAD_REQUEST,
			Some(code @ ("invalid_inspector_cursor" | "invalid_inspector_radius")),
		) => bail!("request refused: {code}"),
		_ => bail!("server returned HTTP {status}; response body withheld"),
	}
}

/// Compacts a route page. Rows keep the route's order. The route returns at
/// most 128 rows of bounded size, so a page should always fit; the cut is a
/// defense against a future route change. If the row budget cuts a page short, the cursor stops at the last returned row, so the next
/// call reads the rest again from the route: nothing repeats or is skipped.
pub(crate) fn compact(page: &Value) -> Result<Value> {
	let status = page["status"]
		.as_str()
		.context("route page has no status")?;
	match status {
		"available" => {}
		"center_unavailable" => {
			return Ok(json!({
				"state":"position_unknown", "code":status, "events":[],
				"note":"No confirmed commander position; use scope all or wait for a location event.",
			}));
		}
		"not_configured" | "no_worker_status" | "migration_required" => {
			return Ok(json!({"state":"not_configured", "code":status, "events":[]}));
		}
		"unavailable" => return Ok(state("unavailable", "worker_status_unavailable")),
		_ => return Ok(state("unavailable", "unrecognized_status")),
	}
	let source = page["source_id"]
		.as_str()
		.context("route page has no source_id")?;
	let scanned_through = decimal(&page["next_after"]).context("route page has no cursor")?;
	let through = decimal(&page["through"]);
	let rows = page["events"].as_array().map_or(&[][..], Vec::as_slice);
	let mut events = Vec::new();
	let mut used = 0;
	let mut cut = false;
	for row in rows {
		let event = compact_event(row)?;
		let size = serde_json::to_vec(&event)?.len() + 1;
		if events.len() == MAX_ROWS || used + size > ROWS_BUDGET {
			cut = true;
			break;
		}
		used += size;
		events.push(event);
	}
	let after = if cut {
		// Rows are in ascending sequence, so the last returned row is a safe
		// exclusive cursor that rereads everything after it.
		events
			.last()
			.and_then(|row| row["sequence"].as_str())
			.context("first route row exceeds the result budget")?
			.to_owned()
	} else {
		scanned_through.clone()
	};
	let source_changed = page["source_changed"] == true;
	let reset = page["reset"] == true;
	let skipped = page["skipped"].as_u64().unwrap_or(0);
	let gap = (source_changed || reset || skipped > 0).then(|| {
		json!({
			"source_changed":source_changed,
			"cursor_reset":reset,
			"skipped":skipped,
			"skip_reasons":page["skip_reasons"],
			"note":if source_changed {
				"The previous cursor named another source and was not applied; this page starts that source afresh, and events between the two are not shown."
			} else if reset {
				"The worker acknowledgment moved behind the cursor; reading restarted at the current position."
			} else {
				"Some acknowledged records in the scanned range could not be read and are not returned."
			},
		})
	});
	let filter = &page["filter"];
	let mut result = json!({
		"state":"available",
		"scope":filter["scope"],
		"source_kind":page["source"],
		"source_changed":source_changed,
		"gap":gap,
		"events":events,
		"next":{"after":after, "source":source},
		"has_more":cut || page["has_more"] == true,
		"compacted_page":cut,
		"scanned_through":scanned_through,
		"acknowledged_through":through,
		"pending":decimal(&page["pending"]),
		"live_only":page["live_only"],
		"liveness":page["liveness"].as_str().unwrap_or("unknown"),
		"sampled_at_unix":page["sampled_at_unix"],
		"processing":"worker_acknowledged public EDDN observations; not database insertion, not the commander's own actions",
	});
	if filter["scope"] == "nearby" {
		let location = &filter["location"];
		result["filter"] = json!({
			"radius_ly":filter["radius_ly"],
			"center_ly":filter["center_ly"],
			"center_system_name":text(&location["system_name"]),
			"center_system_address":integer_text(&location["system_address"]),
			"center_observed_at":text(&location["observed_at"]),
			"transport_gap":filter["transport_gap"],
			"outside_radius":filter["outside_radius"],
			"unlocated":filter["unlocated"],
			"lookup_status":filter["lookup_status"],
		});
	}
	Ok(result)
}

fn compact_event(row: &Value) -> Result<Value> {
	let sequence = decimal(&row["sequence"]).context("route row has no sequence")?;
	let message = &row["payload"];
	let mut event = Map::new();
	event.insert("sequence".into(), json!(sequence));
	let mut put = |key: &str, value: Option<Value>| {
		if let Some(value) = value {
			event.insert(key.into(), value);
		}
	};
	put("kind", text(&row["kind"]));
	// The source time from the message.
	put("observed_at", text(&row["observed_at"]));
	// When the EDDN gateway received the message. There is no commander-side
	// receipt for public rows.
	put(
		"gateway_received_at",
		timestamp(&row["envelope"]["header"]["gatewayTimestamp"]),
	);
	put(
		"system_name",
		["StarSystem", "SystemName", "systemName", "System"]
			.iter()
			.find_map(|key| text(&message[*key])),
	);
	put(
		"system_address",
		integer_text(&message["SystemAddress"]).or_else(|| integer_text(&message["systemAddress"])),
	);
	put(
		"station_name",
		text(&message["StationName"]).or_else(|| text(&message["stationName"])),
	);
	put(
		"market_id",
		integer_text(&message["MarketID"]).or_else(|| integer_text(&message["marketId"])),
	);
	put("body_name", text(&message["BodyName"]));
	put("distance_ly", row["distance_ly"].as_f64().map(|d| json!(d)));
	put("position_basis", text(&row["position_basis"]));
	put("classification", text(&row["classification"]));
	Ok(Value::Object(event))
}

/// A decimal sequence from either a JSON string or an integer.
fn decimal(value: &Value) -> Option<String> {
	match value {
		Value::String(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => {
			Some(text.clone())
		}
		Value::Number(number) => number.as_u64().map(|n| n.to_string()),
		_ => None,
	}
}

/// An RFC 3339 time as sent, or nothing if it does not parse. Bounded by
/// the length check before parsing.
fn timestamp(value: &Value) -> Option<Value> {
	let text = value.as_str().filter(|text| text.len() <= 40)?;
	chrono::DateTime::parse_from_rfc3339(text).ok()?;
	Some(Value::String(text.to_owned()))
}

/// An unsigned game identifier as a lossless decimal string.
fn integer_text(value: &Value) -> Option<Value> {
	decimal(value).map(Value::String)
}

/// A string bounded by its serialized size, escapes included. A shortened
/// value is marked with a trailing ellipsis.
fn text(value: &Value) -> Option<Value> {
	let text = value.as_str()?;
	let cost = |c: char| match c {
		'"' | '\\' => 2,
		c if u32::from(c) < 0x20 => 6,
		c => c.len_utf8(),
	};
	if text.chars().map(cost).sum::<usize>() <= TEXT_BYTES {
		return Some(Value::String(text.to_owned()));
	}
	let mut out = String::new();
	let mut used = 3;
	for c in text.chars() {
		used += cost(c);
		if used > TEXT_BYTES {
			break;
		}
		out.push(c);
	}
	out.push('…');
	Some(Value::String(out))
}

#[cfg(test)]
#[path = "eddn_events_tests.rs"]
mod tests;
