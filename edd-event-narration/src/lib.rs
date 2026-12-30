//! Says in a few short English sentences what a journal event reports.
//!
//! The game describes what happens as JSON events in a journal. [`narrate`] turns one of
//! them into text such as "Docking confirmed at Synthetic Port." for a commander who
//! listens or reads along.
//!
//! - It uses only the event that it is given. It knows nothing about earlier events, so
//!   it can't give totals.
//! - It does not decide whether an event is new, wanted or worth saying. The crate
//!   `edd-announcements` does that for a live stream.
//! - What the event leaves out is left out or called unavailable. A missing amount is
//!   never given as zero.
//! - For an event type that it has no sentence for, the text has the type and nothing
//!   else from the event.
//! - Names from the event are cut to 100 characters, without control characters and
//!   invisible ones.
//!
//! The text of a [`Narration`] is for a screen. For a voice, pass it to [`speech_text`],
//! which spells out names such as `A 5 a`.
//!
//! ```
//! use edd_event_narration::{narrate, speech_text};
//! use serde_json::json;
//!
//! let event = json!({ "event": "Docked", "StationName": "Synthetic Port 7" });
//! let narration = narrate(&event).expect("the event has a type");
//! assert_eq!(narration.text, "Docking confirmed at Synthetic Port 7.");
//! assert_eq!(speech_text(&event, &narration), "Docking confirmed at Synthetic Port seven.");
//! ```
use serde_json::Value;
use std::{fmt::Write as _, num::NonZeroU64};

/// What to say about an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Narration {
	/// The type of the event, by the name that the game uses, for example `Docked`.
	pub kind: String,
	/// One or more sentences for a screen. [`speech_text`] makes the text for a voice.
	///
	/// The number depends on the event: the signals of a body have a sentence for each
	/// kind.
	pub text: String,
}

/// What to say beyond the event itself.
///
/// The default is what [`narrate`] uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NarrationOptions {
	/// How much the ship can carry, in tonnes.
	///
	/// It is used to say how many loads a construction site still needs. With `None`,
	/// that number is said to be unavailable.
	pub load_tonnes: Option<NonZeroU64>,
	/// Whether to say how many places for planetary mining a body has.
	///
	/// They are routine unless somebody is looking for a material.
	pub mining_locations: bool,
}

/// Says what a journal event reports, with the default options.
///
/// `event` is the whole event as JSON, with its type in the field `event`. The result is
/// `None` if there is no such type, if it has other characters than ASCII letters, digits
/// and underscores, or if it is longer than 64 of them. It is also `None` for an event
/// that lists the signals of a body if all of them are places for planetary mining.
#[must_use]
pub fn narrate(event: &Value) -> Option<Narration> {
	narrate_with(event, &NarrationOptions::default())
}

/// Does the same as [`narrate`], with options.
#[must_use]
pub fn narrate_with(event: &Value, options: &NarrationOptions) -> Option<Narration> {
	let load_tonnes = options.load_tonnes.map(NonZeroU64::get);
	let include_mining_locations = options.mining_locations;
	let kind = event.get("event")?.as_str()?;
	if kind.is_empty()
		|| kind.len() > 64
		|| !kind.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
	{
		return None;
	}
	let text = match kind {
		"Bounty" => match bounty_amount(event) {
			Some(amount) => format!("Bounty voucher awarded: {amount} credits."),
			None => "Bounty voucher awarded; amount unavailable.".into(),
		},
		"CommitCrime" => crime_text(event),
		"CrimeBountyPayoff" => {
			crime_payoff_text(event).unwrap_or_else(|| "Crime payoff recorded.".into())
		}
		"ColonisationConstructionDepot" => construction_text(event, load_tonnes),
		"ColonisationContribution" => {
			"Construction delivery recorded. Awaiting a depot report for remaining loads.".into()
		}
		"Disembark" => vehicle_transition_text(event, false),
		"Embark" => vehicle_transition_text(event, true),
		"LaunchSRV" => location_text("SRV deployed from the ship", event),
		"DockSRV" => location_text("SRV docked with the ship", event),
		"Touchdown" => {
			let confirmation = if event.get("OnPlanet").and_then(Value::as_bool) == Some(false)
				|| event.get("OnStation").and_then(Value::as_bool) == Some(true)
			{
				"Touchdown recorded"
			} else {
				"Ship surface landing recorded"
			};
			with_name(confirmation, "on", field(event, "Body"))
		}
		"Docked" => with_name("Docking confirmed", "at", field(event, "StationName")),
		"FSDJump" => with_name("Arrival confirmed", "in", field(event, "StarSystem")),
		"MaterialCollected" => {
			let material = field(event, "Name_Localised").or_else(|| field(event, "Name"));
			match (event.get("Count").and_then(Value::as_u64), material) {
				(Some(count), Some(name)) => {
					format!("Material collection recorded: {count} units of {name} collected.")
				}
				(Some(count), None) => {
					format!("Material collection recorded: {count} units collected.")
				}
				(None, Some(name)) => {
					format!("Material collection recorded for {name}; quantity unavailable.")
				}
				(None, None) => "Material collection recorded; quantity unavailable.".into(),
			}
		}
		"MaterialTrade" => "Material trade recorded.".into(),
		"Scan" => scan_text(event),
		"FSSBodySignals" | "SAASignalsFound" => {
			let text = signal_text(event, include_mining_locations);
			if text.is_empty() {
				return None;
			}
			text
		}
		"FSSDiscoveryScan" => match event.get("BodyCount").and_then(Value::as_u64) {
			Some(count) => {
				format!("Discovery scan recorded. Reported bodies in system: {count}.")
			}
			None => "Discovery scan recorded; body count unavailable.".into(),
		},
		"SAAScanComplete" => with_name(
			"Detailed surface scan complete",
			"for",
			scan_body_label(event),
		),
		"FSSAllBodiesFound" => "Full spectrum scan reports all bodies found in this system.".into(),
		"ScanOrganic" => match event.get("ScanType").and_then(Value::as_str) {
			Some("Log") => "Organic scan logged.".into(),
			Some("Sample") => "Organic sample recorded.".into(),
			Some("Analyse") => "Organic analysis recorded.".into(),
			_ => "Organic scan recorded.".into(),
		},
		_ => format!("Journal event {kind} received."),
	};
	Some(Narration {
		kind: kind.into(),
		text,
	})
}

