//! The commander's saved objective, notes and observed location. The document
//! keeps the shape that earlier event servers stored.
use super::{invalid, iso};
use anyhow::{Result, ensure};
use chrono::{DateTime, FixedOffset};
use edd_events::JournalEvent;
use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_NOTES: usize = 16;

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObjectiveArgs {
	#[schemars(length(min = 1, max = 1000))]
	pub(crate) description: String,
	#[schemars(length(min = 1, max = 200))]
	pub(crate) target_station: Option<String>,
	#[schemars(length(min = 1, max = 200))]
	pub(crate) target_system: Option<String>,
	/// Decimal string. Supply it together with `target_market_id`.
	#[schemars(regex(pattern = r"^(0|[1-9][0-9]{0,19})$"))]
	pub(crate) target_system_address: Option<String>,
	/// Decimal string. Supply it together with `target_system_address`.
	#[schemars(regex(pattern = r"^(0|[1-9][0-9]{0,19})$"))]
	pub(crate) target_market_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoteArgs {
	#[schemars(length(min = 1, max = 500))]
	pub(crate) note: String,
}

pub(super) fn empty() -> Value {
	json!({"objective": null, "notes": [], "location": null})
}

fn text(value: &str, limit: usize) -> Option<&str> {
	let trimmed = value.trim();
	(!trimmed.is_empty()
		&& value.chars().count() <= limit
		&& !value.chars().any(|c| u32::from(c) < 32))
	.then_some(trimmed)
}

/// Game IDs exceed the 53 bits that some JSON consumers keep.
fn decimal_id(value: &Value) -> Option<String> {
	match value {
		Value::Number(number) => number.as_u64().map(|id| id.to_string()),
		Value::String(id) => decimal(id).map(|id| id.to_string()),
		_ => None,
	}
}

fn decimal(id: &str) -> Option<u64> {
	let canonical = id == "0" || !id.starts_with('0');
	(canonical && id.bytes().all(|byte| byte.is_ascii_digit()))
		.then(|| id.parse().ok())
		.flatten()
}

pub(super) fn time(value: &str) -> Option<DateTime<FixedOffset>> {
	DateTime::parse_from_rfc3339(value).ok()
}

pub(super) fn set_objective(
	context: &mut Value,
	args: &ObjectiveArgs,
	latest: Option<u64>,
	now: f64,
) -> Result<()> {
	let description = text(&args.description, 1000)
		.ok_or_else(|| invalid("Objective description is required, at most 1000 characters"))?;
	let name = |value: &Option<String>| match value {
		Some(value) => text(value, 200)
			.map(|value| Some(value.to_owned()))
			.ok_or_else(|| invalid("Invalid objective target")),
		None => Ok(None),
	};
	let (station, system) = (name(&args.target_station)?, name(&args.target_system)?);
	let (address, market) = (&args.target_system_address, &args.target_market_id);
	ensure!(
		[address, market]
			.into_iter()
			.flatten()
			.all(|id| decimal(id).is_some()),
		invalid("Objective IDs must be unsigned 64-bit decimal strings")
	);
	ensure!(
		address.is_some() == market.is_some(),
		invalid("Supply both target_system_address and target_market_id")
	);
	let identity = if market.is_some() {
		"resolved"
	} else if station.is_some() {
		"name_only"
	} else {
		"unspecified"
	};
	let after = latest.max(context["location"]["sequence"].as_u64());
	context["objective"] = json!({
		"description": description,
		"target_station": station,
		"target_system": system,
		"target_system_address": address,
		"target_market_id": market,
		"status": "active",
		"target_identity": identity,
		"revision": uuid::Uuid::new_v4().simple().to_string(),
		"after_sequence": after,
		"source": "user_request",
		"set_at": iso(now),
		"completion_evidence": null,
		"unconfirmed_docking": null,
	});
	Ok(())
}

/// Drop an active objective. A completed one stays as evidence.
pub(super) fn clear_objective(context: &mut Value) {
	if context["objective"]["status"] == "active" {
		context["objective"] = Value::Null;
	}
}

pub(super) fn remember(context: &mut Value, args: &NoteArgs, now: f64) -> Result<()> {
	let note = text(&args.note, 500)
		.ok_or_else(|| invalid("Expected one user-requested note of at most 500 characters"))?;
	let mut notes: Vec<Value> = context["notes"]
		.as_array()
		.into_iter()
		.flatten()
		.filter(|saved| saved["text"] != note)
		.cloned()
		.collect();
	notes.push(json!({"text": note, "source": "user_request", "recorded_at": iso(now)}));
	notes.drain(..notes.len().saturating_sub(MAX_NOTES));
	context["notes"] = notes.into();
	Ok(())
}

pub(super) fn observe(context: &mut Value, event: &JournalEvent) {
	let docked = event.kind == "Docked";
	if !matches!(
		event.kind.as_str(),
		"Location" | "FSDJump" | "CarrierJump" | "Docked" | "Undocked"
	) {
		return;
	}
	let name = |key: &str| {
		event.payload[key]
			.as_str()
			.and_then(|value| text(value, 200))
	};
	context["location"] = json!({
		"system": name("StarSystem"),
		"station": docked.then(|| name("StationName")).flatten(),
		"system_address": decimal_id(&event.payload["SystemAddress"]),
		"market_id": docked.then(|| decimal_id(&event.payload["MarketID"])).flatten(),
		"basis": event.kind,
		"sequence": event.sequence,
		"observed_at": event.observed_at,
	});
	if docked && context["objective"]["status"] == "active" {
		observe_docking(context, event);
	}
}

fn observe_docking(context: &mut Value, event: &JournalEvent) {
	let location = context["location"].clone();
	let objective = &mut context["objective"];
	// An objective without a revision predates these checks; the user must set
	// it again. A newer sequence alone cannot make an old imported event fresh.
	let Some(revision) = objective["revision"].as_str().map(str::to_owned) else {
		return;
	};
	let after = objective["after_sequence"].as_u64();
	let armed = objective["set_at"].as_str().and_then(time);
	let observed = event.observed_at.as_deref().and_then(time);
	if after.is_some_and(|after| event.sequence <= after)
		|| armed.is_none()
		|| observed.is_none()
		|| observed <= armed
	{
		return;
	}
	let evidence = json!({
		"kind": "Docked",
		"event_id": event.id,
		"sequence": event.sequence,
		"observed_at": event.observed_at,
		"objective_revision": revision,
		"system_address": location["system_address"],
		"market_id": location["market_id"],
	});
	let same = |place: &Value, target: &Value| {
		place
			.as_str()
			.zip(target.as_str())
			.is_some_and(|(place, target)| place.to_lowercase() == target.to_lowercase())
	};
	match objective["target_identity"].as_str() {
		Some("resolved")
			if location["system_address"] == objective["target_system_address"]
				&& location["market_id"] == objective["target_market_id"] =>
		{
			objective["status"] = "completed".into();
			objective["completion_evidence"] = evidence;
		}
		Some("name_only")
			if objective["unconfirmed_docking"].is_null()
				&& same(&location["station"], &objective["target_station"])
				&& (objective["target_system"].is_null()
					|| same(&location["system"], &objective["target_system"])) =>
		{
			objective["unconfirmed_docking"] = evidence;
		}
		_ => {}
	}
}
