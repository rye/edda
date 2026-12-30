//! The exploration trips of one commander, and what the galaxy catalog knew on the way.
//!
//! An *expedition* is a trip that the commander plans in the dashboard: a list of stops,
//! and an aim, such as completing the public records of the systems there. The
//! server keeps the trips of a commander in the file [`EXPEDITIONS_FILE`], beside the
//! companion files, as [`Expeditions`]. This module is the format of that file, for the
//! server that writes it and the backup that copies it. The
//! [crate documentation](crate#files-that-the-server-keeps) says what the catalog is.
//!
//! # What is in the file, and what is not
//!
//! The file holds only what could not be found out again later: the plan, when the trip
//! was under way, and what checks of the public catalog showed about its systems. All of
//! it is private.
//!
//! It does not hold what the commander *did*, because that is in the journal. So nothing
//! here tells whether a stop was reached: that takes the journal too. To connect the two, a
//! part of a trip, a leg and a stop that was added later each remember how far the server
//! had received the journal when they began (`after_sequence`, which is
//! [`BatchReceipt::received_through`](crate::BatchReceipt::received_through) at that time).
//! The records after that number belong to them, until they end. The number alone does not
//! decide, because records can arrive late: a record whose own time is clearly before the
//! start does not belong.
//!
//! # How a trip is built up
//!
//! - An [`Expedition`] has one or more **parts**. A trip begins with one. Finishing the
//!   trip ends the part, and resuming the trip begins another. The time between two parts
//!   doesn't belong to the trip.
//! - It has **legs**, each with one [`Aim`]. Choosing an aim begins a new leg, even if it is
//!   the same one again. Legs don't depend on parts: a leg goes on when a trip is finished and
//!   resumed.
//! - It has **stops**, in the order in which they are to be visited. Each belongs to a
//!   leg. [`StopKind`] says when a stop is *done*. A stop that is neither done nor
//!   skipped still lies ahead until a later leg begins. A stop of an earlier leg that was
//!   never reached is *left out*.
//! - It has **evidence** about systems, by system address: see [`SystemEvidence`]. That
//!   covers the stops, former stops that the commander visited, and systems on routes plotted
//!   during the trip that were not in the catalog.
//!
//! At most one trip of a commander is under way at a time.
//!
//! # What the evidence is for
//!
//! It helps to answer the question "what did this trip add to the public catalog?". The
//! server asks the catalog about the systems of the trip when the trip begins, again while it
//! goes on, and for a week after it ends, because reports can be published late. Each answer
//! updates the evidence. If a body was missing at one check and is there at the next, a report
//! of it was added in between. It may be somebody else's report, or an old one. So the evidence
//! also keeps the times of the reports, to compare with what the journal says that the
//! commander scanned.
//!
//! If the catalog holds only a part of the galaxy, it proves nothing that something is
//! missing there. So the times `absent_at`, `no_total_at` and `lacking_at` are set only
//! by checks that are [complete](CatalogCheck::is_complete). If such a time is `None`,
//! nothing is proved: the thing may have been there from the start, or the check before
//! it was found may not have been complete.
//!
//! # Reading the file
//!
//! A missing file means that there are no trips. Limit the size before you parse, and
//! call [`Expeditions::valid`] afterwards, because deserializing checks only the shape:
//!
//! ```
//! use edd_journal_protocol::expeditions::{Aim, Expeditions, MAX_EXPEDITIONS_BYTES};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let file = br#"{"expeditions": [{
//!     "id": "synthetic-trip",
//!     "parts": [{"started_at": 1000, "after_sequence": 7}],
//!     "stops": [{
//!         "kind": "lead", "address": 42, "name": "Synthetic Reach",
//!         "position_ly": [1.5, 0.0, -2.0]
//!     }]
//! }]}"#;
//! assert!(file.len() <= MAX_EXPEDITIONS_BYTES);
//! let kept: Expeditions = serde_json::from_slice(file)?;
//! assert!(kept.valid());
//!
//! let trip = &kept.expeditions[0];
//! assert!(trip.is_active());
//! // The file names no leg, so the whole trip is a survey.
//! assert_eq!(trip.legs()[trip.leg()].aim, Aim::Survey);
//! # Ok(())
//! # }
//! ```
//!
//! # Changing the format
//!
//! The file has no version number. If it contains a field, an [`Aim`] or a [`StopKind`]
//! that a program does not know, the program refuses the whole file and leaves it as it is.
//! So a new field must be optional, and must be written only for the trips that use it. Then
//! an older program can still read every other file. Legs are an example: a trip that only
//! surveys the stops it began with, and has no planned time, is stored without any.
//!
//! # Times and debug output
//!
//! All times are in Unix seconds. When something was started, checked or added comes from the
//! clock of the server or its database. When a route was plotted, or a system or body was
//! reported, comes from the computer of a player.
//!
//! The `Debug` output of a trip and its stops leaves out names and places.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// The name of the file with the [`Expeditions`].
pub const EXPEDITIONS_FILE: &str = ".expeditions";
/// The largest [`EXPEDITIONS_FILE`]: 8 MiB. The oldest finished trips are dropped to
/// stay within this and [`MAX_EXPEDITIONS`].
pub const MAX_EXPEDITIONS_BYTES: usize = 8 * 1024 * 1024;
/// The most trips that are kept for a commander.
pub const MAX_EXPEDITIONS: usize = 32;
/// The most stops that may still lie ahead in one trip when stops are added.
///
/// Adding more is refused. [`Expeditions::valid`] does not check this, because only the
/// journal tells which stops are still ahead, and because taking back a skip can exceed it.
pub const MAX_EXPEDITION_STOPS: usize = 64;
/// The most stops that are kept for one trip, with those that were made or given up.
///
/// When new stops need room, the oldest that no longer lie ahead are removed, beginning
/// with those that were left out. Their leg still counts them, in
/// [`ExpeditionLeg::forgotten_stops`].
pub const MAX_EXPEDITION_KEPT_STOPS: usize = 192;
/// The most legs of one trip. At this number the aim can't be changed any more.
pub const MAX_EXPEDITION_LEGS: usize = 256;
/// The most parts of one trip. At this number it can't be resumed any more.
pub const MAX_EXPEDITION_PARTS: usize = 16;
/// The most systems that one trip keeps evidence about although they are no stops.
///
/// These are systems on the way that the catalog did not have, and former stops that
/// were visited and then removed to make room. Beyond this number no more are added.
pub const MAX_EXPEDITION_SYSTEMS: usize = 192;
/// The most bodies that are kept for one system. More only set
/// [`SystemEvidence::bodies_truncated`].
pub const MAX_EXPEDITION_BODIES: usize = 512;