fn construction_text(event: &Value, load_tonnes: Option<u64>) -> String {
	if event.get("ConstructionFailed").and_then(Value::as_bool) == Some(true) {
		return "Construction depot reports construction failed.".into();
	}
	if event.get("ConstructionComplete").and_then(Value::as_bool) == Some(true) {
		return "Construction complete. 0 loads remaining.".into();
	}
	let mut text = "Construction depot update.".to_owned();
	// A full report already includes deliveries. Never subtract contributions again.
	let remaining = event
		.get("ResourcesRequired")
		.and_then(Value::as_array)
		.and_then(|rows| {
			if rows.is_empty() || rows.len() > 128 {
				return None;
			}
			let mut names = std::collections::BTreeSet::new();
			rows.iter().try_fold(0_u64, |sum, row| {
				let name = row.get("Name")?.as_str()?;
				let key = name
					.trim()
					.trim_start_matches('$')
					.trim_end_matches(';')
					.to_ascii_lowercase();
				if key.is_empty() || !names.insert(key) {
					return None;
				}
				let required = row.get("RequiredAmount")?.as_u64()?;
				let provided = row.get("ProvidedAmount")?.as_u64()?;
				sum.checked_add(required.saturating_sub(provided))
			})
		});
	match remaining {
		Some(remaining) => {
			write!(text, " {remaining} tonnes remaining.")
				.expect("writing to a String cannot fail");
			if let Some(size) = load_tonnes {
				let loads = remaining.div_ceil(size);
				write!(
					text,
					" {loads} {} remaining at {size} tonnes per load, rounded up.",
					if loads == 1 { "load" } else { "loads" }
				)
				.expect("writing to a String cannot fail");
			} else {
				text.push_str(" Load count unavailable; load size not configured.");
			}
		}
		None => text.push_str(" Remaining tonnage and load count unavailable."),
	}
	text
}

fn with_name(confirmation: &str, preposition: &str, name: Option<String>) -> String {
	match name {
		Some(name) => format!("{confirmation} {preposition} {name}."),
		None => format!("{confirmation}."),
	}
}

fn vehicle_transition_text(event: &Value, boarding: bool) -> String {
	let srv = event.get("SRV").and_then(Value::as_bool);
	let taxi = event.get("Taxi").and_then(Value::as_bool);
	let multicrew = event.get("Multicrew").and_then(Value::as_bool);
	let vehicle = if taxi == Some(true) && (srv == Some(true) || multicrew == Some(true)) {
		None // contradictory hints must not become a confident vehicle claim
	} else if srv == Some(true) {
		Some("the SRV")
	} else if taxi == Some(true) {
		Some("a taxi")
	} else if multicrew == Some(true) {
		Some(if srv == Some(false) {
			"another player's ship"
		} else {
			"another player's vessel"
		})
	} else if srv == Some(false) {
		Some("the ship")
	} else {
		None
	};
	let confirmation = match (boarding, vehicle) {
		(true, Some(vehicle)) => format!("Boarded {vehicle}"),
		(true, None) => "Boarding recorded".into(),
		(false, Some(vehicle)) => format!("Disembarked from {vehicle}. Now on foot"),
		(false, None) => "Disembarked. Now on foot".into(),
	};
	location_text(&confirmation, event)
}

fn location_text(confirmation: &str, event: &Value) -> String {
	let station = field(event, "StationName");
	let body = field(event, "Body").or_else(|| field(event, "BodyName"));
	if event.get("OnStation").and_then(Value::as_bool) == Some(true) {
		return with_name(
			confirmation,
			"at",
			Some(station.unwrap_or_else(|| "a station".into())),
		);
	}
	if event.get("OnPlanet").and_then(Value::as_bool) == Some(true) {
		return with_name(
			confirmation,
			"on",
			Some(body.unwrap_or_else(|| "a planetary surface".into())),
		);
	}
	// Without the location flags, labels remain context rather than an invented
	// surface/station/point-of-interest assertion.
	if let Some(body) = body {
		return format!("{confirmation}. Body: {body}.");
	}
	if let Some(station) = station {
		return format!("{confirmation}. Location: {station}.");
	}
	if let Some(system) = field(event, "StarSystem") {
		return format!("{confirmation}. System: {system}.");
	}
	format!("{confirmation}.")
}

/// Prefer an explicit total. An invalid present amount must not silently become zero
/// or be replaced by an unrelated amount. The legacy single Reward covers skimmers.
fn bounty_amount(event: &Value) -> Option<u64> {
	if let Some(value) = event.get("TotalReward") {
		return value.as_u64();
	}
	if let Some(value) = event.get("Reward") {
		return value.as_u64();
	}
	let rewards = event.get("Rewards")?.as_array()?;
	if rewards.is_empty() {
		return None;
	}
	rewards.iter().try_fold(0_u64, |sum, item| {
		sum.checked_add(item.get("Reward")?.as_u64()?)
	})
}

fn crime_text(event: &Value) -> String {
	let mut text = "Crime recorded.".to_owned();
	let mut has_penalty_field = false;
	for (key, description) in [("Bounty", "Bounty incurred"), ("Fine", "Fine incurred")] {
		if let Some(value) = event.get(key) {
			has_penalty_field = true;
			match value.as_u64() {
				Some(amount) => write!(text, " {description}: {amount} credits.")
					.expect("writing to a String cannot fail"),
				None => write!(text, " {description}; amount unavailable.")
					.expect("writing to a String cannot fail"),
			}
		}
	}
	if !has_penalty_field {
		text.push_str(" Penalty amount unavailable.");
	}
	text
}

