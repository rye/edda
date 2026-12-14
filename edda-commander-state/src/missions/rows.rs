//! One mission as the journal states it, and the rows that a read returns.
use crate::owned_ships::Source;
use crate::unsold_data::{credits, decimal, label};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde::{Serialize, Serializer};
use serde_json::Value;

/// From this many seconds, 31 years, `Expires` can only be a Unix time.
const UNIX_TIME_FROM: i64 = 1_000_000_000;
/// A Unix time further than this from the list's own time is no expiry.
const MAX_FROM_LIST: TimeDelta = TimeDelta::days(366);
/// Systems of a sightseeing tour.
const MAX_SYSTEMS: usize = 64;

/// Where the last `Missions` had the mission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListedAs {
	Active,
	Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
	Completed,
	Failed,
	Abandoned,
	/// Past its expiry when a later list left it out, without an ending event.
	Expired,
	/// Left out of a later list otherwise, without an ending event.
	NotListed,
}

impl Outcome {
	/// The journal says it. The others follow from a list.
	pub(super) fn is_stated(self) -> bool {
		!matches!(self, Self::Expired | Self::NotListed)
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Cargo {
	pub commodity: String,
	pub commodity_name: Option<String>,
	pub count: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Target {
	pub name: Option<String>,
	#[serde(rename = "type")]
	pub kind: Option<String>,
	pub faction: Option<String>,
	/// Kills that the mission asks for. The journal doesn't count them.
	pub kill_count: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Passengers {
	pub count: Option<u64>,
	#[serde(rename = "type")]
	pub kind: Option<String>,
	pub vips: Option<bool>,
	pub wanted: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Destination {
	/// More than one for a sightseeing tour.
	pub star_systems: Vec<String>,
	pub station_name: Option<String>,
	pub settlement_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Redirect {
	pub from: Destination,
	pub source: Source,
}

/// The totals in the last `CargoDepot`, which include other wing members.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Progress {
	pub commodity: Option<String>,
	pub commodity_name: Option<String>,
	pub update_type: Option<String>,
	pub items_collected: Option<u64>,
	pub items_delivered: u64,
	pub items_total: u64,
	pub items_remaining: Option<u64>,
	pub source: Source,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Mission {
	#[serde(serialize_with = "decimal")]
	pub mission_id: u64,
	/// The game's name for this kind of mission.
	pub kind: Option<String>,
	pub title: Option<String>,
	/// `None` means that the details below are unknown, not absent.
	pub accepted: Option<Source>,
	pub faction: Option<String>,
	pub wing: Option<bool>,
	pub passenger_mission: Option<bool>,
	#[serde(serialize_with = "seconds")]
	pub expires_at: Option<DateTime<Utc>>,
	pub reward: Option<u64>,
	/// Credits that the mission asks for.
	pub donation: Option<u64>,
	pub influence: Option<String>,
	pub reputation: Option<String>,
	pub destination: Option<Destination>,
	pub redirected: Option<Redirect>,
	pub cargo: Option<Cargo>,
	pub cargo_progress: Option<Progress>,
	pub target: Option<Target>,
	pub passengers: Option<Passengers>,
	pub listed_as: Option<ListedAs>,
	/// Fields of the event with the details that were there but unusable.
	pub unreadable_fields: Vec<&'static str>,
	/// The first record behind this row.
	#[serde(skip)]
	pub(super) since: u64,
}

impl Mission {
	pub(super) fn unknown(mission_id: u64, since: u64) -> Self {
		Self {
			mission_id,
			since,
			..Self::default()
		}
	}

	/// The details in `MissionAccepted`, most of which `MissionCompleted` has too.
	pub(super) fn stated(mission_id: u64, event: &Value, since: u64) -> Self {
		let mut fields = Fields {
			event,
			unreadable: Vec::new(),
		};
		let commodity = fields.text("Commodity");
		let commodity_name = fields.text("Commodity_Localised");
		let count = fields.number("Count");
		let target = Target {
			name: fields.shown("Target", "Target_Localised"),
			kind: fields.shown("TargetType", "TargetType_Localised"),
			faction: fields.text("TargetFaction"),
			kill_count: fields.number("KillCount"),
		};
		let passengers = Passengers {
			count: fields.number("PassengerCount"),
			kind: fields.text("PassengerType"),
			vips: fields.read("PassengerVIPs", Value::as_bool),
			wanted: fields.read("PassengerWanted", Value::as_bool),
		};
		let destination = Destination {
			star_systems: fields
				.read("DestinationSystem", star_systems)
				.unwrap_or_default(),
			station_name: fields.text("DestinationStation"),
			settlement_name: fields.text("DestinationSettlement"),
		};
		let mut mission = Self {
			faction: fields.text("Faction"),
			wing: fields.read("Wing", Value::as_bool),
			passenger_mission: passengers.count.map(|_| true),
			expires_at: fields.read("Expiry", parse_time),
			reward: fields.read("Reward", credits),
			// The game writes this one as a string.
			donation: fields.read("Donation", |value| {
				credits(value).or_else(|| value.as_str()?.parse().ok())
			}),
			influence: fields.text("Influence"),
			reputation: fields.text("Reputation"),
			destination: stated(destination),
			cargo: commodity.map(|name| Cargo {
				commodity: short_name(&name).to_ascii_lowercase(),
				commodity_name,
				count,
			}),
			target: stated(target),
			passengers: stated(passengers),
			..Self::unknown(mission_id, since)
		};
		mission.unreadable_fields = fields.unreadable;
		mission.name_from(event, "LocalisedName");
		mission
	}

	/// Fills in the names that are still unknown.
	pub(super) fn name_from(&mut self, event: &Value, title: &str) {
		if self.kind.is_none() {
			self.kind = label(event, "Name").map(|name| short_name(&name).to_owned());
		}
		if self.title.is_none() {
			self.title = label(event, title);
		}
	}

	/// `None` when either time is unknown.
	pub(super) fn expired(&self, now: Option<DateTime<Utc>>) -> Option<bool> {
		Some(self.expires_at? <= now?)
	}
}

/// `None` for a group of fields that the event leaves out altogether.
fn stated<T: Default + PartialEq>(group: T) -> Option<T> {
	(group != T::default()).then_some(group)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OpenMission<'a> {
	#[serde(flatten)]
	pub mission: &'a Mission,
	/// `None` when the expiry is unknown.
	pub expired: Option<bool>,
	/// A record was missed after this mission was first seen.
	pub may_be_outdated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EndedMission {
	#[serde(flatten)]
	pub mission: Mission,
	pub outcome: Outcome,
	pub ended: Source,
	pub reward_paid: Option<u64>,
	pub donated: Option<u64>,
	pub fine: Option<u64>,
}

impl EndedMission {
	pub(super) fn new(mission: Mission, outcome: Outcome, ended: Source) -> Self {
		Self {
			mission,
			outcome,
			ended,
			reward_paid: None,
			donated: None,
			fine: None,
		}
	}

	pub(super) fn is(&self, mission_id: u64) -> bool {
		self.mission.mission_id == mission_id
	}
}

/// Reads optional fields, and names those that are there but unusable.
struct Fields<'a> {
	event: &'a Value,
	unreadable: Vec<&'static str>,
}

impl Fields<'_> {
	fn read<T>(&mut self, key: &'static str, parse: impl Fn(&Value) -> Option<T>) -> Option<T> {
		let value = &self.event[key];
		if value.is_null() || value == "" {
			return None;
		}
		let parsed = parse(value);
		if parsed.is_none() {
			self.unreadable.push(key);
		}
		parsed
	}

	fn text(&mut self, key: &'static str) -> Option<String> {
		let event = self.event;
		self.read(key, |_| label(event, key))
	}

	/// The displayed text of a symbol such as `$MissionUtil_FactionTag_Pirate;`.
	fn shown(&mut self, key: &'static str, localized: &'static str) -> Option<String> {
		let symbol = self.text(key);
		self.text(localized).or(symbol)
	}

	fn number(&mut self, key: &'static str) -> Option<u64> {
		self.read(key, Value::as_u64)
	}
}

pub(super) fn parse_time(value: &Value) -> Option<DateTime<Utc>> {
	let text = value.as_str().filter(|text| text.len() <= 64)?;
	let time = DateTime::parse_from_rfc3339(text).ok()?;
	Some(time.with_timezone(&Utc))
}

/// `Expires` in a row of `Missions`. It is documented as the seconds left, but
/// the game has also written a Unix time. Zero is no evidence: the game writes
/// it for expired missions and for redirected ones that still have time.
pub(super) fn expiry(row: &Value, listed: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
	let expires = row["Expires"].as_i64().filter(|expires| *expires > 0)?;
	let listed = listed?;
	if expires >= UNIX_TIME_FROM {
		DateTime::from_timestamp(expires, 0).filter(|time| (*time - listed).abs() <= MAX_FROM_LIST)
	} else {
		listed.checked_add_signed(TimeDelta::try_seconds(expires)?)
	}
}

/// `$Beer_Name;` and `Beer` are the same symbol, as are `Mission_Courier_name`
/// and `Mission_Courier`.
pub(super) fn short_name(name: &str) -> &str {
	let name = name.trim_start_matches('$').trim_end_matches(';');
	name.len()
		.checked_sub("_name".len())
		.and_then(|at| name.split_at_checked(at))
		.filter(|(rest, end)| !rest.is_empty() && end.eq_ignore_ascii_case("_name"))
		.map_or(name, |(rest, _)| rest)
}

/// A tour names its systems in one string, with symbols between them.
fn star_systems(value: &Value) -> Option<Vec<String>> {
	let text = value.as_str()?;
	if text.len() > MAX_SYSTEMS * 64 || text.chars().any(char::is_control) {
		return None;
	}
	let mut systems = Vec::new();
	for (index, part) in text.split("$MISSIONUTIL_MULTIPLE_").enumerate() {
		// After the first system, each part starts with the rest of a symbol.
		let name = if index == 0 {
			part
		} else {
			part.split_once(';')?.1
		};
		if name.is_empty() || name.len() > 256 || systems.len() == MAX_SYSTEMS {
			return None;
		}
		systems.push(name.to_owned());
	}
	Some(systems)
}

#[expect(
	clippy::ref_option,
	reason = "serde passes serialize_with fields by reference"
)]
fn seconds<S: Serializer>(value: &Option<DateTime<Utc>>, serializer: S) -> Result<S::Ok, S::Error> {
	match value {
		Some(time) => serializer.serialize_str(&time.to_rfc3339_opts(SecondsFormat::Secs, true)),
		None => serializer.serialize_none(),
	}
}