/// The content of the file: all kept trips of one commander.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Expeditions {
	/// The trips, with the one that was started or resumed last at the end.
	pub expeditions: Vec<Expedition>,
}

/// One trip. The [module](self) explains how parts, legs, stops and evidence relate.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Expedition {
	/// Identifies the trip among those of the commander: 1 to 64 bytes.
	pub id: String,
	/// The times when the trip was under way, in order. There is at least one, and
	/// only the last can be without an end.
	pub parts: Vec<ExpeditionPart>,
	/// The legs in order. It is empty if the trip has always been a survey of the stops
	/// it began with, without a planned time. The method [`legs()`](Self::legs()) covers
	/// both cases.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub legs: Vec<ExpeditionLeg>,
	/// The stops, in the order in which they are to be visited. The list can be empty
	/// only if there are `legs`.
	pub stops: Vec<ExpeditionStop>,
	/// What the public catalog had about the systems of the trip, by system address.
	/// A stop that was never checked can be missing here.
	#[serde(default)]
	pub systems: BTreeMap<u64, SystemEvidence>,
}

/// A time during which a trip was under way, from its start or resumption on.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionPart {
	/// When it began.
	pub started_at: i64,
	/// The last journal record that the server had received by then. The part covers the
	/// records after it, except those that the game wrote more than a minute before
	/// `started_at`.
	pub after_sequence: u64,
	/// When it ended. `None` while the trip is under way.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub ended: Option<ExpeditionEnd>,
}

/// The end of a part of a trip.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionEnd {
	/// When the commander finished the trip.
	pub at: i64,
	/// The last journal record that the server had received by then. A later record still
	/// belongs to the part if the game wrote it no later than `at`.
	pub sequence: u64,
}

