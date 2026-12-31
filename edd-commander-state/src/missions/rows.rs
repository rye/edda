//! One mission as the journal states it, and the rows that a read returns.
use crate::Source;
use crate::fields::{credits, decimal, label};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde::{Serialize, Serializer};
use serde_json::Value;

/// From this many seconds, 31 years, `Expires` can only be a Unix time.
const UNIX_TIME_FROM: i64 = 1_000_000_000;
/// A Unix time further than this from the list's own time is no expiry.
const MAX_FROM_LIST: TimeDelta = TimeDelta::days(366);
/// Systems of a sightseeing tour.
const MAX_SYSTEMS: usize = 64;

/// Where the last `Missions` that had the mission put it.
///
/// One that is listed as failed is an [`EndedMission`] instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListedAs {
	/// Under `Active`.
	Active,
	/// Under `Complete`. The mission is still open until an event ends it.
	Complete,
}

/// How a mission ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
	/// `MissionCompleted` says so.
	Completed,
	/// `MissionFailed` says so, or a list has it under `Failed`.
	Failed,
	/// `MissionAbandoned` says so.
	Abandoned,
	/// Past its deadline when a later list left it out, without an ending event. The time
	/// of the list decides.
	Expired,
	/// Left out of a later list otherwise, without an ending event. Its deadline had not
	/// passed or is not known.
	NotListed,
}

impl Outcome {
	/// The journal says it. The others follow from a list.
	pub(super) fn is_stated(self) -> bool {
		!matches!(self, Self::Expired | Self::NotListed)
	}
}

/// The goods that a mission is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Cargo {
	/// The game's symbol in lower case, without `$` and `_name;`, such as `beer`.
	pub commodity: String,
	/// The name for display, in the language of the game. `None` if the event has none.
	pub commodity_name: Option<String>,
	/// How many units the mission asks for. `None` if the event does not say.
	pub count: Option<u64>,
}

/// Whom or what a mission is directed at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Target {
	/// The target for display, in the language of the game, or the game's symbol if the
	/// event has no text. `None` if it names none.
	pub name: Option<String>,
	/// What the target is, in the same form as `name`. In JSON this is `type`.
	#[serde(rename = "type")]
	pub kind: Option<String>,
	/// The faction that the target belongs to. `None` if the event names none.
	pub faction: Option<String>,
	/// Kills that the mission asks for. The journal does not count them.
	pub kill_count: Option<u64>,
}

/// The passengers of a mission. A `None` means that the event did not state a usable
/// value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Passengers {
	/// How many there are.
	pub count: Option<u64>,
	/// The game's word for who they are, such as `Tourist`. In JSON this is `type`.
	#[serde(rename = "type")]
	pub kind: Option<String>,
	/// Whether they are VIPs.
	pub vips: Option<bool>,
	/// Whether they are wanted.
	pub wanted: Option<bool>,
}

/// Where a mission leads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Destination {
	/// The systems, by name. More than one for a sightseeing tour. Empty if the event
	/// names none.
	pub star_systems: Vec<String>,
	/// The station. `None` if the event names none.
	pub station_name: Option<String>,
	/// The settlement. `None` if the event names none.
	pub settlement_name: Option<String>,
}

/// A change of the destination, from `MissionRedirected`.
///
/// It usually means that the goal is met and the new destination is where to report. The
/// journal does not say so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Redirect {
	/// The old destination, as the event states it. The new one is
	/// [`Mission::destination`].
	pub from: Destination,
	/// The event with the change.
	pub source: Source,
}

/// The totals in the last `CargoDepot` of a mission. They include other members of the
/// wing.
///
/// All amounts are units of cargo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Progress {
	/// The game's symbol in lower case, as in [`Cargo::commodity`]. `None` if no
	/// `CargoDepot` of the mission named one.
	pub commodity: Option<String>,
	/// The name for display, in the language of the game. `None` if there is none.
	pub commodity_name: Option<String>,
	/// The game's word for what happened last, such as `Collect` or `Deliver`.
	pub update_type: Option<String>,
	/// Taken from the depot so far. `None` if the event does not say.
	pub items_collected: Option<u64>,
	/// Handed in so far.
	pub items_delivered: u64,
	/// To hand in altogether.
	pub items_total: u64,
	/// `items_total` minus `items_delivered`. `None` if more was delivered than the
	/// total.
	pub items_remaining: Option<u64>,
	/// The `CargoDepot` event.
	pub source: Source,
}