fn crime_payoff_text(event: &Value) -> Option<String> {
	let jurisdictions = event.get("Jurisdictions")?.as_array()?;
	let mut fine = 0_u64;
	let mut bounty = 0_u64;
	for jurisdiction in jurisdictions {
		fine = fine.checked_add(jurisdiction.get("Fine")?.as_u64()?)?;
		bounty = bounty.checked_add(jurisdiction.get("Bounty")?.as_u64()?)?;
	}
	if fine == 0 && bounty == 0 {
		return None;
	}

	let mut sentences = Vec::new();
	match event
		.get("WasGlobalPayoff")
		.map_or(Some(0), Value::as_u64)?
	{
		0 => {}
		1 => sentences.push("Global payoff.".into()),
		_ => return None,
	}
	for (description, amount) in [("Fines paid", fine), ("Bounties paid", bounty)] {
		if amount > 0 {
			sentences.push(format!(
				"{description}: {} credits.",
				grouped_credits(amount)
			));
		}
	}
	if let Some(value) = event.get("MaxTierPaidOff") {
		sentences.push(format!("Tier {}.", value.as_u64()?));
	}
	Some(sentences.join(" "))
}

fn grouped_credits(amount: u64) -> String {
	let digits = amount.to_string();
	let mut grouped = String::new();
	for (index, digit) in digits.bytes().enumerate() {
		if index > 0 && (digits.len() - index).is_multiple_of(3) {
			grouped.push(',');
		}
		grouped.push(char::from(digit));
	}
	grouped
}

/// A short name for the body in an event, for example `Body A 5 a`, `Planet 2` or
/// `Neutron star B`.
///
/// It leaves out the name of the system and puts the kind of body in front. The full name
/// stays if the event has no `StarSystem`, or if the name of the body does not begin with
/// that of the system. It also stays for a star that is called like its system. A ring
/// gets no word in front.
///
/// The result is `None` if the event has no `BodyName`.
#[must_use]
pub fn scan_body_label(event: &Value) -> Option<String> {
	let body = field(event, "BodyName")?;
	let Some(system) = field(event, "StarSystem") else {
		return Some(body);
	};
	// Require a complete system prefix and a nonempty body designation. Special
	// names and the primary star (whose name is the system name) stay intact.
	let Some(designation) = body
		.strip_prefix(&system)
		.and_then(|suffix| suffix.strip_prefix(' '))
		.filter(|suffix| !suffix.is_empty())
	else {
		return Some(body);
	};
	if is_ring(event) {
		return Some(designation.to_owned());
	}
	let body_type = field(event, "BodyType");
	let label = match field(event, "StarType").as_deref() {
		Some("H" | "SupermassiveBlackHole") => "Black hole",
		Some("N") => "Neutron star",
		Some(_) => "Star",
		None if body_type
			.as_deref()
			.is_some_and(|kind| kind.eq_ignore_ascii_case("star")) =>
		{
			"Star"
		}
		// A planet class also appears on moons. Use the neutral label unless
		// the event explicitly identifies the body as a planet.
		None if body_type
			.as_deref()
			.is_some_and(|kind| kind.eq_ignore_ascii_case("planet")) =>
		{
			"Planet"
		}
		None => "Body",
	};
	Some(format!("{label} {designation}"))
}

fn scan_text(event: &Value) -> String {
	let mut text = match scan_body_label(event) {
		Some(body) => format!("Scanned {body}."),
		None => "Scanned.".into(),
	};
	if let Some(class) = field(event, "PlanetClass") {
		write!(text, " {}.", class.strip_suffix(" body").unwrap_or(&class))
			.expect("writing to a String cannot fail");
	} else if let Some(star_type) = field(event, "StarType") {
		write!(text, " Type {star_type}.").expect("writing to a String cannot fail");
	} else if let Some(body_type) = field(event, "BodyType") {
		write!(text, " Body type: {body_type}.").expect("writing to a String cannot fail");
	}
	if !is_ring(event) {
		text.push_str(match event.get("Landable").and_then(Value::as_bool) {
			Some(true) => " Landable.",
			Some(false) => " Not landable.",
			None => "",
		});
	}
	// The raw event does not supply the population/reliability context needed to
	// interpret WasFootfalled=false. Do not narrate a first-footfall guarantee.
	text
}

fn is_ring(event: &Value) -> bool {
	event
		.get("BodyType")
		.and_then(Value::as_str)
		.is_some_and(|v| v.eq_ignore_ascii_case("ring"))
		|| field(event, "BodyName").is_some_and(|name| name.to_ascii_lowercase().ends_with(" ring"))
}

/// Writes a name so that a voice reads it out clearly.
///
/// Digits become words, one by one. Letters that stand alone get quotation marks, so that
/// a voice does not read "a" as a word.
///
/// ```
/// assert_eq!(edd_event_narration::spoken_label("Body A 12 a"), r#"Body "A" one two "a""#);
/// ```
#[must_use]
pub fn spoken_label(label: &str) -> String {
	const DIGITS: [&str; 10] = [
		"zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
	];
	let mut output = String::new();
	for c in label.chars() {
		if let Some(digit) = c.to_digit(10) {
			if !output.is_empty() && !output.ends_with(' ') {
				output.push(' ');
			}
			output.push_str(DIGITS[digit as usize]);
			output.push(' ');
		} else {
			if c.is_whitespace() && output.ends_with(' ') {
				continue;
			}
			output.push(c);
		}
	}
	output
		.trim_end()
		.split(' ')
		.map(|word| {
			if word.len() == 1 && word.as_bytes()[0].is_ascii_alphabetic() {
				format!("\"{word}\"")
			} else {
				word.to_owned()
			}
		})
		.collect::<Vec<_>>()
		.join(" ")
}

/// The text of a narration for a voice.
///
/// It writes the names of the event's body, system and station as [`spoken_label`] does.
/// `event` must be the event that the narration was made from, because the names are
/// found there.
pub fn speech_text(event: &Value, narration: &Narration) -> String {
	let mut labels: Vec<_> = ["BodyName", "Body", "StarSystem", "StationName"]
		.into_iter()
		.filter_map(|key| field(event, key))
		.collect();
	if matches!(
		event.get("event").and_then(Value::as_str),
		Some("Scan" | "FSSBodySignals" | "SAASignalsFound" | "SAAScanComplete")
	) && let Some(label) = scan_body_label(event)
	{
		labels.push(label);
	}
	labels.sort_by_key(|label| std::cmp::Reverse(label.len()));
	labels.dedup();
	let mut text = narration.text.clone();
	for (roman, number) in [
		("I", "1"),
		("II", "2"),
		("III", "3"),
		("IV", "4"),
		("V", "5"),
	] {
		text = text.replace(
			&format!("Sudarsky class {roman} gas giant"),
			&format!("Sudarsky Class {number} gas giant"),
		);
	}
	labels.into_iter().fold(text, |text, label| {
		text.replace(&label, &spoken_label(&label))
	})
}