/// What the commander wants from a leg of a trip.
///
/// It is a label for the commander: it does not change when a stop counts as done, and the
/// server draws no conclusions from it. In the file it is a word in snake case, such as
/// `first_light`.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Aim {
	/// To complete the public records of systems.
	#[default]
	Survey,
	/// To earn as many credits as possible in the time.
	Payday,
	/// To go where nobody has been before.
	FirstLight,
	/// To see something worth seeing on the way to a destination.
	ScenicRoute,
	/// To wander about, without a plan.
	Free,
}

/// A stretch of a trip with one aim. It ends where the next one begins.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionLeg {
	/// What the commander wants from it.
	pub aim: Aim,
	/// When it began.
	pub started_at: i64,
	/// The last journal record that the server had received by then. Never lower than
	/// that of the leg before.
	pub after_sequence: u64,
	/// How many minutes the commander wanted to play. `None` if they did not say.
	/// [`is_playtime`] tells which values are allowed.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub minutes: Option<u16>,
	/// How many stops of this leg were removed to make room for newer ones. They still
	/// count as stops of the trip.
	#[serde(default, skip_serializing_if = "is_zero")]
	pub forgotten_stops: usize,
	/// How many of the `forgotten_stops` had been done.
	#[serde(default, skip_serializing_if = "is_zero")]
	pub forgotten_done: usize,
	/// How many of the `forgotten_stops` were never reached, as far as the journal can
	/// tell. Those that are in neither count were reached, but not done.
	#[serde(default, skip_serializing_if = "is_zero")]
	pub forgotten_left_out: usize,
}

/// Whether a leg can be planned for this many minutes: from 10 to 1440, a whole day.
#[must_use]
pub const fn is_playtime(minutes: u16) -> bool {
	10 <= minutes && minutes <= 1440
}

impl ExpeditionLeg {
	/// Creates a leg without a planned time, from which no stop has been removed.
	///
	/// `after_sequence` is the last journal record that the server has received when the
	/// leg begins.
	#[must_use]
	pub const fn new(aim: Aim, started_at: i64, after_sequence: u64) -> Self {
		Self {
			aim,
			started_at,
			after_sequence,
			minutes: None,
			forgotten_stops: 0,
			forgotten_done: 0,
			forgotten_left_out: 0,
		}
	}
}

/// Why a stop is in the plan, which also decides when it is done.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopKind {
	/// A system to survey. It is done when the commander has found all its bodies during
	/// the trip, even if that was before the stop was added.
	Lead,
	/// A place to refuel. It is done when the commander has been there during the trip,
	/// also if the trip began there. If it was added later, see
	/// [`StopAdded::after_sequence`].
	Fuel,
	/// The place where the trip ends. It is done when the commander arrives there. If the
	/// trip began there, they have to come back.
	Return,
	/// A place to pass through, with nothing to do there. It is done like
	/// [`Fuel`](Self::Fuel).
	Waypoint,
}

/// When a stop was added to a trip that was already under way.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StopAdded {
	/// When it was added.
	pub at: i64,
	/// The last journal record that the server had received by then. An earlier arrival
	/// in the system does not count as a visit to the stop, unless the commander was
	/// still there. For a [`Return`](StopKind::Return) it never counts.
	pub after_sequence: u64,
}

/// A place that the commander means to visit on a trip.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionStop {
	/// Why it is in the plan.
	pub kind: StopKind,
	/// The game's address of the system. `None` for a place that is just a point on the
	/// map, and then nothing can tell whether the commander got there.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub address: Option<u64>,
	/// The name of the system or place: 1 to 256 bytes without control characters.
	pub name: String,
	/// Where it is, as the game counts: x, y and z in light-years from Sol. Each is at
	/// most a million away from 0.
	pub position_ly: [f64; 3],
	/// What the plan said about it, for the commander to read: at most 512 bytes without
	/// control characters.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub note: Option<String>,
	/// Whether the commander chose to skip it. That can be undone.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub skipped: bool,
	/// The index of its leg in [`Expedition::legs`].
	#[serde(default, skip_serializing_if = "is_zero")]
	pub leg: usize,
	/// When it was added. `None` if the trip began with it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub added: Option<StopAdded>,
}

