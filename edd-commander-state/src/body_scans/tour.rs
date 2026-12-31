//! What a plan for a tour asks of the journal: how fast the commander goes about it,
//! and what is not new to them.
use super::log::{Entry, Fact};
use super::{BodyKey, BodyScans, Class, Revealed};
use std::collections::{HashMap, HashSet, VecDeque};

/// The newest samples of each kind that are kept, so that an old ship or habit fades.
const MOST: usize = 200;
/// More seconds than this between two facts are a break.
const BREAK: i64 = 1800;
/// The same for two jumps, one right after the other.
const JUMP_BREAK: i64 = 600;

/// How long the commander took for things, in seconds, by the game's times in the
/// journal.
///
/// Each list has the oldest first, and at most the latest 200. A longer break between two
/// events, half an hour or for jumps ten minutes, gives no sample. The samples are from
/// the whole journal as far as its facts are kept, also from before a commander reset.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaceSamples {
	/// From an arrival to the arrival by the next jump. Only if the commander did nothing
	/// in the system but a discovery scan, as far as the journal says.
	pub jumps: VecDeque<f64>,
	/// From the discovery scan to `FSSAllBodiesFound`, divided by the number of bodies.
	/// Only if nothing was mapped in between and the commander did not leave the ship.
	pub finds: VecDeque<f64>,
	/// For the first planet that was mapped after an arrival, if a scan since the arrival
	/// has said how far away it is, and the commander did not map a ring or get out before.
	pub maps: VecDeque<MapSample>,
	/// From the map of a planet to the first step on it, if there was nothing but scans
	/// in between.
	pub landings: VecDeque<f64>,
}

/// How long it took to fly to a planet and map it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapSample {
	/// From the star where ships arrive to the planet, in light-seconds.
	pub distance_ls: f64,
	/// Until the map was complete, from the latest of these: the arrival, the discovery
	/// scan, `FSSAllBodiesFound`, or a detailed scan of anything but a star.
	pub seconds: f64,
}

/// What the commander has done already, since the last commander reset, so that it is not
/// new to them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Done {
	/// Bodies that they scanned or mapped, sold or not. Data from a navigation beacon
	/// does not count.
	pub bodies: HashSet<BodyKey>,
	/// Systems, by address, with a discovery scan or an `FSSAllBodiesFound`.
	pub systems: HashSet<u64>,
	/// Planets where they went on foot, or completed a sample. Only as far back as the
	/// facts are kept: see [`Limits::facts`](super::Limits::facts).
	pub walked: HashSet<BodyKey>,
}

/// What happened since the last arrival.
#[derive(Default)]
struct Stay {
	system: u64,
	/// The time of the arrival, as long as nothing but a discovery scan came after it.
	passing: Option<i64>,
	/// The time of the discovery scan, as long as only scans came after it.
	honked: Option<i64>,
	/// When the commander last looked at the system from afar.
	looked: Option<i64>,
	has_mapped: bool,
	/// Where the scanned planets are.
	distances: HashMap<u64, f32>,
	/// The planet mapped last, as long as nothing else came after it.
	mapped: Option<(u64, i64)>,
}

fn keep<T>(samples: &mut VecDeque<T>, sample: T) {
	if samples.len() == MOST {
		samples.pop_front();
	}
	samples.push_back(sample);
}

/// The seconds between two times, if they can belong together.
#[expect(clippy::cast_precision_loss, reason = "a few thousand at most")]
fn between(from: Option<i64>, to: Option<i64>, most: i64) -> Option<f64> {
	let seconds = to?.checked_sub(from?)?;
	(1..=most).contains(&seconds).then_some(seconds as f64)
}

impl PaceSamples {
	fn follow(&mut self, stay: &mut Stay, entry: &Entry) {
		let at = entry.at;
		if let Fact::Arrived { jump } = entry.fact {
			if let Some(seconds) = between(stay.passing, at, JUMP_BREAK).filter(|_| jump) {
				keep(&mut self.jumps, seconds);
			}
			*stay = Stay {
				system: entry.system,
				passing: at,
				looked: at,
				..Stay::default()
			};
			return;
		}
		if entry.system != stay.system {
			// A session began or ended, a record was lost, or it is late.
			if entry.system == 0 {
				*stay = Stay::default();
			}
			return;
		}
		let mapped = stay.mapped.take();
		match entry.fact {
			Fact::Discovery { .. } => {
				stay.honked = at;
				stay.looked = at;
			}
			Fact::AllFound(count) => {
				if let Some(seconds) = between(stay.honked, at, BREAK).filter(|_| count > 0) {
					#[expect(clippy::cast_precision_loss, reason = "bodies of one system")]
					keep(&mut self.finds, seconds / count as f64);
				}
				*stay = Stay {
					passing: None,
					honked: None,
					looked: at,
					..std::mem::take(stay)
				};
			}
			Fact::Scan {
				body,
				revealed,
				class,
				arrival_ls,
				..
			} => {
				if let Some(distance) = arrival_ls.filter(|_| class == Some(Class::Planet)) {
					stay.distances.insert(body, distance);
				}
				// The game scans the arrival star by itself.
				if revealed == Revealed::Detailed && class != Some(Class::Star) {
					stay.passing = None;
					stay.looked = at;
				}
				stay.mapped = mapped;
			}
			Fact::Mapped { body, class, .. } => {
				let distance = stay.distances.get(&body).copied();
				if let Some((distance, seconds)) = distance
					.zip(between(stay.looked, at, BREAK))
					.filter(|_| !stay.has_mapped && class != Some(Class::Ring))
				{
					let distance_ls = distance.into();
					let sample = MapSample {
						distance_ls,
						seconds,
					};
					keep(&mut self.maps, sample);
				}
				stay.passing = None;
				stay.honked = None;
				stay.has_mapped = true;
				stay.mapped = at.map(|at| (body, at));
			}
			Fact::Landed { body } => {
				let since = mapped.filter(|(mapped, _)| *mapped == body);
				if let Some(seconds) = between(since.map(|(_, since)| since), at, BREAK) {
					keep(&mut self.landings, seconds);
				}
				stay.passing = None;
				stay.honked = None;
				stay.has_mapped = true;
			}
			_ => {
				stay.passing = None;
				stay.honked = None;
			}
		}
	}
}

