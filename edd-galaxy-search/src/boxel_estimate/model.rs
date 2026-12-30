//! How many systems a boxel has that nobody reported, from numbers alone.
//!
//! The game numbers the systems of a boxel from zero. So if number 9 is known and
//! only three of the numbers below it are, about a third of the systems there are
//! reported. That share turns the known systems of the neighbors into a density,
//! and the density with the boxel's own numbers gives the estimate.
#![expect(
	clippy::cast_precision_loss,
	reason = "numbers of systems have at most 32 bits"
)]
use edd_galaxy_model::address::Cube;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// The version of the calculation, as in [`Estimates::model`](super::Estimates::model).
pub const MODEL: u32 = 1;

/// Numbers that the share of the whole window counts for in the share of one boxel.
const SHARED: f64 = 8.0;
/// Completely reported neighbors that an estimate needs at least. Two with half of
/// their systems reported are worth one.
const LEAST_EXPOSURE: f64 = 3.0;
/// Numbers below the highest of their sequence that the share needs at least.
const LEAST_NUMBERS: f64 = 12.0;
/// With less than this, the confidence is low.
const GOOD_EXPOSURE: f64 = 10.0;
const GOOD_NUMBERS: f64 = 50.0;
/// Also with a number so many times higher than the neighbors suggest.
const MOST_TIMES: f64 = 10.0;
/// Systems of one boxel that the distribution may reach over the known numbers.
const MOST_STEPS: usize = 65_536;

/// The known systems of one boxel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Sequence {
	pub known: u64,
	/// The highest known number. Means nothing if no system is known.
	pub highest: u64,
}

impl Sequence {
	/// Numbers that surely have a system if there is no hole in the numbering.
	pub(super) fn numbered(self) -> u64 {
		if self.known == 0 { 0 } else { self.highest + 1 }
	}

	pub(super) fn gaps(self) -> u64 {
		self.numbered().saturating_sub(self.known)
	}

	/// Of the numbers below the highest known one, how many are known. The highest
	/// itself is left out: it is known because it was picked, whatever the share is.
	fn share(self) -> Share {
		if self.known == 0 {
			return Share::default();
		}
		Share {
			known: (self.known - 1) as f64,
			numbers: self.highest as f64,
		}
	}
}

/// Known systems among numbers that could be known.
#[derive(Clone, Copy, Debug, Default)]
struct Share {
	known: f64,
	numbers: f64,
}

impl Share {
	fn add(&mut self, other: Self, weight: f64) {
		self.known += other.known * weight;
		self.numbers += other.numbers * weight;
	}
}

/// Everything that was read around the boxels of one size class. A boxel in it
/// without a sequence has no known system.
#[derive(Clone, Debug)]
pub(super) struct Area {
	pub size: u8,
	/// The lowest and the highest cube of the class that was read.
	pub low: [u16; 3],
	pub high: [u16; 3],
	own: BTreeMap<Cube, Sequence>,
	/// The boxels one class up.
	parents: BTreeMap<[u16; 3], Sequence>,
	/// The smaller boxels with known systems, together for each cube of the class.
	children: BTreeMap<[u16; 3], Share>,
	/// Cubes one class up where a boxel of another class has a known system. In the
	/// others, nobody may have been.
	visited: BTreeSet<[u16; 3]>,
}

/// How far the neighbors reach, in boxels along x, y and z. The disk of the galaxy
/// is thin, so along y they end within 160 light-years.
pub(super) fn reach(size: u8) -> [u16; 3] {
	match size {
		0..=4 => [3, 1, 3],
		5 => [3, 0, 3],
		6 => [2, 0, 2],
		_ => [1, 0, 1],
	}
}

/// The estimate of one boxel, or why there is none.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
	/// There is an estimate, which can still have a low [`Confidence`].
	Estimated(Estimate),
	/// The records were read, and they do not say enough.
	Insufficient {
		/// What was missing for an estimate.
		reason: Reason,
		/// What there was to go by.
		evidence: Evidence,
	},
	/// The records were not read, so nothing is known, not even what is reported.
	Unavailable,
}

/// Why there is no estimate although the records were read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
	/// Too few numbers are known to tell a thin region from an unreported one, or
	/// most of them are in one boxel.
	UnknownReporting,
	/// Too few neighbors have reports.
	FewNeighbors,
	/// The distribution has no end within the numbers that the model goes through.
	Unbounded,
}

/// An estimated number, with the interval that should have the truth in it four times out
/// of five.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Range {
	/// The mean of the distribution. Means of different boxels can be added.
	pub expected: f64,
	/// The 10% quantile: the truth should be lower one time in ten. Quantiles of
	/// different boxels cannot be added.
	pub low: u64,
	/// The 90% quantile: the truth should be higher one time in ten.
	pub high: u64,
}