#[expect(
	clippy::trivially_copy_pass_by_ref,
	reason = "serde passes a reference"
)]
const fn is_zero(value: &usize) -> bool {
	*value == 0
}

/// What the public catalog had about a system, from the start of the trip on.
///
/// `baseline` and `latest` are the first and the newest check. What the checks between
/// them found out is only in the other fields. The [module](self) explains what the
/// times of absence mean.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SystemEvidence {
	/// When the commander last plotted a route to or through the system during the trip,
	/// like [`RouteBaseline::plotted_at`](crate::route_history::RouteBaseline::plotted_at).
	/// A route that begins there does not count.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub plotted_at: Option<i64>,
	/// What a plotted route showed about the time before the plot. `None` if no route was
	/// plotted there, or the system was not looked up for it. Once set, it stays, even if a
	/// later route could prove more.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub before_plot: Option<BeforePlot>,
	/// The first check of this trip. Once set, it is not replaced.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub baseline: Option<CatalogCheck>,
	/// The newest check. It is the same as `baseline` after the first.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub latest: Option<CatalogCheck>,
	/// The last complete check that did not find the system.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub absent_at: Option<i64>,
	/// Whether the system was known only from routes that led through it, at the check
	/// that first found it. False if no check has found it.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub found_route_only: bool,
	/// What [`CatalogedSystem::updated_at`] was at the check that first found the system:
	/// the time of the newest report then.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub first_report_at: Option<i64>,
	/// The last complete check that found no total number of bodies.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub no_total_at: Option<i64>,
	/// What [`CatalogedSystem::updated_at`] was at the check that first found a total
	/// number of bodies.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub total_report_at: Option<i64>,
	/// The stars, planets and moons that any check found, by the game's body ID.
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	pub bodies: BTreeMap<u64, BodyEvidence>,
	/// Whether the catalog had more bodies than are kept here.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub bodies_truncated: bool,
}

/// What the catalog had about a system before the commander plotted a route there.
///
/// It is the conclusion from the baseline of a captured route: see
/// [`route_history`](crate::route_history). If several routes led to the system when this
/// was set, it comes from one that proves that the catalog lacked it, or else from one that
/// proves anything.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BeforePlot {
	/// When that route was plotted.
	pub plotted_at: i64,
	/// The conclusion, as a word of at most 32 bytes:
	///
	/// - `not_in_catalog`: the catalog did not have the system.
	/// - `route_only`: it was known only from routes that led through it.
	/// - `survey_incomplete`: a player had reported from there, but the number of
	///   cataloged bodies was not the number that a player had counted, or that number
	///   was 0 or not known.
	/// - `count_matches`: the catalog had as many bodies as a player had counted.
	/// - `uncertain`: none of these is proved.
	pub class: String,
	/// Why the class is `uncertain`, as a word of at most 32 bytes. `None` for any
	/// other class.
	///
	/// - `catalog_incomplete`: the system was missing, but it is not proved that a dump of the
	///   whole galaxy had been loaded before the plot.
	/// - `may_have_come_from_plot`: the catalog had the system, perhaps only because this
	///   route was published.
	/// - `reported_since_plot`: a player reported from there after the plot, so the state
	///   before is not known.
	/// - `undated_facts`: the catalog had facts about the system without a time.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub uncertain_because: Option<String>,
}

/// One look at what the public catalog has about a system.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogCheck {
	/// When the catalog was read.
	pub at: i64,
	/// When a dump of the whole galaxy had been loaded into the catalog. `None` if it is
	/// not proved that one was.
	pub dump_loaded_at: Option<i64>,
	/// What it had. `None` if it did not have the system.
	pub known: Option<CatalogedSystem>,
}

impl CatalogCheck {
	/// Whether the catalog held the whole known galaxy at this check.
	///
	/// Only then does it mean something that the check did *not* find a thing.
	#[must_use]
	pub fn is_complete(&self) -> bool {
		self.dump_loaded_at.is_some_and(|loaded| loaded <= self.at)
	}
}

