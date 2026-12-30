//! How long things take. The commander's own journal tells, once it has enough samples,
//! and until then a guess that says that it is one.
use serde::Serialize;
use std::ops::{Add, AddAssign, Mul};

/// So few samples say something about one evening, not about a commander.
const ENOUGH: usize = 10;
/// To aim the probes at a planet until it is mapped.
const PROBES: f64 = 90.0;

/// An estimate of how many seconds something takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Seconds {
	/// If it goes well.
	pub low: f64,
	/// The best estimate.
	pub likely: f64,
	/// If it goes slowly.
	pub high: f64,
}

const fn seconds(low: f64, likely: f64, high: f64) -> Seconds {
	Seconds { low, likely, high }
}

impl Add for Seconds {
	type Output = Self;

	fn add(self, rhs: Self) -> Self {
		seconds(
			self.low + rhs.low,
			self.likely + rhs.likely,
			self.high + rhs.high,
		)
	}
}

impl AddAssign for Seconds {
	fn add_assign(&mut self, rhs: Self) {
		*self = *self + rhs;
	}
}

impl Mul<f64> for Seconds {
	type Output = Self;

	fn mul(self, rhs: f64) -> Self {
		seconds(self.low * rhs, self.likely * rhs, self.high * rhs)
	}
}

/// How long things took one commander, in seconds. The server reads it from their
/// journal, and a request can't give it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaceSamples {
	/// From one jump to the next.
	pub jumps: Vec<f64>,
	/// For each body, to find all bodies of a system.
	pub finds: Vec<f64>,
	/// For the first planet that the commander mapped in each stay in a system.
	pub maps: Vec<MapSample>,
	/// From the map of a planet to the first step on it.
	pub landings: Vec<f64>,
}

/// How long a commander once took to fly to a planet and map it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapSample {
	/// Light-seconds from the arrival star to the planet.
	pub distance_ls: f64,
	/// To fly there and map it.
	pub seconds: f64,
}

/// One number of the pace, and where it comes from.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Rate {
	/// The low, likely and high number. The field of [`Pace`] says what they count. In
	/// JSON they are beside the other fields.
	#[serde(flatten)]
	pub value: Seconds,
	/// Samples in the commander's journal.
	pub samples: usize,
	/// Whether the numbers are from those: the median, and the middle half as low and high.
	/// If not, they are a guess.
	pub is_own: bool,
}

impl Rate {
	/// The middle half of the samples, if there are enough, within limits that a mistake
	/// can't pass.
	fn new(mut samples: Vec<f64>, guess: Seconds, limits: (f64, f64)) -> Self {
		samples.retain(|sample| sample.is_finite());
		let count = samples.len();
		if count < ENOUGH {
			return Self {
				value: guess,
				samples: count,
				is_own: false,
			};
		}
		samples.sort_by(f64::total_cmp);
		let at = |quarter: usize| samples[(count - 1) * quarter / 4].clamp(limits.0, limits.1);
		Self {
			value: seconds(at(1), at(2), at(3)),
			samples: count,
			is_own: true,
		}
	}
}

/// How fast a commander is.
///
/// Each rate is from their own journal if that has at least ten samples of it. Until then
/// it is a guess that is the same for everybody.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pace {
	/// Seconds from one jump to the next.
	pub jump: Rate,
	/// Seconds for each body to find all bodies of a system.
	pub find: Rate,
	/// How many times as long as usual it takes to fly to a planet and map it.
	pub map: Rate,
	/// Seconds from the orbit of a planet to the first step on it.
	pub land: Rate,
}

/// The usual time to fly so far in supercruise, from the slow start to the slow end.
/// It is a curve through what players report: 2 minutes for 100 light-seconds, 4 for
/// 1,000, 9 for 10,000 and an hour and a half for 0.22 light-years.
fn cruise(distance_ls: f64) -> f64 {
	45.0 + 14.5 * distance_ls.max(0.0).powf(0.38)
}

impl Pace {
	pub(super) fn new(samples: PaceSamples) -> Self {
		let map = samples.maps.into_iter();
		let map = map.map(|map| map.seconds / (cruise(map.distance_ls) + PROBES));
		Self {
			jump: Rate::new(samples.jumps, seconds(45.0, 60.0, 90.0), (20.0, 300.0)),
			find: Rate::new(samples.finds, seconds(4.0, 7.0, 12.0), (0.5, 60.0)),
			map: Rate::new(map.collect(), seconds(0.7, 1.0, 1.5), (0.2, 5.0)),
			land: Rate::new(
				samples.landings,
				seconds(120.0, 240.0, 420.0),
				(30.0, 1200.0),
			),
		}
	}

	/// To fly so far inside a system.
	pub(super) fn cruise(&self, distance_ls: f64) -> Seconds {
		self.map.value * cruise(distance_ls)
	}

	pub(super) fn probe(&self) -> Seconds {
		self.map.value * PROBES
	}

	/// A discovery scan, and then every body of the system.
	pub(super) fn find_all(&self, bodies: u32) -> Seconds {
		seconds(8.0, 10.0, 15.0) + self.find.value * f64::from(bodies)
	}

	/// A discovery scan, and then only what the plan names.
	pub(super) const fn find_one() -> Seconds {
		seconds(20.0, 30.0, 45.0)
	}

	/// To fly around something and enjoy it.
	pub(super) const fn look() -> Seconds {
		seconds(60.0, 120.0, 300.0)
	}

	/// To dock and sell, once the station is in sight.
	pub(super) const fn sell() -> Seconds {
		seconds(150.0, 240.0, 420.0)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_pace_is_a_guess_until_there_are_enough_samples() {
		let few = PaceSamples {
			jumps: vec![30.0; ENOUGH - 1],
			..PaceSamples::default()
		};
		let pace = Pace::new(few);
		assert!(!pace.jump.is_own);
		assert_eq!((pace.jump.samples, pace.jump.value.likely), (9, 60.0));
		// One long break doesn't matter.
		let mut jumps = vec![38.0, 39.0, 40.0, 41.0, 42.0, 40.0, 40.0, 40.0, 40.0];
		jumps.push(600.0);
		let pace = Pace::new(PaceSamples {
			jumps,
			..PaceSamples::default()
		});
		assert!(pace.jump.is_own && !pace.map.is_own);
		assert_eq!(pace.jump.value.likely, 40.0);
		assert!(pace.jump.value.high < 60.0);
	}

	#[test]
	fn a_flight_never_takes_less_than_nothing() {
		let hurried = Pace::new(PaceSamples {
			// Mapped at once, as if there were no way at all.
			maps: vec![
				MapSample {
					distance_ls: 50_000.0,
					seconds: 1.0
				};
				20
			],
			..PaceSamples::default()
		});
		let usual = Pace::new(PaceSamples::default());
		for distance in [0.0, 1.0, 100.0, 1e4, 1e7] {
			for pace in [&hurried, &usual] {
				let time = pace.cruise(distance);
				assert!(time.low > 0.0 && time.low <= time.likely && time.likely <= time.high);
			}
			assert!(usual.cruise(distance).likely < usual.cruise(distance * 2.0 + 1.0).likely);
		}
		assert_eq!(usual.cruise(1000.0).likely.round(), 245.0);
	}
}