/// One mission, as far as the journal states it.
///
/// The details come from `MissionAccepted`. If `accepted` is `None`, the journal does not
/// have that event, and a detail that is `None` is not known. Otherwise the event did not
/// have the detail, or it is in `unreadable_fields`.
///
/// `passenger_mission`, `redirected`, `cargo_progress` and `listed_as` can come from other
/// events, and say themselves what `None` means.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Mission {
	/// The game's ID. It is not unique forever: the game can give an old ID to a new
	/// mission, at least if it never writes that one as accepted. Text in JSON.
	#[serde(serialize_with = "decimal")]
	pub mission_id: u64,
	/// The game's name for this kind of mission, without `_name` at the end, such as
	/// `Mission_Courier`.
	pub kind: Option<String>,
	/// The title for display, in the language of the game. `None` if no event had one.
	pub title: Option<String>,
	/// The `MissionAccepted` event. `None` if it was not captured, or if the game did not
	/// write one, as for some missions.
	///
	/// `MissionCompleted` repeats most of the details, so an [`EndedMission`] can have
	/// some without it.
	pub accepted: Option<Source>,
	/// The faction that gave the mission.
	pub faction: Option<String>,
	/// Whether a wing can share it.
	pub wing: Option<bool>,
	/// Whether it carries passengers. `None` if no event said so or denied it.
	pub passenger_mission: Option<bool>,
	/// The deadline, by the game's clock. `None` if it is not known.
	///
	/// It comes from `MissionAccepted`, or else from the time left in a `Missions` list.
	#[serde(serialize_with = "seconds")]
	pub expires_at: Option<DateTime<Utc>>,
	/// The credits that the mission offers. See [`EndedMission::reward_paid`] for what it
	/// paid.
	pub reward: Option<u64>,
	/// Credits that the mission asks for.
	pub donation: Option<u64>,
	/// The game's text for the effect on the influence of the faction, such as `++`.
	pub influence: Option<String>,
	/// The game's text for the effect on the reputation with the faction, such as `+`.
	pub reputation: Option<String>,
	/// Where it leads now, after any redirect.
	pub destination: Option<Destination>,
	/// The last change of the destination. `None` if none was captured.
	pub redirected: Option<Redirect>,
	/// The goods that it is about.
	pub cargo: Option<Cargo>,
	/// How much went through a mission depot. `None` if no `CargoDepot` was captured,
	/// which does not mean that nothing was delivered.
	pub cargo_progress: Option<Progress>,
	/// Whom or what it is directed at.
	pub target: Option<Target>,
	/// Whom it carries.
	pub passengers: Option<Passengers>,
	/// Where the last list that had it put it. `None` if no list had it yet.
	pub listed_as: Option<ListedAs>,
	/// The game's names of fields that had an unusable value in the event with the
	/// details. Those details are `None` or empty.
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

/// An open mission at a certain time. See [`Missions::open`](super::Missions::open).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OpenMission<'a> {
	/// What is known of it. In JSON its fields stand beside the others.
	#[serde(flatten)]
	pub mission: &'a Mission,
	/// Whether the deadline has passed. `None` when it is not known.
	pub expired: Option<bool>,
	/// Whether a record was missed after this mission was first seen, for example a
	/// redirect.
	///
	/// No list repeats such details, so this stays true until the mission ends.
	pub may_be_outdated: bool,
}

/// A mission that is no longer open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EndedMission {
	/// What was known of it. In JSON its fields stand beside the others.
	#[serde(flatten)]
	pub mission: Mission,
	/// How it ended.
	pub outcome: Outcome,
	/// The event that ended it, or the list that left it out.
	pub ended: Source,
	/// The credits received, as the ending event states them. `None` if it states no
	/// usable amount or there was no such event.
	pub reward_paid: Option<u64>,
	/// The credits given, as the ending event states them. `None` in the same cases.
	pub donated: Option<u64>,
	/// The fine in credits, as the ending event states it. `None` in the same cases.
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