/// What the catalog had about a system, without its single bodies.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogedSystem {
	/// How the number of cataloged bodies compares with the number that was reported.
	/// The words are those of [`KnownSystem::state`](crate::route_history::KnownSystem::state).
	pub state: String,
	/// Whether the system was known only from routes that led through it. Nobody had
	/// reported from there.
	pub route_only: bool,
	/// When a player last reported from the system, by the time in the report. `None`
	/// if nothing in the catalog has such a time.
	pub updated_at: Option<i64>,
	/// How many stars, planets and moons the system has, according to a player's
	/// discovery scan. `None` if no scan was reported.
	pub reported_total: Option<i64>,
	/// How many stars, planets and moons the catalog had.
	pub cataloged: i64,
	/// How many of those had no class (such as "Icy body") or no complete scan.
	pub lacking_detail: i64,
}

/// When a star, planet or moon of a system appeared in the catalog, and in what detail.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BodyEvidence {
	/// The check just before the one that first found the body, if that check was complete.
	/// `None` if it was not, or if the first check found the body already.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub absent_at: Option<i64>,
	/// The last complete check that found it without a class or without a complete scan.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub lacking_at: Option<i64>,
	/// The time of the body's newest scan, as the report gives it. The first check that
	/// finds the body with a class and a complete scan sets it, and later ones don't change
	/// it. `None` if no check has.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub scanned_at: Option<i64>,
}

impl Expeditions {
	/// Whether the content keeps the rules of the file.
	///
	/// The rules are the limits in the documentation of the constants (apart from
	/// [`MAX_EXPEDITIONS_BYTES`] and [`MAX_EXPEDITION_STOPS`]) and of the fields. Also, IDs
	/// must be unique, and only one trip may be under way. It is safe to index
	/// [`Expedition::legs`] with [`ExpeditionStop::leg`] afterwards.
	#[must_use]
	pub fn valid(&self) -> bool {
		let mut ids = HashSet::new();
		let active = |own: &&Expedition| own.is_active();
		self.expeditions.len() <= MAX_EXPEDITIONS
			&& self.expeditions.iter().filter(active).count() <= 1
			&& self
				.expeditions
				.iter()
				.all(|own| ids.insert(&own.id) && own.valid())
	}
}

impl Expedition {
	/// Whether the trip is under way: its last part has no end.
	#[must_use]
	pub fn is_active(&self) -> bool {
		self.parts.last().is_some_and(|part| part.ended.is_none())
	}

	/// When the trip was last finished. `None` while it is under way.
	#[must_use]
	pub fn ended_at(&self) -> Option<i64> {
		self.parts.last()?.ended.map(|end| end.at)
	}

	/// The legs of the trip, in order. There is always at least one.
	///
	/// If the file stores none, this is a single [`Aim::Survey`] leg from the start of
	/// the trip on. Use this rather than the field with the same name.
	#[must_use]
	pub fn legs(&self) -> Vec<ExpeditionLeg> {
		if !self.legs.is_empty() {
			return self.legs.clone();
		}
		let start = self.parts.first();
		vec![ExpeditionLeg::new(
			Aim::Survey,
			start.map_or(0, |part| part.started_at),
			start.map_or(0, |part| part.after_sequence),
		)]
	}

	/// The index in [`legs()`](Self::legs()) of the last leg, which is the current one
	/// while the trip is under way.
	#[must_use]
	pub fn leg(&self) -> usize {
		self.legs.len().saturating_sub(1)
	}

	/// The addresses of the systems that there is evidence about although they are no
	/// stops. There can be at most [`MAX_EXPEDITION_SYSTEMS`].
	#[must_use]
	pub fn others(&self) -> Vec<u64> {
		let stops: HashSet<_> = self.stops.iter().filter_map(|stop| stop.address).collect();
		let others = self.systems.keys().copied();
		others.filter(|address| !stops.contains(address)).collect()
	}

	fn valid(&self) -> bool {
		let last = self.parts.len().saturating_sub(1);
		let in_order = |pair: &[ExpeditionLeg]| pair[0].after_sequence <= pair[1].after_sequence;
		(1..=64).contains(&self.id.len())
			&& (1..=MAX_EXPEDITION_PARTS).contains(&self.parts.len())
			&& self.parts[..last].iter().all(|part| part.ended.is_some())
			&& self.legs.len() <= MAX_EXPEDITION_LEGS
			&& self.legs.windows(2).all(in_order)
			&& self.legs.iter().all(|leg| leg.minutes.is_none_or(is_playtime))
			// Without legs it is a trip to its stops.
			&& (!self.stops.is_empty() || !self.legs.is_empty())
			&& self.stops.iter().all(|stop| stop.leg <= self.leg())
			&& self.stops.len() <= MAX_EXPEDITION_KEPT_STOPS
			&& self.others().len() <= MAX_EXPEDITION_SYSTEMS
			&& self.stops.iter().all(ExpeditionStop::valid)
			&& self.systems.values().all(SystemEvidence::valid)
	}
}

