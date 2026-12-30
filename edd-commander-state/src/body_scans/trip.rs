//! What the journal says of one trip: the systems that the commander reached in
//! it, and how much of each they surveyed.
//!
//! It is read again from the journal's facts each time, so a restart, or a
//! record that arrives late, needs no repair. The counting rules are those of
//! [`super::Survey`].
use super::log::{Entry, Fact};
use super::{Body, BodyScans, Class, Stated, Survey, System};
use crate::Evidence;
use chrono::{DateTime, SecondsFormat};
use std::collections::{BTreeMap, BTreeSet};

/// How far the clocks of the game's computer and the server may differ, in seconds.
///
/// A record that is this much older than the start of a trip can still be a part of it.
pub const MARGIN_SECONDS: i64 = 60;

/// Times kept for each body, the newest ones.
const TIMES_OF_BODY: usize = 8;

/// A part of a trip, from its start or resumption to its end.
///
/// A trip that was finished and resumed has several. What the commander did between them
/// does not count. [`holds_record`](Self::holds_record) has the exact rule. The fields
/// are those of `ExpeditionPart` in the crate `edd-journal-protocol`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
	/// When it began, in Unix seconds by the server's clock.
	pub started_at: i64,
	/// The last journal record that the server had received by then.
	pub after_sequence: u64,
	/// Its end. `None` while the trip goes on.
	pub ended: Option<SpanEnd>,
}

/// The end of a part of a trip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpanEnd {
	/// When it ended, in Unix seconds by the server's clock.
	pub at: i64,
	/// The last journal record that the server had received by then.
	pub sequence: u64,
}

impl Span {
	/// Whether a journal record is in this part. `at` is the game's time in Unix seconds,
	/// or `None` if it is not known.
	///
	/// A record can reach the server long after its event, so both the number and the
	/// time decide:
	///
	/// - Its number must be higher than `after_sequence`, and its time not more than
	///   [`MARGIN_SECONDS`] before `started_at`.
	/// - If the part has ended, its time must not be later than [`SpanEnd::at`]. For a
	///   number up to [`SpanEnd::sequence`], it may be [`MARGIN_SECONDS`] later.
	/// - Without a time, the number alone decides. It must be higher than
	///   `after_sequence`, and not higher than [`SpanEnd::sequence`] if the part has ended.
	#[must_use]
	pub fn holds_record(&self, sequence: u64, at: Option<i64>) -> bool {
		if sequence <= self.after_sequence {
			return false;
		}
		match (at, self.ended) {
			(Some(at), _) if at < self.started_at - MARGIN_SECONDS => false,
			(_, None) => true,
			(Some(at), Some(end)) => {
				at <= end.at || sequence <= end.sequence && at <= end.at + MARGIN_SECONDS
			}
			(None, Some(end)) => sequence <= end.sequence,
		}
	}

	pub(super) fn holds(&self, entry: &Entry) -> bool {
		self.holds_record(entry.sequence, entry.at)
	}

	pub(super) fn follows(&self, entry: &Entry) -> bool {
		entry.sequence <= self.after_sequence
			|| entry
				.at
				.is_some_and(|at| at < self.started_at - MARGIN_SECONDS)
	}
}

/// What the commander did with one body on a trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BodySeen {
	/// The times of its scans, in Unix seconds of the game. At most the eight latest, and
	/// without those that had no usable time.
	pub scanned_at: BTreeSet<i64>,
	/// Whether a `Scan` of the trip named it, also if that had no usable time.
	pub scanned: bool,
	/// Whether a `SAAScanComplete` of the trip named it.
	pub mapped: bool,
	/// Whether it is a star or planet that was scanned, so that it is in
	/// [`Survey::bodies_found`].
	pub counted: bool,
	/// `WasDiscovered` of the first scan of the trip: whether somebody had discovered the
	/// body, as the game knew it then. `None` if there was no scan, or it did not say.
	/// False does not promise that the commander gets the first discovery.
	pub was_discovered: Option<bool>,
	/// `WasMapped` of the first scan of the trip, in the same way.
	pub was_mapped: Option<bool>,
}

