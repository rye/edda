//! Where a trip went: the systems in the order of the journal, never of a plan, and
//! what the commander found at each.
//!
//! A body, a planet's map, a footfall or a sample counts once in a trip, at the place
//! where the commander first had it. The estimate is that of the unsold data, less what
//! the commander had scanned or mapped before the trip, because nobody pays for it twice.
//! So a map of a planet that was scanned earlier adds what the map alone is worth.
use super::log::{Entry, Fact};
use super::trip::{Place, Span};
use super::{BodyScans, Class, MARGIN_SECONDS, Revealed};
use crate::Evidence;
use crate::unsold_data::held;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// When a leg of the trip began. It goes on until the next one does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegStart {
	/// In Unix seconds, by the server's clock.
	pub started_at: i64,
	/// The last journal record that the server had then.
	pub after_sequence: u64,
}

impl LegStart {
	const fn follows(self, entry: &Entry) -> bool {
		if entry.sequence <= self.after_sequence {
			return true;
		}
		match entry.at {
			Some(at) => at < self.started_at - MARGIN_SECONDS,
			None => false,
		}
	}
}

/// A species whose samples are complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
	pub body: u64,
	/// As the game's files name it.
	pub species: String,
	/// In the game's language.
	pub name: Option<String>,
	/// False if the game said that nobody had logged it on this body.
	pub was_logged: Option<bool>,
}

/// What was found in one stay, or in several.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Findings {
	/// Systems with a discovery scan.
	pub honked: u64,
	/// Stars and planets.
	pub bodies: u64,
	/// Those that the game called undiscovered.
	pub undiscovered: u64,
	/// Planets.
	pub mapped: u64,
	/// Those that the game called unmapped.
	pub unmapped: u64,
	/// Planets that the commander walked or drove on.
	pub footfalls: u64,
	/// Those of which the game had said that nobody had walked there.
	pub untrodden: u64,
	pub samples: Vec<Sample>,
	/// What scans and maps add to the unsold data. `None` if nothing could be valued.
	pub credits: Option<u64>,
	/// Bodies that could not be valued.
	pub unvalued: u64,
}

impl Findings {
	pub fn add(&mut self, other: &Self) {
		self.honked += other.honked;
		self.bodies += other.bodies;
		self.undiscovered += other.undiscovered;
		self.mapped += other.mapped;
		self.unmapped += other.unmapped;
		self.footfalls += other.footfalls;
		self.untrodden += other.untrodden;
		self.samples.extend(other.samples.iter().cloned());
		self.credits = self
			.credits
			.into_iter()
			.chain(other.credits)
			.reduce(u64::saturating_add);
		self.unvalued += other.unvalued;
	}
}

/// One stay in a system.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
	pub system: u64,
	/// In the game's language.
	pub name: Option<String>,
	pub position_ly: Option<[f64; 3]>,
	/// The place of its leg in the list.
	pub leg: usize,
	/// The record that it began with.
	pub since: u64,
	/// The last record that says something about it.
	pub through: u64,
	/// False if the commander was here already when the leg, or a part of the trip, began.
	pub arrived: bool,
	/// The game's time of the arrival.
	pub arrived_at: Option<i64>,
	/// With the ship's own drive, and not aboard a carrier or by some other way.
	pub jumped: bool,
	/// The number of stars and planets, as the discovery scan reported it.
	pub body_count: Option<u64>,
	pub found: Findings,
}

/// How long and how far one leg was.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flown {
	/// Hyperspace jumps, with every return to the same system.
	pub jumps: u64,
	/// In a straight line for each jump, as far as both ends are known.
	pub light_years: f64,
	/// Time in the game, without what lies between two sessions.
	pub played_seconds: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trail {
	/// In the order of the journal.
	pub steps: Vec<Step>,
	/// One for each leg that was asked for.
	pub legs: Vec<Flown>,
	/// The last record that says something about the trip.
	pub through: Option<u64>,
}