impl ExpeditionStop {
	/// Whether the name, the note and the position are within the limits that their
	/// fields describe.
	///
	/// Use it to check a stop before adding it to a trip. It does not check `leg`, which
	/// depends on the trip.
	#[must_use]
	pub fn valid(&self) -> bool {
		let text = |text: &str, most| text.len() <= most && !text.chars().any(char::is_control);
		!self.name.is_empty()
			&& text(&self.name, 256)
			&& self.note.as_ref().is_none_or(|note| text(note, 512))
			&& self
				.position_ly
				.iter()
				.all(|at| at.is_finite() && at.abs() <= 1e6)
	}
}

impl SystemEvidence {
	fn valid(&self) -> bool {
		self.bodies.len() <= MAX_EXPEDITION_BODIES
			&& [&self.baseline, &self.latest]
				.into_iter()
				.flatten()
				.filter_map(|check| check.known.as_ref())
				.all(|known| known.state.len() <= 32)
			&& self.before_plot.as_ref().is_none_or(|before| {
				before.class.len() <= 32
					&& before
						.uncertain_because
						.as_ref()
						.is_none_or(|doubt| doubt.len() <= 32)
			})
	}
}

impl std::fmt::Debug for Expeditions {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Expeditions")
			.field("expeditions", &self.expeditions.len())
			.finish_non_exhaustive()
	}
}

impl std::fmt::Debug for Expedition {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Expedition")
			.field("stops", &self.stops.len())
			.field("systems", &self.systems.len())
			.finish_non_exhaustive()
	}
}