impl BodyScans {
	/// How fast the commander is, for the plan of a tour.
	#[must_use]
	pub fn pace(&self) -> PaceSamples {
		let mut samples = PaceSamples::default();
		let mut stay = Stay::default();
		for entry in self.log.entries() {
			samples.follow(&mut stay, entry);
		}
		samples
	}

	/// What is not new to the commander, for the plan of a tour.
	#[must_use]
	pub fn done(&self) -> Done {
		let mut done = Done::default();
		for (address, system) in &self.systems {
			if system.epoch != self.epoch {
				continue;
			}
			if system.discovery.is_some() || system.all_found.is_some() {
				done.systems.insert(*address);
			}
			let bodies = system.bodies.iter().filter(|(_, body)| {
				let is_own = body
					.revealed
					.is_some_and(|revealed| revealed != Revealed::NavBeacon);
				body.epoch == self.epoch && (is_own || body.mapped)
			});
			done.bodies
				.extend(bodies.map(|(body, _)| (*address, *body)));
		}
		for entry in self.log.entries() {
			match entry.fact {
				Fact::Landed { body } | Fact::Sampled { body, .. } => {
					done.walked.insert((entry.system, body));
				}
				Fact::Reset => done.walked.clear(),
				_ => {}
			}
		}
		done
	}
}

#[cfg(test)]
mod tests {
	use super::super::trail::tests::{at, game, honk, journal, jump, land, map, sample, scan};
	use super::*;
	use serde_json::json;

	fn all_found(seconds: i64, system: u64, count: u64) -> serde_json::Value {
		at(
			seconds,
			json!({"event": "FSSAllBodiesFound", "SystemAddress": system, "Count": count}),
		)
	}

	#[test]
	fn the_pace_is_what_followed_right_after_each_other() {
		let scans = journal(&[
			jump(1000, 1, 0.0),
			honk(1010, 1, 5),
			jump(1050, 2, 10.0),
			jump(1090, 3, 20.0),
			honk(1100, 3, 5),
			scan(1110, 3, 1),
			scan(1120, 3, 2),
			all_found(1130, 3, 5),
			map(1430, 3, 1),
			land(1640, 3, 1),
			// From another planet, and nobody knows how far that is.
			map(2000, 3, 2),
			jump(2100, 4, 30.0),
			game(2110, "Shutdown"),
			game(9000, "LoadGame"),
			jump(9030, 5, 40.0),
			// Somebody had dinner.
			jump(9930, 6, 50.0),
			honk(9940, 6, 2),
			map(9999, 6, 7),
		]);
		let pace = scans.pace();
		assert_eq!(pace.jumps, [50.0, 40.0]);
		assert_eq!(pace.finds, [6.0]);
		let map = MapSample {
			distance_ls: 90.0,
			seconds: 300.0,
		};
		assert_eq!(pace.maps, [map]);
		assert_eq!(pace.landings, [210.0]);
	}

	#[test]
	fn only_the_newest_samples_count() {
		let events: Vec<_> = (0..300_i64)
			.map(|number| {
				let system = u64::try_from(number).unwrap() + 1;
				jump(1000 + number * number, system, 1.0)
			})
			.collect();
		let jumps = journal(&events).pace().jumps;
		assert_eq!(jumps.len(), MOST);
		assert_eq!(jumps.back(), Some(&597.0));
	}

	#[test]
	fn what_was_done_is_that_of_this_commander() {
		let mut events = vec![
			jump(1000, 1, 0.0),
			honk(1010, 1, 5),
			scan(1020, 1, 1),
			sample(1100, 1, 2, "Analyse"),
			sample(1100, 1, 3, "Log"),
			land(1200, 1, 4),
			jump(1300, 2, 500.0),
			scan(1310, 2, 1),
		];
		let done = journal(&events).done();
		assert_eq!(done.bodies, HashSet::from([(1, 1), (2, 1)]));
		assert_eq!(done.systems, HashSet::from([1]));
		assert_eq!(done.walked, HashSet::from([(1, 2), (1, 4)]));
		events.push(game(2000, "NewCommander"));
		assert_eq!(journal(&events).done(), Done::default());
	}
}