impl Trail {
	/// The system that the commander was in after this record.
	#[must_use]
	pub fn place_at(&self, sequence: u64) -> Option<u64> {
		let before = |step: &&Step| step.since <= sequence;
		self.steps.iter().rev().find(before).map(|step| step.system)
	}

	/// Whether the commander came to a system after this record.
	#[must_use]
	pub fn arrived_after(&self, system: u64, sequence: u64) -> bool {
		self.steps
			.iter()
			.any(|step| step.system == system && step.arrived && step.since > sequence)
	}
}

/// What the commander had of a system before the trip, or did in one of its pauses.
#[derive(Clone)]
struct Before {
	system: held::System,
	/// `WasFootfalled` of the first scan.
	footfalled: BTreeMap<u64, Option<bool>>,
	unmapped: BTreeSet<u64>,
	landed: BTreeSet<u64>,
	sampled: BTreeSet<(u64, usize)>,
}

impl Default for Before {
	fn default() -> Self {
		Self {
			system: held::System::new(Evidence {
				sequence: 0,
				observed_at: None,
			}),
			footfalled: BTreeMap::new(),
			unmapped: BTreeSet::new(),
			landed: BTreeSet::new(),
			sampled: BTreeSet::new(),
		}
	}
}

impl Before {
	fn add(&mut self, fact: Fact) {
		match fact {
			// Nobody pays for what a navigation beacon hands out.
			Fact::Scan {
				revealed: Revealed::NavBeacon,
				..
			} => {}
			Fact::Scan {
				body,
				was_mapped,
				was_footfalled,
				value,
				arrival_star,
				..
			} => {
				self.system.body(body).scanned(value, arrival_star);
				self.footfalled.entry(body).or_insert(was_footfalled);
				if was_mapped == Some(false) {
					self.unmapped.insert(body);
				}
			}
			Fact::Mapped {
				body,
				class,
				efficient,
				..
			} if class != Some(Class::Ring) => {
				self.system.body(body).mapped(efficient);
				self.unmapped.remove(&body);
			}
			Fact::Discovery { bodies, .. } => self.system.body_count = Some(bodies),
			Fact::Landed { body } => {
				self.landed.insert(body);
			}
			Fact::Sampled { body, species, .. } => {
				self.sampled.insert((body, species));
			}
			_ => {}
		}
	}
}

/// What is known about one system in the trip.
struct Seen {
	/// The place of the latest stay in the list.
	step: usize,
	/// Everything with what the commander had before, and that alone.
	all: held::System,
	old: held::System,
	before: Before,
	/// What was already counted in earlier stays.
	credits: u64,
	unvalued: u64,
	changed: bool,
	scanned: BTreeSet<u64>,
	mapped: BTreeSet<u64>,
	landed: BTreeSet<u64>,
	sampled: BTreeSet<(u64, usize)>,
	/// `WasFootfalled` of the first scan of the trip.
	footfalled: BTreeMap<u64, Option<bool>>,
	unmapped: BTreeSet<u64>,
	honked: bool,
}

impl Seen {
	fn new(step: usize, before: Before) -> Self {
		Self {
			step,
			all: before.system.clone(),
			old: before.system.clone(),
			before,
			credits: 0,
			unvalued: 0,
			changed: false,
			scanned: BTreeSet::new(),
			mapped: BTreeSet::new(),
			landed: BTreeSet::new(),
			sampled: BTreeSet::new(),
			footfalled: BTreeMap::new(),
			unmapped: BTreeSet::new(),
			honked: false,
		}
	}

	/// What the commander did while the trip was paused. It is not of the trip.
	fn add_before(&mut self, fact: Fact) {
		self.before.add(fact);
		self.old = self.before.system.clone();
		let mut all = Before {
			system: self.all.clone(),
			..Before::default()
		};
		all.add(fact);
		self.all = all.system;
	}

