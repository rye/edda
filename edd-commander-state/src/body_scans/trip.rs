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

/// The game's computer and the server may disagree about the time by this much.
pub const MARGIN_SECONDS: i64 = 60;

/// Times kept for each body, the newest ones.
const TIMES_OF_BODY: usize = 8;

/// A part of a trip. A trip that was finished and resumed has several, and what
/// happened between them doesn't count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
	/// In Unix seconds, by the server's clock.
	pub started_at: i64,
	/// The last journal record that the server had then.
	pub after_sequence: u64,
	/// The same for its end. `None` while the trip goes on.
	pub ended: Option<(i64, u64)>,
}

impl Span {
	/// A record can arrive long after its event, so the time decides as well.
	fn holds(&self, entry: &Entry) -> bool {
		if entry.sequence <= self.after_sequence {
			return false;
		}
		match (entry.at, self.ended) {
			(Some(at), _) if at < self.started_at - MARGIN_SECONDS => false,
			(_, None) => true,
			(Some(at), Some((ended_at, last))) => {
				at <= ended_at || entry.sequence <= last && at <= ended_at + MARGIN_SECONDS
			}
			(None, Some((_, last))) => entry.sequence <= last,
		}
	}

	fn follows(&self, entry: &Entry) -> bool {
		entry.sequence <= self.after_sequence
			|| entry
				.at
				.is_some_and(|at| at < self.started_at - MARGIN_SECONDS)
	}
}

/// What the commander saw of one body in the trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BodySeen {
	/// When the commander scanned it, in Unix seconds. At most eight times, the
	/// newest ones.
	pub scanned_at: BTreeSet<i64>,
	/// The journal scanned it without a usable time.
	pub scanned: bool,
	pub mapped: bool,
	/// A star or planet, which a system's body count includes.
	pub counted: bool,
	/// `WasDiscovered` and `WasMapped` of the first scan of the trip. It says what
	/// the game knew then. It is not an award.
	pub was_discovered: Option<bool>,
	pub was_mapped: Option<bool>,
}

/// One system of the trip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTrip {
	/// Arrivals by any way during the trip.
	pub arrivals: u64,
	pub first_arrived_at: Option<i64>,
	pub last_arrived_at: Option<i64>,
	/// The commander was here when the trip started or was resumed.
	pub began_here: bool,
	pub survey: Survey,
	pub bodies: BTreeMap<u64, BodySeen>,
	/// When the discovery scan of the trip reported the number of bodies.
	pub honked_at: BTreeSet<i64>,
	/// The time of each record of the trip about this system.
	pub times: BTreeSet<i64>,
}

impl SystemTrip {
	/// A late scan of a system that the commander had left before the trip is no
	/// visit. A discovery scan is only possible inside.
	#[must_use]
	pub const fn visited(&self) -> bool {
		self.arrivals > 0
			|| self.began_here
			|| self.survey.discovery_scan.is_some()
			|| self.survey.all_bodies_found.is_some()
	}
}

/// What the journal says of one trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trip {
	pub systems: BTreeMap<u64, SystemTrip>,
	/// Hyperspace jumps, with every return to the same system.
	pub jumps: u64,
	/// Records of the trip that could not be read or used.
	pub lost_records: u64,
	/// A new commander began during the trip, and nothing after that counts.
	pub commander_reset: bool,
	/// The trip is longer than the facts that are kept.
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
			Fact::Mapped { body, class } => {
				let (body, seen) = self.body(body);
				body.map(class);
				seen.mapped = true;
			}
			Fact::Discovery { bodies, others } => {
				self.system.discovery = stated(bodies).map(|stated| (stated, others));
				self.honked_at.extend(entry.at);
			}
			Fact::AllFound(count) => self.system.all_found = stated(count),
			Fact::NavBeacon(count) => self.system.nav_beacon = stated(count),
			Fact::Lost | Fact::LostHere | Fact::LostArrival | Fact::LostLine | Fact::Reset => {}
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
struct Place {
	/// `None` when a lost record may have been an arrival.
	here: Option<u64>,
	/// The last place that is known, for the scope of a lost record.
	last: Option<u64>,
	previous: Option<u64>,
}

impl Place {
	fn follow(&mut self, entry: &Entry) {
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
	/// What the commander did in these parts of a trip, in the order of the parts.
	#[must_use]
	pub fn trip(&self, spans: &[Span]) -> Trip {
		let mut trip = Trip::default();
		let Some(first) = spans.iter().map(|span| span.after_sequence).min() else {
			return trip;
		};
		trip.truncated = self.log.forgot_after(first);
		let (before, after) = self.log.split(first);
		let mut place = Place::default();
		// The last arrivals before the trip are enough to know where it began.
		let mut arrivals = 0;
		let before: Vec<_> = before
			.rev()
			.take_while(|entry| {
				let go_on = arrivals < 2 && entry.fact != Fact::Reset;
				arrivals += usize::from(matches!(entry.fact, Fact::Arrived { .. }));
				go_on
			})
			.collect();
		for entry in before.into_iter().rev() {
			place.follow(entry);
		}
		let mut parts = BTreeMap::<u64, Part>::new();
		let mut began: Vec<_> = spans.iter().map(|_| place.here).collect();
		// A record lost while the place was unknown is of the next arrival.
		let mut pending = None;
		for entry in after {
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
