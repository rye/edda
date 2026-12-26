//! Compact views of the database performance feeds.
use crate::Bridge;
use anyhow::{Result, ensure};
use edd_domain::query::QueryPerformanceQuery;
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Fifty statements with full text and plan, or every phase with a full trend,
/// exceed the ordinary limit. Both shrink before they reach the client.
const FEED_BYTES: usize = 4 * 1024 * 1024;
const LISTED_TEXT_CHARS: usize = 300;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceKind {
	Eddn,
	Import,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WriteTimingArgs {
	/// Only live EDDN writes or only imports; default both.
	source_kind: Option<SourceKind>,
	/// One phase name, for example `entity_upsert`. Adds its 24-hour trend.
	phase: Option<String>,
}

impl Bridge {
	pub(crate) async fn query_performance(&self, args: QueryPerformanceQuery) -> Result<Value> {
		ensure!(
			args.bounds().is_some(),
			"hours must be 1..336, limit 1..50 and query_id a decimal 64-bit integer"
		);
		let path = "/v1/dashboard/galaxy/query-performance";
		let feed = self
			.for_everyone()
			.private_query_limit(path, &args, FEED_BYTES)
			.await?;
		Ok(query_performance_view(feed, args.query_id.is_some()))
	}

	pub(crate) async fn write_timing(&self, args: WriteTimingArgs) -> Result<Value> {
		let path = "/v1/dashboard/galaxy/write-timing";
		let feed = self
			.for_everyone()
			.private_query_limit(path, &json!({}), FEED_BYTES)
			.await?;
		Ok(write_timing_view(feed, &args))
	}
}

fn shorten(row: &mut Value, key: &str) {
	let Some(text) = row[key].as_str() else {
		return;
	};
	if let Some((end, _)) = text.char_indices().nth(LISTED_TEXT_CHARS) {
		row[key] = json!(format!("{}…", &text[..end]));
	}
}

fn query_performance_view(mut feed: Value, detail: bool) -> Value {
	let Some(report) = feed.get_mut("report") else {
		return feed;
	};
	for finding in report["findings"].as_array_mut().into_iter().flatten() {
		shorten(finding, "statement");
	}
	if !detail {
		for statement in report["statements"].as_array_mut().into_iter().flatten() {
			shorten(statement, "text");
			if let Some(fields) = statement.as_object_mut() {
				let plan = fields.remove("plan");
				fields.remove("plan_is_estimate");
				fields.insert(
					"has_plan".into(),
					json!(plan.is_some_and(|plan| !plan.is_null())),
				);
			}
		}
	}
	feed
}

fn write_timing_view(mut feed: Value, args: &WriteTimingArgs) -> Value {
	let Some(phases) = feed
		.get_mut("phases")
		.and_then(Value::as_array_mut)
		.map(std::mem::take)
	else {
		return feed;
	};
	let source = args.source_kind.map(|kind| json!(kind));
	let (mut listed, mut names) = (Vec::new(), Vec::new());
	for mut phase in phases {
		if source
			.as_ref()
			.is_some_and(|kind| phase["source_kind"] != *kind)
		{
			continue;
		}
		names.push(json!({"source_kind":phase["source_kind"],"phase":phase["phase"]}));
		if args
			.phase
			.as_ref()
			.is_some_and(|name| phase["phase"] != **name)
		{
			continue;
		}
		let slowest = phase["trend"].as_array().and_then(|points| {
			points
				.iter()
				.max_by_key(|point| (point["p99_micros"].as_i64(), point["max_micros"].as_i64()))
				.cloned()
		});
		phase["slowest_24h"] = slowest.unwrap_or(Value::Null);
		if args.phase.is_none()
			&& let Some(fields) = phase.as_object_mut()
		{
			fields.remove("trend");
		}
		listed.push(phase);
	}
	// Says which names exist when the requested one does not.
	if listed.is_empty() {
		feed["available_phases"] = json!(names);
	}
	feed["phases"] = json!(listed);
	feed
}

#[cfg(test)]
mod tests {
	use super::*;

	fn report() -> Value {
		json!({"status":"available","report":{
			"findings":[{"rule":"slow_statement","statement":"é".repeat(400)}],
			"statements":[
				{"query_id":"-9007199254740993","text":"x".repeat(400),"plan":{"node":"Seq Scan"},"plan_is_estimate":true},
				{"query_id":"2","text":"SELECT ?","plan":null,"plan_is_estimate":true},
			],
		}})
	}

	#[test]
	fn lists_shorten_text_and_leave_plans_for_the_detail_view() {
		let list = query_performance_view(report(), false);
		let rows = &list["report"]["statements"];
		assert_eq!(rows[0]["text"], format!("{}…", "x".repeat(300)));
		assert_eq!(rows[0]["has_plan"], true);
		assert!(rows[0].get("plan").is_none());
		assert_eq!(rows[1]["text"], "SELECT ?");
		assert_eq!(rows[1]["has_plan"], false);
		assert_eq!(
			list["report"]["findings"][0]["statement"],
			format!("{}…", "é".repeat(300))
		);
		let detail = query_performance_view(report(), true);
		assert_eq!(
			detail["report"]["statements"],
			report()["report"]["statements"]
		);
	}

	#[test]
	fn an_unavailable_feed_keeps_only_its_status() {
		for status in ["permission_required", "not_configured"] {
			let feed = json!({"status":status});
			assert_eq!(query_performance_view(feed.clone(), false), feed);
			assert_eq!(
				write_timing_view(feed.clone(), &WriteTimingArgs::default()),
				feed
			);
		}
	}

	#[test]
	fn timing_summarizes_phases_and_gives_one_phase_its_trend() {
		let point =
			|end: u64, p99: u64| json!({"window_end":end,"p99_micros":p99,"max_micros":p99});
		let feed = json!({"status":"available","phases":[
			{"source_kind":"eddn","phase":"commit","latest":point(3, 1),"trend":[point(1, 5), point(2, 9), point(3, 1)]},
			{"source_kind":"import","phase":"commit","latest":null,"trend":[]},
			{"source_kind":"import","phase":"decode","latest":null,"trend":[]},
		]});
		let all = write_timing_view(feed.clone(), &WriteTimingArgs::default());
		assert_eq!(all["phases"].as_array().unwrap().len(), 3);
		assert_eq!(all["phases"][0]["slowest_24h"], point(2, 9));
		assert_eq!(all["phases"][1]["slowest_24h"], Value::Null);
		assert!(all["phases"][0].get("trend").is_none());
		let one = write_timing_view(
			feed.clone(),
			&WriteTimingArgs {
				source_kind: Some(SourceKind::Eddn),
				phase: Some("commit".into()),
			},
		);
		assert_eq!(one["phases"].as_array().unwrap().len(), 1);
		assert_eq!(one["phases"][0]["trend"].as_array().unwrap().len(), 3);
		let none = write_timing_view(
			feed,
			&WriteTimingArgs {
				source_kind: Some(SourceKind::Import),
				phase: Some("missing".into()),
			},
		);
		assert_eq!(none["phases"], json!([]));
		assert_eq!(none["available_phases"].as_array().unwrap().len(), 2);
	}
}