	/// The game said that nobody had walked there, and the commander hadn't either.
	fn was_untrodden(&self, body: u64) -> bool {
		let here = self.footfalled.get(&body);
		let said = here.or_else(|| self.before.footfalled.get(&body));
		said == Some(&Some(false)) && !self.before.landed.contains(&body)
	}

	/// Gives the stay that is about to end what it added to the value.
	fn settle(&mut self, steps: &mut [Step]) {
		// A discovery scan alone holds nothing that could be sold.
		if !std::mem::take(&mut self.changed) || self.all.bodies.is_empty() {
			return;
		}
		let all = self.all.value();
		let (before, unvalued) = if self.old.bodies.is_empty() {
			(0, 0)
		} else {
			let old = self.old.value();
			(old.total().unwrap_or(0), old.unvalued())
		};
		let found = &mut steps[self.step].found;
		if let Some(total) = all.total() {
			let credits = total.saturating_sub(before);
			let new = credits.saturating_sub(self.credits);
			let has_finds = !(self.scanned.is_empty() && self.mapped.is_empty());
			if new > 0 || has_finds {
				found.credits = Some(found.credits.unwrap_or(0).saturating_add(new));
			}
			self.credits = self.credits.max(credits);
		}
		let unvalued = all.unvalued().saturating_sub(unvalued);
		found.unvalued += unvalued.saturating_sub(self.unvalued);
		self.unvalued = self.unvalued.max(unvalued);
	}
}

struct Walk<'a> {
	scans: &'a BodyScans,
	trail: Trail,
	seen: BTreeMap<u64, Seen>,
	/// For the systems that the trip has not come to yet.
	before: HashMap<u64, Before>,
	/// The commander may have arrived somewhere since the last stay began.
	is_lost: bool,
	/// When the last fact was, if the game has run since.
	playing_since: Option<i64>,
}