/// What the commander did in one system on a trip.
///
/// A system can be here without a visit, for example because of a late scan or a record
/// that could not be used: see [`visited`](Self::visited).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTrip {
	/// How often a `FSDJump`, `Location` or `CarrierJump` of the trip named the system.
	/// The game also writes a `Location` when it starts, so it is not the number of
	/// visits.
	pub arrivals: u64,
	/// The time of the first of these with a usable time, in Unix seconds of the game.
	/// `None` if there is none.
	pub first_arrived_at: Option<i64>,
	/// The time of the last of these with a usable time.
	pub last_arrived_at: Option<i64>,
	/// Whether the commander was here when a part of the trip began.
	pub began_here: bool,
	/// How much of the system was surveyed on the trip.
	pub survey: Survey,
	/// The bodies that were scanned or mapped on the trip, by body ID.
	pub bodies: BTreeMap<u64, BodySeen>,
	/// The times of the discovery scans on the trip, in Unix seconds of the game.
	pub honked_at: BTreeSet<i64>,
	/// The times of all arrivals, scans, maps and counts of the trip in this system, in
	/// Unix seconds of the game.
	pub times: BTreeSet<i64>,
}

impl SystemTrip {
	/// Whether the commander was in the system on the trip.
	///
	/// A scan alone does not prove it, because the game can write one after the jump
	/// away. An arrival, a discovery scan or an `FSSAllBodiesFound` does, and so does a
	/// part of the trip that began here.
	#[must_use]
	pub const fn visited(&self) -> bool {
		self.arrivals > 0
			|| self.began_here
			|| self.survey.discovery_scan.is_some()
			|| self.survey.all_bodies_found.is_some()
	}
}

/// What the commander did in each system on a trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trip {
	/// The systems, by the game's address.
	pub systems: BTreeMap<u64, SystemTrip>,
	/// How many hyperspace jumps the commander flew. A jump back to a system counts
	/// again. Jumps in a taxi or in another commander's ship do not count, nor those of a
	/// carrier.
	pub jumps: u64,
	/// Records of the trip that could not be used, so something may be missing.
	pub lost_records: u64,
	/// Whether there was a commander reset after the trip began and before it was over.
	/// Nothing after it counts.
	pub commander_reset: bool,
	/// Whether facts since the start of the trip were dropped, because of
	/// [`Limits::facts`](super::Limits::facts). Then the beginning is missing.
	pub truncated: bool,
}

#[derive(Default)]
struct Part {
	arrivals: u64,
	first: Option<i64>,
	last: Option<i64>,
	began_here: bool,
	system: System,
	bodies: BTreeMap<u64, BodySeen>,
	honked_at: BTreeSet<i64>,
	times: BTreeSet<i64>,
}

impl Part {
	fn body(&mut self, id: u64) -> (&mut Body, &mut BodySeen) {
		(
			self.system.bodies.entry(id).or_default(),
			self.bodies.entry(id).or_default(),
		)
	}

	fn add(&mut self, entry: &Entry) {
		self.times.extend(entry.at);
		let stated = |count| {
			Some(Stated {
				count: Some(count),
				evidence: evidence(entry),
			})
		};
		match entry.fact {
			Fact::Arrived { .. } => {
				self.arrivals += 1;
				self.first = self.first.or(entry.at);
				self.last = entry.at.or(self.last);
			}
			Fact::Scan {
				body,
				revealed,
				class,
				was_discovered,
				was_mapped,
				..
			} => {
				let (body, seen) = self.body(body);
				body.scan(revealed, class);
				seen.scanned_at.extend(entry.at);
				if seen.scanned_at.len() > TIMES_OF_BODY {
					seen.scanned_at.pop_first();
				}
				if !seen.scanned {
					seen.scanned = true;
					seen.was_discovered = was_discovered;
					seen.was_mapped = was_mapped;
				}
			}
			Fact::Mapped { body, class, .. } => {
				let (body, seen) = self.body(body);
				body.map(class);
				seen.mapped = true;
			}
			Fact::Discovery { bodies, others, .. } => {
				self.system.discovery = stated(bodies).map(|stated| (stated, others));
				self.honked_at.extend(entry.at);
			}
			Fact::AllFound(count) => self.system.all_found = stated(count),
			Fact::NavBeacon(count) => self.system.nav_beacon = stated(count),
			_ => {}
		}
	}