#[derive(Default)]
struct SignalCount {
	reported: bool,
	value: Option<u64>,
}

impl SignalCount {
	fn observe(&mut self, value: Option<u64>) {
		// A repeated category might be a duplicate observation rather than
		// disjoint signals. Do not invent a total by adding those counts.
		self.value = if self.reported { None } else { value };
		self.reported = true;
	}
}

fn signal_text(event: &Value, include_mining_locations: bool) -> String {
	let mut text = match scan_body_label(event) {
		Some(body) => format!("{body}."),
		None => "Body signals.".into(),
	};
	let Some(signals) = event.get("Signals").and_then(Value::as_array) else {
		text.push_str(" Signal counts unavailable.");
		return text;
	};
	if signals.is_empty() {
		text.push_str(" No signal counts reported.");
		return text;
	}
	if !include_mining_locations
		&& signals.iter().all(|signal| {
			signal.get("Type").and_then(Value::as_str) == Some("$PlanetaryMiningLocation_Name;")
		}) {
		return String::new();
	}
	let mut counts: [SignalCount; 5] = std::array::from_fn(|_| SignalCount::default());
	for signal in signals {
		// Ring DSS observations identify individual commodity hotspot categories.
		// Keep unknown identifiers in the conservative aggregate below.
		if event.get("event").and_then(Value::as_str) == Some("SAASignalsFound")
			&& is_ring(event)
			&& let Some(name) = hotspot_name(signal.get("Type").and_then(Value::as_str))
		{
			match signal.get("Count").and_then(Value::as_u64) {
				Some(count) => write!(text, " {name} hotspots: {count}.")
					.expect("writing to a String cannot fail"),
				None => write!(text, " {name} hotspots: count unavailable.")
					.expect("writing to a String cannot fail"),
			}
			continue;
		}
		if !include_mining_locations
			&& signal.get("Type").and_then(Value::as_str) == Some("$PlanetaryMiningLocation_Name;")
		{
			continue;
		}
		let category = match signal.get("Type").and_then(Value::as_str) {
			Some("$SAA_SignalType_Biological;") => 0,
			Some("$SAA_SignalType_Geological;") => 1,
			Some("$PlanetaryMiningLocation_Name;") => 2,
			Some("$SAA_SignalType_Human;") => 3,
			_ => 4,
		};
		counts[category].observe(signal.get("Count").and_then(Value::as_u64));
	}
	for (description, count) in [
		"Biological signals",
		"Geological signals",
		"Planetary mining locations",
		"Human signals",
		"Other reported signals",
	]
	.into_iter()
	.zip(counts)
	{
		if !count.reported {
			continue;
		}
		match count.value {
			Some(value) => {
				write!(text, " {description}: {value}.").expect("writing to a String cannot fail");
			}
			None => write!(text, " {description}: count unavailable.")
				.expect("writing to a String cannot fail"),
		}
	}
	text
}

fn hotspot_name(kind: Option<&str>) -> Option<&'static str> {
	Some(match kind? {
		"Alexandrite" => "Alexandrite",
		"Benitoite" => "Benitoite",
		"Bromellite" => "Bromellite",
		"Grandidierite" => "Grandidierite",
		"LowTemperatureDiamond" => "Low temperature diamond",
		"Monazite" => "Monazite",
		"Musgravite" => "Musgravite",
		"Opal" => "Void opal",
		"Painite" => "Painite",
		"Platinum" => "Platinum",
		"Rhodplumsite" => "Rhodplumsite",
		"Serendibite" => "Serendibite",
		"Tritium" => "Tritium",
		_ => return None,
	})
}