impl Walk<'_> {
	fn stay(&mut self, system: u64, leg: usize, since: u64, arrival: Option<&Entry>) {
		if let Some(seen) = self.seen.get_mut(&system) {
			seen.settle(&mut self.trail.steps);
		}
		let known = self.scans.log.place(system);
		let position_ly = known.and_then(|known| known.position_ly);
		let jumped = arrival.is_some_and(|entry| entry.fact == Fact::Arrived { jump: true });
		if jumped {
			let flown = &mut self.trail.legs[leg];
			flown.jumps += 1;
			let last = self.trail.steps.last().filter(|_| !self.is_lost);
			let from = last.and_then(|step| step.position_ly);
			if let Some((from, to)) = from.zip(position_ly) {
				let squares = from.iter().zip(to).map(|(a, b)| (a - b) * (a - b));
				flown.light_years += squares.sum::<f64>().sqrt();
			}
		}
		let index = self.trail.steps.len();
		self.trail.steps.push(Step {
			system,
			name: known.and_then(|known| known.name.clone()),
			position_ly,
			leg,
			since,
			through: since,
			arrived: arrival.is_some(),
			arrived_at: arrival.and_then(|entry| entry.at),
			jumped,
			body_count: None,
			found: Findings::default(),
		});
		self.is_lost = false;
		let before = &mut self.before;
		self.seen
			.entry(system)
			.or_insert_with(|| Seen::new(index, before.remove(&system).unwrap_or_default()))
			.step = index;
	}

	/// What the commander did in a pause of the trip.
	fn pass(&mut self, entry: &Entry) {
		if entry.system == 0 {
			return;
		}
		if let Some(seen) = self.seen.get_mut(&entry.system) {
			seen.add_before(entry.fact);
		} else if !matches!(entry.fact, Fact::Arrived { .. }) {
			self.before.entry(entry.system).or_default().add(entry.fact);
		}
	}

	/// A stay that nobody arrived for, unless it only goes on.
	fn stay_on(&mut self, system: Option<u64>, leg: usize, since: u64) {
		let Some(system) = system else { return };
		let last = self.trail.steps.last();
		if last.is_none_or(|last| last.system != system || last.leg != leg) {
			self.stay(system, leg, since, None);
		}
	}

	fn play(&mut self, entry: &Entry, leg: usize) {
		let since = self.playing_since;
		if entry.fact == Fact::GameEnded {
			self.playing_since = None;
		} else {
			// A record can be older than the one before it. No time is played twice.
			self.playing_since = since.max(entry.at);
		}
		if entry.fact == Fact::GameStarted {
			return;
		}
		if let Some((since, at)) = since.zip(entry.at) {
			let seconds = u64::try_from(at.saturating_sub(since)).unwrap_or(0);
			self.trail.legs[leg].played_seconds += seconds;
		}
	}

	fn find(&mut self, entry: &Entry, leg: usize) {
		if !self.seen.contains_key(&entry.system) {
			// A scan can be of a system that the commander had left before the trip. All
			// the rest is only possible inside.
			if matches!(entry.fact, Fact::Scan { .. }) {
				return;
			}
			self.stay(entry.system, leg, entry.sequence, None);
		}
		let Some(seen) = self.seen.get_mut(&entry.system) else {
			return;
		};
		let step = &mut self.trail.steps[seen.step];
		step.through = entry.sequence;
		let found = &mut step.found;
		match entry.fact {
			Fact::Scan {
				body,
				revealed,
				class,
				was_discovered,
				was_mapped,
				was_footfalled,
				value,
				arrival_star,
				again,
				..
			} => {
				let counts = matches!(class, Some(Class::Star | Class::Planet));
				if seen.scanned.insert(body) {
					found.bodies += u64::from(counts);
					found.undiscovered += u64::from(counts && was_discovered == Some(false));
					seen.footfalled.insert(body, was_footfalled);
					if was_mapped == Some(false) {
						seen.unmapped.insert(body);
					}
					if again {
						seen.old.body(body).scanned(value, arrival_star);
					}
				}
				if revealed != Revealed::NavBeacon {
					seen.all.body(body).scanned(value, arrival_star);
					seen.changed = true;
				}
			}
			Fact::Mapped {
				body,
				class,
				efficient,
				again,
			} if class != Some(Class::Ring) => {
				if seen.mapped.insert(body) {
					found.mapped += 1;
					let is_new =
						seen.unmapped.contains(&body) || seen.before.unmapped.contains(&body);
					found.unmapped += u64::from(is_new);
					if again {
						seen.old.body(body).mapped(efficient);
					}
				}
				seen.all.body(body).mapped(efficient);
				seen.changed = true;
			}
			Fact::Discovery { bodies, again, .. } => {
				if !std::mem::replace(&mut seen.honked, true) {
					found.honked = 1;
					if again {
						seen.old.body_count = Some(bodies);
					}
				}
				step.body_count = Some(bodies);
				seen.all.body_count = Some(bodies);
				seen.changed = true;
			}
			Fact::Landed { body } => {
				if seen.landed.insert(body) {
					found.footfalls += 1;
					found.untrodden += u64::from(seen.was_untrodden(body));
				}
			}
			Fact::Sampled {
				body,
				species,
				was_logged,
			} => {
				if seen.before.sampled.contains(&(body, species)) {
					return;
				}
				let known = self.scans.log.species(species);
				if let Some(known) = known.filter(|_| seen.sampled.insert((body, species))) {
					found.samples.push(Sample {
						body,
						species: known.symbol.clone(),
						name: known.name.clone(),
						was_logged,
					});
				}
			}
			_ => {}
		}
	}
}