	fn finish(mut self) -> SystemTrip {
		for (id, seen) in &mut self.bodies {
			seen.counted = self.system.bodies.get(id).is_some_and(|body| {
				body.scanned && matches!(body.class, Some(Class::Star | Class::Planet))
			});
		}
		SystemTrip {
			arrivals: self.arrivals,
			first_arrived_at: self.first,
			last_arrived_at: self.last,
			began_here: self.began_here,
			survey: self.system.survey(),
			bodies: self.bodies,
			honked_at: self.honked_at,
			times: self.times,
		}
	}
}

fn evidence(entry: &Entry) -> Evidence {
	Evidence {
		sequence: entry.sequence,
		observed_at: entry
			.at
			.and_then(|at| DateTime::from_timestamp(at, 0))
			.map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
	}
}

/// Where the commander is, as far as the journal says.
#[derive(Clone, Copy, Default)]
pub(super) struct Place {
	/// `None` when a lost record may have been an arrival.
	pub(super) here: Option<u64>,
	/// The last place that is known, for the scope of a lost record.
	last: Option<u64>,
	previous: Option<u64>,
}

impl Place {
	pub(super) fn follow(&mut self, entry: &Entry) {
		match entry.fact {
			Fact::Arrived { .. } => {
				if self.last != Some(entry.system) {
					self.previous = self.last;
				}
				self.here = Some(entry.system);
				self.last = self.here;
			}
			Fact::LostArrival => {
				self.previous = self.last.or(self.previous);
				(self.here, self.last) = (None, None);
			}
			Fact::LostLine => self.here = None,
			Fact::Reset => *self = Self::default(),
			_ => {}
		}
	}
}

impl BodyScans {
	/// What the commander did on a trip.
	///
	/// `spans` are its parts, in order. Without any, the result is empty.
	#[must_use]
	pub fn trip(&self, spans: &[Span]) -> Trip {
		let mut trip = Trip::default();
		let Some(first) = spans.iter().map(|span| span.after_sequence).min() else {
			return trip;
		};
		trip.truncated = self.log.forgot_after(first);
		let (mut place, after) = self.place_before(first);
		let mut parts = BTreeMap::<u64, Part>::new();
		let mut began: Vec<_> = spans.iter().map(|_| place.here).collect();
		// A record lost while the place was unknown is of the next arrival.
		let mut pending = None;
		for entry in after.filter(|entry| !entry.fact.is_aside()) {
			let counts = spans.iter().any(|span| span.holds(entry));
			place.follow(entry);
			for (span, began) in spans.iter().zip(&mut began) {
				if span.follows(entry) {
					*began = place.here;
				}
			}
			if entry.fact == Fact::Reset && !spans.iter().all(|span| span.follows(entry)) {
				// The rest is another commander's.
				trip.commander_reset = counts || spans.iter().any(|span| span.follows(entry));
				break;
			}
			if !counts {
				continue;
			}
			let mut lost = |parts: &mut BTreeMap<u64, Part>, system: Option<u64>| match system {
				Some(system) => {
					parts.entry(system).or_default().system.missed = Some(entry.sequence);
				}
				None => pending = Some(entry.sequence),
			};
			match entry.fact {
				Fact::Lost => lost(&mut parts, Some(entry.system)),
				Fact::LostHere => lost(&mut parts, place.last),
				Fact::LostLine => {
					lost(&mut parts, place.last);
					// A late scan of the system just left may follow the jump.
					if place.previous.is_some() {
						lost(&mut parts, place.previous);
					}
				}
				Fact::LostArrival => {}
				_ => {
					let part = parts.entry(entry.system).or_default();
					part.add(entry);
					if let Fact::Arrived { jump } = entry.fact {
						trip.jumps += u64::from(jump);
						part.system.missed = pending.take().or(part.system.missed);
					}
					continue;
				}
			}
			trip.lost_records += 1;
		}
		for system in began.into_iter().flatten() {
			parts.entry(system).or_default().began_here = true;
		}
		trip.systems = parts
			.into_iter()
			.map(|(address, part)| (address, part.finish()))
			.collect();
		trip
	}
}