/// How many systems of one boxel are not known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Estimate {
	/// Systems with a higher number than any known one, so without the gaps in the
	/// numbers below it.
	pub beyond_numbers: Range,
	/// The gaps and `beyond_numbers`: every system that is not known.
	pub additional: Range,
	/// How far to trust the numbers.
	pub confidence: Confidence,
	/// What the estimate goes by.
	pub evidence: Evidence,
}

/// How far to trust an estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
	/// There is enough evidence nearby, and the known numbers of the boxel fit in with
	/// it.
	Supported,
	/// Little evidence, or a known number that does not fit in with the neighbors.
	Low,
}

/// What an estimate goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Evidence {
	/// Neighbors in the galaxy that were read.
	pub neighbors: u32,
	/// Those with reports from their place, going by boxels of other sizes.
	pub used_neighbors: u32,
	/// How many completely reported neighbors the used ones are worth.
	pub complete_neighbors: f64,
	/// Numbers below the highest known one of their boxel, in the used neighbors.
	pub numbers: f64,
	/// The share of the systems of the used neighbors that is reported.
	pub reported_share: Option<f64>,
	/// Systems per boxel of this size around here, reported or not.
	pub systems_per_boxel: Option<f64>,
}

impl Area {
	pub(super) fn new(
		size: u8,
		low: [u16; 3],
		high: [u16; 3],
		sequences: impl IntoIterator<Item = (Cube, Sequence)>,
	) -> Self {
		let mut area = Self {
			size,
			low,
			high,
			own: BTreeMap::new(),
			parents: BTreeMap::new(),
			children: BTreeMap::new(),
			visited: BTreeSet::new(),
		};
		for (cube, sequence) in sequences {
			if sequence.known == 0 {
				continue;
			}
			if cube.size() == size {
				area.own.insert(cube, sequence);
			} else if cube.size() == size + 1 {
				area.parents.insert(cube.position(), sequence);
				area.visited.insert(cube.position());
			} else if cube.size() < size {
				let up = size - cube.size();
				let place = cube.position().map(|at| at >> up);
				let share = area.children.entry(place).or_default();
				share.add(sequence.share(), 1.0);
				area.visited.insert(place.map(|at| at >> 1));
			}
		}
		area
	}

	pub(super) fn sequence(&self, cube: Cube) -> Sequence {
		self.own.get(&cube).copied().unwrap_or_default()
	}

	/// The neighbors that exist and were read.
	pub(super) fn neighbors(&self, cube: Cube) -> impl Iterator<Item = Cube> {
		let (at, reach) = (cube.position(), reach(self.size));
		let range = |axis: usize| {
			at[axis].saturating_sub(reach[axis]).max(self.low[axis])
				..=at[axis].saturating_add(reach[axis]).min(self.high[axis])
		};
		let (ys, zs) = (range(1), range(2));
		range(0)
			.flat_map(move |x| {
				let zs = zs.clone();
				ys.clone()
					.flat_map(move |y| zs.clone().map(move |z| [x, y, z]))
			})
			.filter(move |&position| position != at)
			.filter_map(|position| Cube::new(self.size, position))
	}

	/// The share of the smaller boxels in the same place.
	fn inside(&self, cube: Cube) -> Share {
		self.children
			.get(&cube.position())
			.copied()
			.unwrap_or_default()
	}

	/// The share of the boxel one class up, of which this is an eighth.
	fn above(&self, cube: Cube) -> Share {
		self.parents
			.get(&cube.position().map(|at| at >> 1))
			.map_or_else(Share::default, |found| found.share())
	}

