//! When and for which system a source made an observation, for coverage reports.
use crate::eddn_short_schema;
use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde_json::Value;

/// Reads a time in the forms that sources use, and writes it in one that can be compared.
///
/// It accepts RFC 3339, and `2026-01-31 12:00:00`, which it takes as UTC. The result is
/// in UTC with nine digits of fractional seconds, so that texts sort by time.
///
/// # Errors
/// Returns an error if the value is no text, or not such a time.
pub fn timestamp(v: &Value) -> Result<String> {
	let raw = v.as_str().context("missing observation timestamp")?;
	// Spansh exports may use a UTC space separator without an offset.
	let parsed = DateTime::parse_from_rfc3339(raw)
		.or_else(|_| DateTime::parse_from_rfc3339(&format!("{}Z", raw.replace(' ', "T"))))?;
	Ok(parsed
		.with_timezone(&Utc)
		.to_rfc3339_opts(SecondsFormat::Nanos, true))
}

/// What [`spansh_system_observed_at`] returns for a record without a date.
///
/// It is no real time, so compare with it before using the result as one.
pub const UNKNOWN_SPANSH_TIME: &str = "0001-01-01T00:00:00.000000000Z";

/// When Spansh last learned about the system itself.
///
/// This is the record's date, or the oldest clock of its fields if that is at most an
/// hour older. Without a date it is [`UNKNOWN_SPANSH_TIME`].
///
/// # Errors
/// Returns an error when the system date is present but invalid.
pub fn spansh_system_observed_at(system: &Value) -> Result<String> {
	let Some(date) = system.get("date").filter(|date| !date.is_null()) else {
		return Ok(UNKNOWN_SPANSH_TIME.to_owned());
	};
	let date = timestamp(date)?;
	let clocks = system["timestamps"].as_object();
	let clocks: Result<Vec<_>> = clocks
		.into_iter()
		.flat_map(|clocks| clocks.values())
		.filter(|clock| !clock.is_null())
		.map(timestamp)
		.collect();
	// Normalized four-digit UTC years sort chronologically.
	let oldest = clocks.ok().and_then(|clocks| clocks.into_iter().min());
	let lag = |oldest: &str| {
		Some(date.parse::<DateTime<Utc>>().ok()? - oldest.parse::<DateTime<Utc>>().ok()?)
	};
	Ok(match oldest {
		Some(oldest)
			if lag(&oldest)
				.is_some_and(|lag| lag > TimeDelta::zero() && lag <= TimeDelta::hours(1)) =>
		{
			oldest
		}
		_ => date,
	})
}

/// Whether coverage reports skip a message, because it is about a station, a carrier or a
/// route and not about one system.
///
/// `envelope` is the whole EDDN message, with `$schemaRef`, `header` and `message`. Only
/// the schema decides. Market prices, which also name a station, are not skipped.
#[must_use]
pub fn is_without_system(envelope: &Value) -> bool {
	let schema = eddn_short_schema(envelope["$schemaRef"].as_str().unwrap_or(""));
	[
		"navroute/1",
		"dockinggranted/1",
		"dockingdenied/1",
		"fcmaterials_journal/1",
		"fcmaterials_capi/1",
		"outfitting/2",
		"outfitting/3",
		"shipyard/2",
	]
	.contains(&schema)
}