fn field(event: &Value, key: &str) -> Option<String> {
	let source = event.get(key)?.as_str()?;
	let mut output = String::new();
	let mut pending_space = false;
	let mut count = 0;
	for c in source.chars() {
		// Keep private labels as text; remove control/format characters including
		// bidirectional overrides and invisible separators, and flatten whitespace.
		if c.is_whitespace() || c.is_control() {
			pending_space = !output.is_empty();
			continue;
		}
		if matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
		{
			continue;
		}
		if pending_space {
			if count == 100 {
				break;
			}
			output.push(' ');
			count += 1;
			pending_space = false;
		}
		if count == 100 {
			break;
		}
		output.push(c);
		count += 1;
	}
	let trimmed = output.trim_end();
	if trimmed.is_empty() {
		None
	} else {
		Some(trimmed.to_owned())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn text(event: &Value) -> String {
		narrate(event).unwrap().text
	}

	fn with_load_size(event: &Value, load_tonnes: u64) -> Option<Narration> {
		let options = NarrationOptions {
			load_tonnes: NonZeroU64::new(load_tonnes),
			..Default::default()
		};
		narrate_with(event, &options)
	}

	#[test]
	fn depot_loads_use_full_requirements_and_round_up() {
		let event = json!({"event":"ColonisationConstructionDepot", "ResourcesRequired":[
			{"Name":"steel", "RequiredAmount":3000, "ProvidedAmount":500},
			{"Name":"ceramic", "RequiredAmount":100, "ProvidedAmount":200}
		], "Contributions":[{"Amount":500}]});
		assert_eq!(
			with_load_size(&event, 1265).unwrap().text,
			"Construction depot update. 2500 tonnes remaining. 2 loads remaining at 1265 tonnes per load, rounded up."
		);
		assert!(
			with_load_size(&event, 1250)
				.unwrap()
				.text
				.contains("2 loads remaining")
		);
		assert!(
			with_load_size(&event, 2501)
				.unwrap()
				.text
				.contains("1 load remaining")
		);
		assert!(
			with_load_size(&event, 0)
				.unwrap()
				.text
				.contains("Load count unavailable")
		);
	}

	#[test]
	fn invalid_depot_requirements_do_not_produce_partial_totals() {
		for rows in [
			json!([]),
			json!(null),
			json!([{"Name":"steel", "RequiredAmount":2000}]),
			json!([{"Name":"steel", "RequiredAmount":-1, "ProvidedAmount":0}]),
			json!([{"Name":"steel", "RequiredAmount":2000, "ProvidedAmount":0},
				{"Name":"STEEL", "RequiredAmount":2000, "ProvidedAmount":0}]),
			json!([{"Name":"a", "RequiredAmount":u64::MAX, "ProvidedAmount":0},
				{"Name":"b", "RequiredAmount":1, "ProvidedAmount":0}]),
		] {
			let event = json!({"event":"ColonisationConstructionDepot", "ResourcesRequired":rows});
			assert!(
				with_load_size(&event, 1265)
					.unwrap()
					.text
					.contains("load count unavailable")
			);
		}
		assert_eq!(
			text(&json!({"event":"ColonisationConstructionDepot", "ConstructionComplete":true})),
			"Construction complete. 0 loads remaining."
		);
		assert_eq!(
			text(&json!({"event":"ColonisationConstructionDepot", "ConstructionFailed":true})),
			"Construction depot reports construction failed."
		);
		let zero = json!({"event":"ColonisationConstructionDepot", "ResourcesRequired":[
			{"Name":"steel", "RequiredAmount":100, "ProvidedAmount":100}]});
		assert!(
			with_load_size(&zero, 1265)
				.unwrap()
				.text
				.contains("0 loads remaining")
		);
	}

	#[test]
	fn earned_vouchers_and_incurred_penalties_are_distinct() {
		let earned = text(&json!({"event":"Bounty", "TotalReward":1234}));
		assert_eq!(earned, "Bounty voucher awarded: 1234 credits.");
		assert!(!earned.contains("balance") && !earned.contains("cash"));
		let incurred = text(&json!({"event":"CommitCrime", "Bounty":200, "Fine":100}));
		assert_eq!(
			incurred,
			"Crime recorded. Bounty incurred: 200 credits. Fine incurred: 100 credits."
		);
		assert!(!incurred.contains("awarded") && !incurred.contains("total"));
	}

	#[test]
	fn skimmer_and_checked_reward_sum_are_supported_without_double_counting() {
		assert_eq!(
			text(&json!({"event":"Bounty", "Target":"Skimmer", "Reward":1000})),
			"Bounty voucher awarded: 1000 credits."
		);
		assert_eq!(
			text(&json!({"event":"Bounty", "Rewards":[{"Reward":12}, {"Reward":30}]})),
			"Bounty voucher awarded: 42 credits."
		);
		assert_eq!(
			text(
				&json!({"event":"Bounty", "TotalReward":42, "Reward":42, "Rewards":[{"Reward":42}]})
			),
			"Bounty voucher awarded: 42 credits."
		);
	}

	#[test]
	fn missing_malformed_or_overflowing_amounts_never_become_false_zero() {
		for event in [
			json!({"event":"Bounty"}),
			json!({"event":"Bounty", "TotalReward":-1}),
			json!({"event":"Bounty", "TotalReward":"100"}),
			json!({"event":"Bounty", "TotalReward":1.5}),
			json!({"event":"Bounty", "TotalReward":null, "Reward":5}),
			json!({"event":"Bounty", "Rewards":[]}),
			json!({"event":"Bounty", "Rewards":[{"Reward":10}, {}]}),
			json!({"event":"Bounty", "Rewards":[{"Reward":u64::MAX}, {"Reward":1}]}),
		] {
			assert_eq!(text(&event), "Bounty voucher awarded; amount unavailable.");
		}
		assert_eq!(
			text(&json!({"event":"Bounty", "TotalReward":0})),
			"Bounty voucher awarded: 0 credits."
		);
		assert_eq!(
			text(&json!({"event":"CommitCrime", "Fine":-1})),
			"Crime recorded. Fine incurred; amount unavailable."
		);
		assert_eq!(
			text(&json!({"event":"CommitCrime"})),
			"Crime recorded. Penalty amount unavailable."
		);
	}

	#[test]
	fn payoff_announces_a_single_fine_and_highest_tier() {
		assert_eq!(
			text(&json!({
				"event": "CrimeBountyPayoff", "WasGlobalPayoff": 0, "MaxTierPaidOff": 1,
				"Jurisdictions": [
					{"Type": "Faction", "Name": "Example Faction", "FactionID": 123,
					 "CrimeTier": 1, "Bounty": 0, "Fine": 22176}
				]
			})),
			"Fines paid: 22,176 credits. Tier 1."
		);
	}

	#[test]
	fn payoff_sums_each_kind_across_jurisdictions() {
		assert_eq!(
			text(&json!({
				"event": "CrimeBountyPayoff", "WasGlobalPayoff": 0, "MaxTierPaidOff": 3,
				"Jurisdictions": [
					{"CrimeTier": 3, "Bounty": 3200, "Fine": 400},
					{"CrimeTier": 1, "Bounty": 100, "Fine": 800}
				]
			})),
			"Fines paid: 1,200 credits. Bounties paid: 3,300 credits. Tier 3."
		);
	}

	#[test]
	fn global_payoff_is_identified() {
		assert_eq!(
			text(&json!({
				"event": "CrimeBountyPayoff", "WasGlobalPayoff": 1, "MaxTierPaidOff": 2,
				"Jurisdictions": [{"Bounty": 1_000_000, "Fine": 0}]
			})),
			"Global payoff. Bounties paid: 1,000,000 credits. Tier 2."
		);
	}

	#[test]
	fn invalid_payoff_jurisdictions_receive_only_a_confirmation() {
		assert_eq!(
			text(&json!({"event": "CrimeBountyPayoff", "MaxTierPaidOff": 1})),
			"Crime payoff recorded."
		);
		for jurisdictions in [
			json!({}),
			json!([]),
			json!([{"Bounty": 0, "Fine": 0}]),
			json!([{"Bounty": 20, "Fine": 10}, null]),
			json!([{"Bounty": 20, "Fine": 10}, {"Bounty": "1", "Fine": 1}]),
			json!([{"Bounty": 20, "Fine": 10}, {"Bounty": 1, "Fine": -1}]),
			json!([{"Bounty": 20, "Fine": 10}, {"Bounty": 1}]),
			json!([{"Bounty": 20, "Fine": 10}, {"Fine": 1}]),
			json!([{"Bounty": u64::MAX, "Fine": 10}, {"Bounty": 1, "Fine": 0}]),
			json!([{"Bounty": 20, "Fine": u64::MAX}, {"Bounty": 0, "Fine": 1}]),
		] {
			assert_eq!(
				text(&json!({
					"event": "CrimeBountyPayoff", "WasGlobalPayoff": 1, "MaxTierPaidOff": 3,
					"Jurisdictions": jurisdictions
				})),
				"Crime payoff recorded.",
				"{jurisdictions}"
			);
		}
	}

	#[test]
	fn payoff_uses_only_valid_reported_metadata() {
		let mut event = json!({
			"event": "CrimeBountyPayoff", "Jurisdictions": [{"Bounty": 0, "Fine": 10}]
		});
		assert_eq!(text(&event), "Fines paid: 10 credits.");
		event["MaxTierPaidOff"] = json!(-1);
		assert_eq!(text(&event), "Crime payoff recorded.");
		event["MaxTierPaidOff"] = json!(1);
		event["WasGlobalPayoff"] = json!(2);
		assert_eq!(text(&event), "Crime payoff recorded.");
	}

	#[test]
	fn landing_docking_and_arrival_do_not_assert_footfall_or_planned_travel() {
		assert_eq!(
			text(&json!({"event":"Touchdown", "Body":"Example 2", "PlayerControlled":false})),
			"Ship surface landing recorded on Example 2."
		);
		assert_eq!(
			text(&json!({"event":"Touchdown", "OnPlanet":false})),
			"Touchdown recorded."
		);
		assert_eq!(
			text(&json!({"event":"Docked", "StationName":"Example Station"})),
			"Docking confirmed at Example Station."
		);
		assert_eq!(text(&json!({"event":"Docked"})), "Docking confirmed.");
		assert_eq!(
			text(&json!({"event":"FSDJump", "StarSystem":"Example"})),
			"Arrival confirmed in Example."
		);
		assert_eq!(
			text(&json!({"event":"StartJump", "StarSystem":"Example"})),
			"Journal event StartJump received."
		);
	}

	#[test]
	fn embarking_and_disembarking_distinguish_supported_vehicle_and_location_facts() {
		assert_eq!(
			text(&json!({"event":"Disembark","SRV":false,"Taxi":false,
            "Multicrew":false,"OnPlanet":true,"Body":"Example 2"})),
			"Disembarked from the ship. Now on foot on Example 2."
		);
		assert_eq!(
			text(&json!({"event":"Embark","SRV":true,"OnPlanet":true,"Body":"Example 2"})),
			"Boarded the SRV on Example 2."
		);
		assert_eq!(
			text(&json!({"event":"Disembark","SRV":true})),
			"Disembarked from the SRV. Now on foot."
		);
		assert_eq!(
			text(&json!({"event":"Disembark","Taxi":true,"OnStation":true,
            "StationName":" Example\nStation "})),
			"Disembarked from a taxi. Now on foot at Example Station."
		);
		assert_eq!(
			text(&json!({"event":"Embark","SRV":false,"Multicrew":true})),
			"Boarded another player's ship."
		);
		assert_eq!(
			text(&json!({"event":"Disembark","Body":"Example 2"})),
			"Disembarked. Now on foot. Body: Example 2."
		);
		assert_eq!(
			text(&json!({"event":"Embark","SRV":"false"})),
			"Boarding recorded."
		);
		assert_eq!(
			text(&json!({"event":"Disembark","SRV":true,"Taxi":true})),
			"Disembarked. Now on foot."
		);
	}

	#[test]
	fn srv_launch_and_docking_do_not_invent_on_foot_or_site_claims() {
		assert_eq!(
			text(&json!({"event":"LaunchSRV","PlayerControlled":true})),
			"SRV deployed from the ship."
		);
		assert_eq!(
			text(&json!({"event":"DockSRV"})),
			"SRV docked with the ship."
		);
		let output = text(&json!({"event":"LaunchSRV","PlayerControlled":false,
            "Poi":"salvage impact site","Suit":"Maverick","ThreatLevel":5}));
		for unsupported in [
			"on foot", "salvage", "impact", "Maverick", "danger", "Human",
		] {
			assert!(!output.contains(unsupported));
		}
	}

	#[test]
	fn human_signal_aggregate_does_not_identify_sites_or_contents() {
		for kind in ["FSSBodySignals", "SAASignalsFound"] {
			let summary = text(&json!({"event":kind,"BodyName":"Example 2","Signals":[
                {"Type":"$SAA_SignalType_Human;","Count":1}
            ],"Poi":"salvage impact site","Contents":"cargo"}));
			assert_eq!(summary, "Example 2. Human signals: 1.");
			for unsupported in ["salvage", "impact", "cargo", "danger"] {
				assert!(!summary.contains(unsupported));
			}
		}
		assert_eq!(
			text(&json!({"event":"SAASignalsFound","Signals":[
				{"Type":"$SAA_SignalType_Human;","Count":-1}
			]})),
			"Body signals. Human signals: count unavailable."
		);
	}

	#[test]
	fn material_counts_are_collection_deltas_and_organic_stages_are_literal() {
		assert_eq!(
			text(&json!({"event":"MaterialCollected", "Count":3, "Name":"polonium"})),
			"Material collection recorded: 3 units of polonium collected."
		);
		assert_eq!(
			text(&json!({"event":"MaterialCollected", "Count":-3})),
			"Material collection recorded; quantity unavailable."
		);
		assert_eq!(
			text(
				&json!({"event":"MaterialTrade", "Paid":{"Quantity":1}, "Received":{"Quantity":6}})
			),
			"Material trade recorded."
		);
		for (stage, expected) in [
			("Log", "Organic scan logged."),
			("Sample", "Organic sample recorded."),
			("Analyse", "Organic analysis recorded."),
			("Unknown", "Organic scan recorded."),
		] {
			assert_eq!(
				text(&json!({"event":"ScanOrganic", "ScanType":stage})),
				expected
			);
		}
		assert_eq!(
			text(&json!({"event":"SAAScanComplete", "BodyName":"Example 2"})),
			"Detailed surface scan complete for Example 2."
		);
		assert_eq!(
			text(&json!({"event":"FSSAllBodiesFound"})),
			"Full spectrum scan reports all bodies found in this system."
		);
	}

	#[test]
	fn scan_describes_observed_type_and_landability_without_footfall_claims() {
		let summary = text(
			&json!({"event":"Scan", "BodyName":"Example 4", "PlanetClass":"Rocky body", "Landable":true, "WasFootfalled":false}),
		);
		assert_eq!(summary, "Scanned Example 4. Rocky. Landable.");
		assert!(!summary.contains("footfall"));
		assert_eq!(
			text(&json!({"event":"Scan", "BodyName":"Example 5", "Landable":false})),
			"Scanned Example 5. Not landable."
		);
		assert_eq!(
			text(&json!({"event":"Scan", "StarType":"G"})),
			"Scanned. Type G."
		);
		assert_eq!(
			text(&json!({"event":"Scan", "Landable":"false"})),
			"Scanned."
		);
	}

	#[test]
	fn scan_labels_shorten_only_a_matching_system_prefix() {
		for (body, system, expected) in [
			(
				"Col 285 Sector MT-M b22-1 1",
				Some("Col 285 Sector MT-M b22-1"),
				"Body 1",
			),
			("Example AB 12 a", Some("Example"), "Body AB 12 a"),
			("Earth", Some("Sol"), "Earth"),
			("Example", Some("Example"), "Example"),
			("Example 1", Some("Exam"), "Example 1"),
			("Example 1", Some("Other"), "Example 1"),
			("Example 1", None, "Example 1"),
		] {
			let event = json!({"event":"Scan", "BodyName":body, "StarSystem":system});
			assert_eq!(scan_body_label(&event).as_deref(), Some(expected));
			assert!(text(&event).starts_with(&format!("Scanned {expected}.")));
		}
		assert_eq!(
			text(
				&json!({"event":"Scan", "BodyName":"Example B", "StarSystem":"Example", "StarType":"M"})
			),
			"Scanned Star B. Type M."
		);
		assert_eq!(
			text(
				&json!({"event":"Scan", "BodyName":"Example AB 3 A Ring", "StarSystem":"Example"})
			),
			"Scanned AB 3 A Ring."
		);
	}

	#[test]
	fn shortened_labels_use_observed_body_types_and_default_to_body() {
		for (details, expected) in [
			(json!({"StarType":"M"}), "Star B"),
			(json!({"StarType":"H"}), "Black hole B"),
			(json!({"StarType":"SupermassiveBlackHole"}), "Black hole B"),
			(json!({"StarType":"N"}), "Neutron star B"),
			(json!({"BodyType":"Star"}), "Star B"),
			(json!({"BodyType":"Planet"}), "Planet B"),
			(json!({"PlanetClass":"Rocky body"}), "Body B"),
			(json!({"BodyType":"Stellar phenomenon"}), "Body B"),
			(json!({}), "Body B"),
		] {
			let mut event = json!({"event":"Scan", "BodyName":"Example B", "StarSystem":"Example"});
			event
				.as_object_mut()
				.unwrap()
				.extend(details.as_object().unwrap().clone());
			assert_eq!(scan_body_label(&event).as_deref(), Some(expected));
			assert!(text(&event).starts_with(&format!("Scanned {expected}.")));
		}
	}

	#[test]
	fn shortened_scan_labels_are_spoken_as_identifiers() {
		for kind in [
			"Scan",
			"FSSBodySignals",
			"SAASignalsFound",
			"SAAScanComplete",
		] {
			let event = json!({"event":kind, "BodyName":"Col 285 Sector MT-M b22-1 12",
				"StarSystem":"Col 285 Sector MT-M b22-1",
				"Signals":[{"Type":"$SAA_SignalType_Biological;", "Count":12}]});
			let narration = narrate(&event).unwrap();
			assert!(narration.text.contains("Body 12."));
			let speech = speech_text(&event, &narration);
			assert!(speech.contains("Body one two."));
			assert!(!speech.contains("Col"));
			if kind.ends_with("Signals") || kind == "SAASignalsFound" {
				assert!(speech.contains("Biological signals: 12."));
			}
		}
	}

	#[test]
	fn speech_quotes_identifier_letters_without_changing_the_display() {
		let event = json!({"event":"Scan", "BodyName":"Example A 3", "StarSystem":"Example", "StarType":"L"});
		let narration = narrate(&event).unwrap();
		assert_eq!(narration.text, "Scanned Star A 3. Type L.");
		assert_eq!(
			speech_text(&event, &narration),
			"Scanned Star \"A\" three. Type L."
		);
		assert_eq!(
			spoken_label("Body A Belt Cluster 2"),
			"Body \"A\" Belt Cluster two"
		);
		assert_eq!(spoken_label("Achenar AB 3 a"), "Achenar AB three \"a\"");
	}

	#[test]
	fn routine_mining_counts_are_silent_and_material_focus_restores_them() {
		let mut event = json!({"event":"FSSBodySignals", "BodyName":"Example A 2", "StarSystem":"Example", "Signals":[{"Type":"$PlanetaryMiningLocation_Name;","Count":13}]});
		assert!(narrate(&event).is_none());
		assert_eq!(
			narrate_with(
				&event,
				&NarrationOptions {
					mining_locations: true,
					..Default::default()
				}
			)
			.unwrap()
			.text,
			"Body A 2. Planetary mining locations: 13."
		);
		event["Signals"]
			.as_array_mut()
			.unwrap()
			.push(json!({"Type":"$SAA_SignalType_Biological;","Count":6}));
		assert_eq!(
			narrate(&event).unwrap().text,
			"Body A 2. Biological signals: 6."
		);
	}

	#[test]
	fn ring_scans_omit_landability_and_hotspots_keep_names_and_counts() {
		let scan = text(&json!({"event":"Scan", "BodyName":"HIP 76875 AB 3 A Ring"}));
		assert_eq!(scan, "Scanned HIP 76875 AB 3 A Ring.");
		assert_eq!(
			text(&json!({"event":"Scan", "BodyType":"Ring", "Landable":false})),
			"Scanned. Body type: Ring."
		);
		assert_eq!(
			text(
				&json!({"event":"SAASignalsFound", "BodyName":"HIP 76875 AB 3 A Ring", "Signals":[
					{"Type":"Benitoite", "Count":2}, {"Type":"Musgravite", "Count":4},
					{"Type":"Monazite", "Count":1}, {"Type":"Future", "Count":3}
				]})
			),
			"HIP 76875 AB 3 A Ring. Benitoite hotspots: 2. Musgravite hotspots: 4. Monazite hotspots: 1. Other reported signals: 3."
		);
		assert_eq!(
			text(
				&json!({"event":"SAASignalsFound", "BodyName":"Example A Ring", "Signals":[
					{"Type":"Opal", "Count":-1}
				]})
			),
			"Example A Ring. Void opal hotspots: count unavailable."
		);
	}

	#[test]
	fn speech_spells_identifiers_without_changing_display_or_quantities() {
		let event = json!({"event":"SAASignalsFound", "BodyName":"HIP 76875 AB 3 A Ring", "Signals":[
			{"Type":"Musgravite", "Count":12}
		]});
		let narration = narrate(&event).unwrap();
		assert!(narration.text.contains("HIP 76875 AB 3 A Ring"));
		assert_eq!(
			speech_text(&event, &narration),
			"HIP seven six eight seven five AB three \"A\" Ring. Musgravite hotspots: 12."
		);
		assert_eq!(
			spoken_label("Sector c01-17"),
			"Sector \"c\" zero one - one seven"
		);
		let bounty = json!({"event":"Bounty", "TotalReward":12345});
		assert_eq!(
			speech_text(&bounty, &narrate(&bounty).unwrap()),
			"Bounty voucher awarded: 12345 credits."
		);
	}

	#[test]
	fn fss_and_surface_signal_reports_do_not_require_or_invent_biology() {
		for kind in ["FSSBodySignals", "SAASignalsFound"] {
			let summary = text(&json!({"event":kind,"BodyName":"Example 4","Signals":[
				{"Type":"$PlanetaryMiningLocation_Name;","Type_Localised":"PlanetaryMiningLocation","Count":17},
				{"Type":"$SAA_SignalType_Geological;","Count":2}
			]}));
			assert_eq!(summary, "Example 4. Geological signals: 2.");
			assert!(!summary.contains("Biological"));
		}
		assert_eq!(
			text(
				&json!({"event":"FSSBodySignals","Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]})
			),
			"Body signals. Biological signals: 3."
		);
		assert_eq!(
			text(
				&json!({"event":"FSSBodySignals","Signals":[{"Type":"$FutureSignal;","Type_Localised":"Biological","Count":8}]})
			),
			"Body signals. Other reported signals: 8."
		);
	}

	#[test]
	fn missing_malformed_duplicate_signal_counts_stay_unavailable() {
		assert_eq!(
			text(&json!({"event":"FSSBodySignals"})),
			"Body signals. Signal counts unavailable."
		);
		assert_eq!(
			text(&json!({"event":"FSSBodySignals","Signals":[]})),
			"Body signals. No signal counts reported."
		);
		for count in [json!(-1), json!("4"), json!(1.5), Value::Null] {
			assert_eq!(
				text(
					&json!({"event":"FSSBodySignals","Signals":[{"Type":"$SAA_SignalType_Biological;","Count":count}]})
				),
				"Body signals. Biological signals: count unavailable."
			);
		}
		assert_eq!(
			text(&json!({"event":"FSSBodySignals","Signals":[
				{"Type":"$SAA_SignalType_Biological;","Count":u64::MAX},
				{"Type":"$SAA_SignalType_Biological;","Count":1}
			]})),
			"Body signals. Biological signals: count unavailable."
		);
		assert_eq!(
			text(
				&json!({"event":"FSSBodySignals","Signals":[{"Type":"$SAA_SignalType_Biological;","Count":0}]})
			),
			"Body signals. Biological signals: 0."
		);
	}

	#[test]
	fn discovery_scan_counts_system_bodies_without_claiming_complete_identification() {
		assert_eq!(
			text(&json!({"event":"FSSDiscoveryScan","BodyCount":35,"Progress":0.2})),
			"Discovery scan recorded. Reported bodies in system: 35."
		);
		assert_eq!(
			text(&json!({"event":"FSSDiscoveryScan"})),
			"Discovery scan recorded; body count unavailable."
		);
		assert_eq!(
			text(&json!({"event":"FSSDiscoveryScan","BodyCount":-1})),
			"Discovery scan recorded; body count unavailable."
		);
	}

	#[test]
	fn text_fragments_are_bounded_and_control_characters_removed() {
		assert_eq!(
			text(
				&json!({"event":"Docked", "StationName":"  Alpha\n\tBeta\u{0000}\u{202e}Gamma  "})
			),
			"Docking confirmed at Alpha Beta Gamma."
		);
		let name = "界".repeat(500);
		let output = text(&json!({"event":"Docked", "StationName":name}));
		assert_eq!(output.matches('界').count(), 100);
		assert!(!output.chars().any(char::is_control));
		let almost_full = format!("{} next", "a".repeat(99));
		assert_eq!(
			text(&json!({"event":"Docked", "StationName":almost_full})),
			format!("Docking confirmed at {}.", "a".repeat(99))
		);
	}

	#[test]
	fn unknown_kind_exposes_no_chat_friends_or_arbitrary_payload() {
		assert_eq!(
			text(
				&json!({"event":"FutureEvent_42", "Message":"private chat", "Name":"private friend"})
			),
			"Journal event FutureEvent_42 received."
		);
		assert_eq!(
			text(&json!({"event":"ReceiveText", "Message":"private chat"})),
			"Journal event ReceiveText received."
		);
		for kind in ["", "Bad Kind", "bad\nkind", "èvent", &"a".repeat(65)] {
			assert!(narrate(&json!({"event":kind})).is_none());
		}
		assert!(narrate(&json!({})).is_none());
		assert!(narrate(&json!({"event":1})).is_none());
	}
}

#[cfg(test)]
mod gas_giant_speech_tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn speaks_sudarsky_classes_as_numbers() {
		for (roman, number) in [
			("I", "1"),
			("II", "2"),
			("III", "3"),
			("IV", "4"),
			("V", "5"),
		] {
			let event = json!({"event": "Scan", "PlanetClass": format!("Sudarsky class {roman} gas giant")});
			let narration = narrate(&event).unwrap();
			assert!(
				speech_text(&event, &narration)
					.contains(&format!("Sudarsky Class {number} gas giant"))
			);
		}
	}
}