	pub(super) fn estimate(&self, cube: Cube) -> Outcome {
		let neighbors: Vec<_> = self.neighbors(cube).collect();
		// Whether a neighbor counts depends on the other classes alone. If its own
		// systems decided, neighbors without any would be left out, and the density
		// of thin regions would come out too high.
		let used: Vec<_> = neighbors
			.iter()
			.copied()
			.filter(|&neighbor| {
				self.visited
					.contains(&neighbor.position().map(|at| at >> 1))
			})
			.collect();
		let mut window = Share::default();
		let mut longest: f64 = 0.0;
		for &neighbor in &used {
			let own = self.sequence(neighbor).share();
			for (share, part) in [
				(own, 1.0),
				(self.inside(neighbor), 1.0),
				(self.above(neighbor), 0.125),
			] {
				window.add(share, part);
				longest = longest.max(share.numbers * part);
			}
		}
		let mut evidence = Evidence {
			neighbors: count(neighbors.len()),
			used_neighbors: count(used.len()),
			numbers: window.numbers,
			..Evidence::default()
		};
		let insufficient = |reason, evidence| Outcome::Insufficient { reason, evidence };
		// One address with a number that is out of line must not decide the share.
		if window.numbers < LEAST_NUMBERS || longest > window.numbers / 2.0 {
			return insufficient(Reason::UnknownReporting, evidence);
		}
		let shared = (window.known + 0.5) / (window.numbers + 1.0);
		evidence.reported_share = Some(shared);
		let local = |share: Share| (share.known + SHARED * shared) / (share.numbers + SHARED);
		let reports: Vec<_> = used
			.iter()
			.map(|&neighbor| {
				let own = self.sequence(neighbor);
				let mut share = own.share();
				share.add(self.inside(neighbor), 1.0);
				share.add(self.above(neighbor), 1.0);
				(own.known as f64, local(share))
			})
			.collect();
		evidence.complete_neighbors = reports.iter().map(|(_, share)| share).sum();
		if evidence.complete_neighbors < LEAST_EXPOSURE {
			return insufficient(Reason::FewNeighbors, evidence);
		}
		let (mean, spread) = density(&reports);
		let spread = spread + (1.0 - shared) / (shared * window.numbers);
		evidence.systems_per_boxel = Some(mean);

		let own = self.sequence(cube);
		let mut others = self.inside(cube);
		others.add(self.above(cube), 1.0);
		// No reports at all from a place say nothing about how many systems it has.
		let prior = (own.known > 0 || others.numbers > 0.0).then(|| {
			let strength = others.numbers.min(SHARED) + 2.0;
			let share = local(others);
			(strength * share, strength * (1.0 - share))
		});
		let Some(beyond) = beyond(own, mean, spread, prior) else {
			return insufficient(Reason::Unbounded, evidence);
		};
		let gaps = own.gaps();
		let is_low = evidence.complete_neighbors < GOOD_EXPOSURE
			|| window.numbers < GOOD_NUMBERS
			|| own.numbered() as f64 > MOST_TIMES * (mean + 1.0);
		Outcome::Estimated(Estimate {
			beyond_numbers: beyond,
			additional: Range {
				expected: beyond.expected + gaps as f64,
				low: beyond.low + gaps,
				high: beyond.high + gaps,
			},
			confidence: if is_low {
				Confidence::Low
			} else {
				Confidence::Supported
			},
			evidence,
		})
	}
}

fn count(length: usize) -> u32 {
	u32::try_from(length).unwrap_or(u32::MAX)
}

/// The mean number of systems per boxel, and the square of its relative error for
/// one boxel, from the known systems of each neighbor and the share they are.
fn density(reports: &[(f64, f64)]) -> (f64, f64) {
	let known = reports.iter().map(|(known, _)| known).sum::<f64>() + 0.5;
	let mean = known / reports.iter().map(|(_, share)| share).sum::<f64>();
	// How much more the neighbors differ from each other than chance explains.
	let (mut excess, mut scale) = (0.0, 0.0);
	for (known, share) in reports {
		let expected = mean * share;
		excess += (known - expected).powi(2) - expected;
		scale += expected.powi(2);
	}
	(mean, 1.0 / known + (excess / scale).max(0.0))
}

/// How many systems have a number above the known ones.
///
/// The number of systems in a boxel has a negative binomial distribution with this
/// mean and squared relative error. `prior` is the beta distribution of the share
/// that is reported here. Returns `None` if the distribution goes on for too long.
fn beyond(own: Sequence, mean: f64, spread: f64, prior: Option<(f64, f64)>) -> Option<Range> {
	let shape = 1.0 / spread;
	let odds = mean / (shape + mean);
	let (first, known) = (own.numbered() as f64, own.known as f64);
	let mut weights = vec![1.0_f64];
	let mut sum = 1.0;
	loop {
		let systems = first + (weights.len() - 1) as f64;
		let missed = prior.map_or(1.0, |(seen, unseen)| {
			(unseen + systems - known) / (seen + unseen + systems)
		});
		let ratio = (shape + systems) / (systems + 1.0) * odds * missed;
		let next = weights[weights.len() - 1] * ratio;
		if ratio < 1.0 && next / (1.0 - ratio) < 1e-9 * sum {
			break;
		}
		if weights.len() == MOST_STEPS || !next.is_finite() {
			return None;
		}
		weights.push(next);
		sum += next;
	}
	let quantile = |part: f64| {
		let mut below = 0.0;
		weights
			.iter()
			.position(|weight| {
				below += weight;
				below >= part * sum
			})
			.unwrap_or(weights.len() - 1) as u64
	};
	let expected = weights
		.iter()
		.enumerate()
		.map(|(more, weight)| more as f64 * weight)
		.sum::<f64>()
		/ sum;
	Some(Range {
		expected,
		low: quantile(0.1),
		high: quantile(0.9),
	})
}