/// Reads the name of the system that an EDDN message is about.
///
/// `envelope` is the whole EDDN message, with `$schemaRef`, `header` and `message`. The
/// schema decides which field has the name. Some messages that [`is_without_system`]
/// finds have one too.
///
/// # Errors
/// Returns an error if the message has no such field, or an empty name in it.
pub fn eddn_system_name(envelope: &Value) -> Result<&str> {
	let schema = envelope["$schemaRef"]
		.as_str()
		.unwrap_or("")
		.trim_end_matches('#');
	let m = &envelope["message"];
	let field = match schema {
		"https://eddn.edcd.io/schemas/commodity/3"
		| "https://eddn.edcd.io/schemas/outfitting/2"
		| "https://eddn.edcd.io/schemas/outfitting/3"
		| "https://eddn.edcd.io/schemas/shipyard/2" => "systemName",
		"https://eddn.edcd.io/schemas/fssallbodiesfound/1"
		| "https://eddn.edcd.io/schemas/fssdiscoveryscan/1" => "SystemName",
		"https://eddn.edcd.io/schemas/codexentry/1" => "System",
		// Preserve journal-envelope compatibility for events also represented by
		// dedicated schemas, without accepting arbitrary conflicting aliases.
		"https://eddn.edcd.io/schemas/journal/1" => match m["event"].as_str() {
			Some("CodexEntry") if m.get("System").is_some() => "System",
			Some("FSSAllBodiesFound" | "FSSDiscoveryScan") if m.get("SystemName").is_some() => {
				"SystemName"
			}
			_ => "StarSystem",
		},
		_ => "StarSystem",
	};
	m[field]
		.as_str()
		.filter(|name| !name.is_empty())
		.with_context(|| format!("missing {field}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn the_oldest_clock_counts_only_if_it_is_close_to_the_date() {
		let at = |system: Value| spansh_system_observed_at(&system).unwrap();
		assert_eq!(at(json!({})), UNKNOWN_SPANSH_TIME);
		for (clocks, expected) in [
			(json!({}), "2026-01-02T12:00:00.000000000Z"),
			(
				json!({"a": "2026-01-02 11:30:00", "b": null}),
				"2026-01-02T11:30:00.000000000Z",
			),
			(
				json!({"a": "2026-01-02 10:30:00"}),
				"2026-01-02T12:00:00.000000000Z",
			),
			(
				json!({"a": "2026-01-02 11:30:00", "b": "?"}),
				"2026-01-02T12:00:00.000000000Z",
			),
		] {
			let system = json!({"date": "2026-01-02 12:00:00", "timestamps": clocks});
			assert_eq!(at(system), expected);
		}
		spansh_system_observed_at(&json!({"date": "?"})).unwrap_err();
	}

	#[test]
	fn system_name_is_selected_by_the_eddn_schema_contract() {
		for (schema, field) in [
			("commodity/3", "systemName"),
			("journal/1", "StarSystem"),
			("fssallbodiesfound/1", "SystemName"),
			("fssdiscoveryscan/1", "SystemName"),
			("codexentry/1", "System"),
			("fssbodysignals/1", "StarSystem"),
			("fsssignaldiscovered/1", "StarSystem"),
			("scanbarycentre/1", "StarSystem"),
			("approachsettlement/1", "StarSystem"),
			("navbeaconscan/1", "StarSystem"),
		] {
			let mut v = json!({"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}#"),"message":{}});
			eddn_system_name(&v).unwrap_err();
			v["message"][field] = json!("Canonical System");
			assert_eq!(eddn_system_name(&v).unwrap(), "Canonical System");
			for alias in ["systemName", "SystemName", "System", "StarSystem"] {
				if alias != field {
					v["message"][alias] = json!("Conflicting Alias");
				}
			}
			assert_eq!(eddn_system_name(&v).unwrap(), "Canonical System");
		}
	}
	#[test]
	fn journal_system_name_compatibility_keeps_the_event_specific_field() {
		for (event, names, expected) in [
			(
				"CodexEntry",
				json!({"System":"Codex System","StarSystem":"Other"}),
				"Codex System",
			),
			(
				"CodexEntry",
				json!({"StarSystem":"Legacy Codex"}),
				"Legacy Codex",
			),
			(
				"FSSDiscoveryScan",
				json!({"SystemName":"Discovery System","StarSystem":"Other"}),
				"Discovery System",
			),
			(
				"FSSAllBodiesFound",
				json!({"SystemName":"Found System","StarSystem":"Other"}),
				"Found System",
			),
			(
				"FSSDiscoveryScan",
				json!({"StarSystem":"Legacy Discovery"}),
				"Legacy Discovery",
			),
			(
				"FSSAllBodiesFound",
				json!({"StarSystem":"Legacy Found"}),
				"Legacy Found",
			),
		] {
			let mut envelope =
				json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","message":names});
			envelope["message"]["event"] = json!(event);
			assert_eq!(eddn_system_name(&envelope).unwrap(), expected);
		}
	}
}