impl std::fmt::Debug for ExpeditionStop {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ExpeditionStop")
			.field("kind", &self.kind)
			.finish_non_exhaustive()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, json};

	fn stored() -> Value {
		json!({"expeditions": [{
			"id": "synthetic",
			"parts": [{"started_at": 100, "after_sequence": 7, "ended": {"at": 200, "sequence": 9}},
				{"started_at": 300, "after_sequence": 11}],
			"stops": [{"kind": "lead", "address": u64::MAX, "name": "Synthetic Reach", "position_ly": [1.5, 0.0, -2.0]}],
			"systems": {"18446744073709551615": {
				"baseline": {"at": 101, "dump_loaded_at": 90, "known": null},
				"absent_at": 101,
				"bodies": {"4": {"absent_at": 101, "scanned_at": 150}},
			}},
		}]})
	}

	fn read(value: Value) -> Option<Expeditions> {
		serde_json::from_value::<Expeditions>(value)
			.ok()
			.filter(Expeditions::valid)
	}

	#[test]
	fn what_is_kept_comes_back_unchanged() {
		let kept = read(stored()).unwrap();
		assert!(kept.expeditions[0].is_active());
		assert_eq!(kept.expeditions[0].ended_at(), None);
		assert_eq!(kept.expeditions[0].stops[0].address, Some(u64::MAX));
		assert!(
			kept.expeditions[0].systems[&u64::MAX]
				.baseline
				.as_ref()
				.unwrap()
				.is_complete()
		);
		let again = serde_json::to_value(&kept).unwrap();
		assert_eq!(read(again).unwrap().expeditions.len(), 1);
		let shown = format!(
			"{kept:?} {:?} {:?}",
			kept.expeditions[0], kept.expeditions[0].stops
		);
		assert!(!shown.contains("Synthetic") && !shown.contains("1844"));
	}

	/// The trip above after its aim changed and a stop was added.
	fn changed() -> Value {
		let mut value = stored();
		let own = &mut value["expeditions"][0];
		own["legs"] = json!([
			{"aim": "survey", "started_at": 100, "after_sequence": 7},
			{"aim": "first_light", "started_at": 320, "after_sequence": 12, "minutes": 90, "forgotten_stops": 2}]);
		own["stops"].as_array_mut().unwrap().push(
			json!({"kind": "waypoint", "address": 5, "name": "Synthetic Bend",
			"position_ly": [0.0, 0.0, 0.0], "leg": 1, "added": {"at": 320, "after_sequence": 12}}),
		);
		value
	}

	#[test]
	fn only_a_trip_that_changed_is_written_in_a_new_way() {
		let old = read(stored()).unwrap();
		assert_eq!(old.expeditions[0].leg(), 0);
		assert_eq!(
			old.expeditions[0].legs(),
			[ExpeditionLeg::new(Aim::Survey, 100, 7)]
		);
		let text = serde_json::to_string(&old).unwrap();
		for new in ["legs", "\"leg\"", "added", "aim"] {
			assert!(!text.contains(new), "{new}");
		}
		let new = read(changed()).unwrap();
		assert_eq!(new.expeditions[0].leg(), 1);
		assert_eq!(
			serde_json::to_value(&new).unwrap()["expeditions"][0]["legs"],
			changed()["expeditions"][0]["legs"]
		);
		// Such a trip can have no stops at all.
		let mut free = changed();
		free["expeditions"][0]["stops"] = json!([]);
		assert!(read(free).is_some());
	}

	#[test]
	fn a_changed_trip_keeps_its_bounds() {
		let broken: [fn(&mut Value); 6] = [
			|own| own["stops"][1]["leg"] = json!(2),
			|own| own["legs"][1]["minutes"] = json!(9),
			|own| own["legs"][1]["after_sequence"] = json!(6),
			|own| own["legs"] = json!(vec![own["legs"][0].clone(); MAX_EXPEDITION_LEGS + 1]),
			|own| own["legs"][0]["aim"] = json!("plunder"),
			|own| {
				let stop = own["stops"][1].clone();
				own["stops"] = json!(vec![stop; MAX_EXPEDITION_KEPT_STOPS + 1]);
			},
		];
		for (index, change) in broken.into_iter().enumerate() {
			let mut value = changed();
			change(&mut value["expeditions"][0]);
			assert!(read(value).is_none(), "{index}");
		}
		// What is known of other systems takes no room from the stops.
		let mut long = changed();
		let own = &mut long["expeditions"][0];
		let stop = own["stops"][0].clone();
		own["stops"] = json!(vec![stop; MAX_EXPEDITION_KEPT_STOPS]);
		for address in 0..MAX_EXPEDITION_SYSTEMS {
			own["systems"][address.to_string()] = json!({});
		}
		let full = read(long.clone()).unwrap();
		assert_eq!(full.expeditions[0].others().len(), MAX_EXPEDITION_SYSTEMS);
		long["expeditions"][0]["systems"]["900"] = json!({});
		assert!(read(long).is_none());
	}

	#[test]
	fn what_breaks_a_rule_is_refused() {
		let broken: [fn(&mut Value); 9] = [
			|all| all["expeditions"][0]["stops"] = json!([]),
			|all| all["expeditions"][0]["parts"] = json!([]),
			|all| all["expeditions"][0]["parts"][0]["ended"] = Value::Null,
			|all| all["expeditions"][0]["stops"][0]["name"] = json!("a\nb"),
			|all| all["expeditions"][0]["stops"][0]["position_ly"][0] = json!(1e9),
			|all| all["expeditions"][0]["private_note"] = json!("unknown"),
			|all| {
				all["expeditions"][0]["systems"]["18446744073709551615"]["before_plot"] =
					json!({"plotted_at": 1, "class": "x".repeat(33)});
			},
			// The same trip twice.
			|all| {
				let mut twice = all["expeditions"][0].clone();
				twice["parts"][1]["ended"] = json!({"at": 400, "sequence": 12});
				all["expeditions"].as_array_mut().unwrap().push(twice);
			},
			// Two trips at once.
			|all| {
				let mut other = all["expeditions"][0].clone();
				other["id"] = json!("other");
				all["expeditions"].as_array_mut().unwrap().push(other);
			},
		];
		for (index, change) in broken.into_iter().enumerate() {
			let mut value = stored();
			change(&mut value);
			assert!(read(value).is_none(), "{index}");
		}
	}
}