impl BodyScans {
	/// Where the commander went in these parts of a trip, and in which of its legs.
	/// Both are in order. The first leg begins with the first part.
	#[must_use]
	pub fn trail(&self, spans: &[Span], legs: &[LegStart]) -> Trail {
		let mut walk = Walk {
			scans: self,
			trail: Trail {
				legs: vec![Flown::default(); legs.len().max(1)],
				..Trail::default()
			},
			seen: BTreeMap::new(),
			before: HashMap::new(),
			is_lost: false,
			playing_since: None,
		};
		let Some(first) = spans.iter().map(|span| span.after_sequence).min() else {
			return walk.trail;
		};
		walk.before = self.had_before(first);
		let (mut place, after) = self.place_before(first);
		// Where the commander was when each part and each leg began.
		let mut parts: Vec<_> = spans.iter().map(|_| place.here).collect();
		let mut starts: Vec<_> = legs.iter().map(|_| place.here).collect();
		let last_leg = legs.len().saturating_sub(1);
		let mut now = None;
		for entry in after {
			let part = spans.iter().position(|span| span.holds(entry));
			let follows_all = spans.iter().all(|span| span.follows(entry));
			if entry.fact == Fact::Reset && !follows_all {
				// The rest is another commander's.
				break;
			}
			if let Some(part) = part {
				let leg = legs.iter().rposition(|leg| !leg.follows(entry));
				let leg = leg.unwrap_or(0);
				if now != Some((part, leg)) {
					if now.is_none_or(|(before, _)| before != part) {
						walk.playing_since = Some(spans[part].started_at);
						walk.is_lost = place.here.is_none();
					}
					let began = legs.get(leg).map_or(0, |leg| leg.after_sequence);
					walk.stay_on(place.here, leg, began.max(spans[part].after_sequence));
					now = Some((part, leg));
				}
				walk.trail.through = Some(entry.sequence);
				walk.play(entry, leg);
				if matches!(entry.fact, Fact::LostArrival | Fact::LostLine) {
					walk.is_lost = true;
				} else if matches!(entry.fact, Fact::Arrived { .. }) {
					// The game says where the commander is whenever it starts.
					if place.here != Some(entry.system) || walk.trail.steps.is_empty() {
						walk.stay(entry.system, leg, entry.sequence, Some(entry));
					}
				} else if entry.system != 0 {
					walk.find(entry, leg);
				}
			} else {
				walk.pass(entry);
			}
			place.follow(entry);
			for (span, at) in spans.iter().zip(&mut parts) {
				if span.follows(entry) {
					*at = place.here;
				}
			}
			for (leg, at) in legs.iter().zip(&mut starts) {
				if leg.follows(entry) {
					*at = place.here;
				}
			}
		}
		// Nothing has happened yet since the last change.
		let part_began = spans.last().map_or(0, |span| span.after_sequence);
		if now.is_none_or(|(part, _)| part + 1 < spans.len()) {
			walk.stay_on(parts.last().copied().flatten(), last_leg, part_began);
		} else if now.is_some_and(|(_, leg)| leg < last_leg) {
			let began = legs.last().map_or(0, |leg| leg.after_sequence);
			walk.stay_on(starts.last().copied().flatten(), last_leg, began);
		}
		for seen in walk.seen.values_mut() {
			seen.settle(&mut walk.trail.steps);
		}
		walk.trail
	}

	/// What the commander had, up to a record, of the systems that come after it.
	fn had_before(&self, sequence: u64) -> HashMap<u64, Before> {
		let (before, after) = self.log.split(sequence);
		let systems: HashSet<u64> = after.map(|entry| entry.system).collect();
		let mut had = HashMap::<u64, Before>::new();
		for entry in before {
			if entry.fact == Fact::Reset {
				had.clear();
			} else if entry.system != 0
				&& !matches!(entry.fact, Fact::Arrived { .. })
				&& systems.contains(&entry.system)
			{
				had.entry(entry.system).or_default().add(entry.fact);
			}
		}
		had
	}

	/// Where the commander was at a record, and what came after it.
	pub(super) fn place_before(&self, sequence: u64) -> (Place, impl Iterator<Item = &Entry>) {
		let (before, after) = self.log.split(sequence);
		let mut place = Place::default();
		// The last arrivals are enough to know it.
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
		(place, after)
	}
}

#[cfg(test)]
pub(super) mod tests;
