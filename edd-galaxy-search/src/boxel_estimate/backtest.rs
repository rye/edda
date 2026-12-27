//! Estimates for a made-up galaxy, where the truth is known.
//!
//! `cargo test -p edd-galaxy-search --lib boxel_estimate::backtest -- --nocapture`
//! prints the tables. The constants of the model were chosen with seeds 0 to 5,
//! which are not in [`SEEDS`].
#![expect(
	clippy::cast_precision_loss,
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "small made-up numbers"
)]
use super::model::{Area, Confidence, Estimate, Outcome, Sequence};
use edd_galaxy_model::address::{Cube, SystemAddress};
use std::collections::{BTreeMap, BTreeSet};

const SEEDS: std::ops::Range<u64> = 100..104;
const D: u8 = 3;
/// Boxels of 80 light-years along x, y and z: 1,280 by 640 by 1,280 light-years.
const EXTENT: [u16; 3] = [16, 8, 16];
/// Far from Sol, with the plane of the galaxy in the middle.
const FIRST: [u16; 3] = [608, 508, 400];

struct Random(u64);

impl Random {
	fn next(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut z = self.0;
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		z ^ (z >> 31)
	}

	fn unit(&mut self) -> f64 {
		(self.next() >> 11) as f64 / (1_u64 << 53) as f64
	}

	fn poisson(&mut self, mean: f64) -> u64 {
		let (mut count, mut left) = (0, (-mean).exp());
		let mut term = left;
		let at = self.unit();
		while left < at && count < 10_000 {
			count += 1;
			term *= mean / count as f64;
			left += term;
		}
		count
	}

	fn normal(&mut self) -> f64 {
		(-2.0 * (1.0 - self.unit()).ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
	}
}

struct System {
	address: SystemAddress,
	at: [f64; 3],
}

#[derive(Clone, Copy, Default)]
struct World {
	/// Mean systems per class d boxel in the plane: at low x, and at high x.
	dense: f64,
	sparse: f64,
	/// Each class is reported so many times as often as the one below it.
	class_bias: f64,
	/// Everything is reported until the test takes some of it away.
	is_complete: bool,
}

const WORLD: World = World {
	dense: 14.0,
	sparse: 0.8,
	class_bias: 1.0,
	is_complete: false,
};

struct Population {
	systems: Vec<System>,
	truth: BTreeMap<Cube, u64>,
}

fn middle(cube: Cube) -> [f64; 3] {
	cube.corner_ly().map(|low| low + cube.edge_ly() / 2.0)
}

fn cubes(size: u8) -> impl Iterator<Item = Cube> {
	let scale = |at: u16| {
		if size <= D {
			at << (D - size)
		} else {
			at >> (size - D)
		}
	};
	let (low, high) = (
		FIRST.map(scale),
		std::array::from_fn(|i| scale(FIRST[i] + EXTENT[i])),
	);
	let high: [u16; 3] = high;
	(low[0]..high[0]).flat_map(move |x| {
		(low[1]..high[1])
			.flat_map(move |y| (low[2]..high[2]).filter_map(move |z| Cube::new(size, [x, y, z])))
	})
}

/// The cube of a size that a place is in.
fn place(size: u8, at: [f64; 3]) -> [u16; 3] {
	let first = Cube::new(size, [0; 3]).unwrap();
	std::array::from_fn(|axis| ((at[axis] - first.corner_ly()[axis]) / first.edge_ly()) as u16)
}

fn low_corner() -> [f64; 3] {
	Cube::new(D, FIRST).unwrap().corner_ly()
}

impl Population {
	fn new(world: World, random: &mut Random) -> Self {
		// A share of the systems in each class, and it changes with the height.
		let shares = [
			(1, 0.09, 260.0),
			(2, 0.35, 230.0),
			(3, 1.0, 220.0),
			(4, 1.6, 180.0),
		];
		let mut systems = Vec::new();
		let mut truth = BTreeMap::new();
		for (size, share, scale_height) in shares {
			for cube in cubes(size) {
				let at = middle(cube);
				let across = (at[0] - low_corner()[0]) / 1_280.0;
				let slope = 1.0 / (1.0 + (-(across - 0.5) * 14.0).exp());
				let plane = world.dense * (1.0 - slope) + world.sparse * slope;
				let height = (-(at[1] + 21.0).abs() / scale_height).exp();
				// Boxels differ by more than chance.
				let clump = (0.3 * random.normal() - 0.045).exp();
				let count = random.poisson(plane * share * height * clump);
				if size == D {
					truth.insert(cube, count);
				}
				for number in 0..count {
					let at = cube
						.corner_ly()
						.map(|low| low + random.unit() * cube.edge_ly());
					let address = SystemAddress::from_parts(cube, number).unwrap();
					systems.push(System { address, at });
				}
			}
		}
		Self { systems, truth }
	}
}

/// Where commanders went: a part of every cube of 320 light-years, almost all along
/// three routes, and nothing in a few balls.
struct Reporting {
	blocks: BTreeMap<[u16; 3], f64>,
	/// Middles of balls that nobody has been to.
	unvisited: Vec<[f64; 3]>,
	/// Routes along z by x and y, and how steep they are.
	routes: Vec<[f64; 3]>,
}

impl Reporting {
	fn new(random: &mut Random) -> Self {
		let blocks = cubes(5)
			.map(|cube| (cube.position(), 0.08 + 0.6 * random.unit()))
			.collect();
		let unvisited = (0..30)
			.map(|_| {
				let [x, y, z] = low_corner();
				[(x, 1_280.0), (y, 640.0), (z, 1_280.0)]
					.map(|(low, edge)| low + random.unit() * edge)
			})
			.collect();
		let routes = (0..3)
			.map(|_| {
				[
					random.unit() * 1_280.0,
					(random.unit() - 0.5) * 200.0,
					random.unit() - 0.5,
				]
			})
			.collect();
		Self {
			blocks,
			unvisited,
			routes,
		}
	}

	fn is_on_route(&self, at: [f64; 3], within: f64) -> bool {
		let low = low_corner();
		self.routes.iter().any(|[x, y, steep]| {
			let along = at[2] - low[2];
			(at[0] - low[0] - x - steep * along).hypot(at[1] - y) < within
		})
	}

	fn chance(&self, system: &System, world: World) -> f64 {
		if world.is_complete {
			return 1.0;
		}
		if self.is_on_route(system.at, 30.0) {
			return 0.9;
		}
		let is_near = |middle: &[f64; 3]| {
			(0..3)
				.map(|axis| (system.at[axis] - middle[axis]).powi(2))
				.sum::<f64>()
				< 100.0_f64.powi(2)
		};
		if self.unvisited.iter().any(is_near) {
			return 0.0;
		}
		let larger = i32::from(system.address.cube().size()) - i32::from(D);
		let bias = world.class_bias.powi(larger);
		(self
			.blocks
			.get(&place(5, system.at))
			.copied()
			.unwrap_or(0.0)
			* bias)
			.min(1.0)
	}
}

/// What the estimator gets to see.
fn sequences<'a>(systems: impl Iterator<Item = &'a System>) -> BTreeMap<Cube, Sequence> {
	let mut found: BTreeMap<Cube, Sequence> = BTreeMap::new();
	for system in systems {
		let (cube, number) = system.address.parts();
		let sequence = found.entry(cube).or_default();
		sequence.known += 1;
		sequence.highest = sequence.highest.max(number);
	}
	found
}

fn area(sequences: &BTreeMap<Cube, Sequence>) -> Area {
	let high = std::array::from_fn(|axis| FIRST[axis] + EXTENT[axis] - 1);
	Area::new(
		D,
		FIRST,
		high,
		sequences.iter().map(|(&cube, &found)| (cube, found)),
	)
}

/// The mean of something over the neighbors that the estimator uses too.
fn around(area: &Area, cube: Cube, value: impl Fn(Sequence) -> u64) -> f64 {
	let near: Vec<_> = area
		.neighbors(cube)
		.map(|at| value(area.sequence(at)))
		.collect();
	near.iter().sum::<u64>() as f64 / near.len() as f64
}

/// As many systems as the neighbors have reports of.
fn baseline(area: &Area, cube: Cube) -> f64 {
	(around(area, cube, |found| found.known) - area.sequence(cube).known as f64).max(0.0)
}

/// As many as the highest numbers of the neighbors say, or the boxel's own.
fn numbers(area: &Area, cube: Cube) -> f64 {
	let own = area.sequence(cube);
	around(area, cube, Sequence::numbered).max(own.numbered() as f64) - own.known as f64
}

/// The estimate, corrected by how many smaller boxels' numbers there are in this
/// place against the neighbors: a mix of stars that says more than one class.
fn mixed(area: &Area, small: &BTreeMap<[u16; 3], u64>, cube: Cube, estimate: Estimate) -> f64 {
	let of = |cube: Cube| small.get(&cube.position()).copied().unwrap_or(0) as f64;
	let near: Vec<_> = area.neighbors(cube).map(of).collect();
	let factor = match of(cube) {
		0.0 => 1.0,
		here => (here + 10.0) / (near.iter().sum::<f64>() / near.len() as f64 + 10.0),
	};
	area.sequence(cube).gaps() as f64 + estimate.beyond_numbers.expected * factor
}

/// What the test took away from a boxel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mask {
	/// Every report in a cube of 160 light-years.
	Cube,
	/// Every report within 50 light-years of a line.
	Corridor,
	/// The upper half of the numbers.
	Numbers,
	Nothing,
}

/// One boxel with the truth and every guess.
#[derive(Clone, Copy)]
struct Case {
	missing: f64,
	/// Systems that somebody reported and the test took away.
	taken: f64,
	mask: Mask,
	is_dense: bool,
	is_near_route: bool,
	baseline: f64,
	numbers: f64,
	mixed: f64,
	estimate: Option<Estimate>,
}

fn run(world: World) -> Vec<Case> {
	std::thread::scope(|scope| {
		let seeds: Vec<_> = SEEDS
			.map(|seed| scope.spawn(move || run_one(world, seed)))
			.collect();
		seeds
			.into_iter()
			.flat_map(|cases| cases.join().unwrap())
			.collect()
	})
}

fn run_one(world: World, seed: u64) -> Vec<Case> {
	let random = &mut Random(seed.wrapping_mul(7_919) + 1);
	let population = Population::new(world, random);
	let reporting = Reporting::new(random);
	let held: BTreeSet<[u16; 3]> = cubes(4)
		.map(Cube::position)
		.filter(|_| random.unit() < 0.08)
		.collect();
	let cut: BTreeSet<Cube> = cubes(D).filter(|_| random.unit() < 0.08).collect();
	let line = [random.unit() * 1_280.0, (random.unit() - 0.5) * 160.0];
	let distance = |at: [f64; 3]| (at[0] - low_corner()[0] - line[0]).hypot(at[1] - line[1]);
	let is_seen = |system: &System| {
		let (cube, number) = system.address.parts();
		let is_cut = cut.contains(&cube) && number >= population.truth[&cube] / 2;
		!held.contains(&place(4, system.at)) && distance(system.at) >= 50.0 && !is_cut
	};
	let reported: Vec<_> = population
		.systems
		.iter()
		.filter(|system| random.unit() < reporting.chance(system, world))
		.collect();
	let before = sequences(reported.iter().copied());
	let left = sequences(reported.into_iter().filter(|system| is_seen(system)));
	let mut small: BTreeMap<[u16; 3], u64> = BTreeMap::new();
	for (cube, sequence) in left.iter().filter(|(cube, _)| cube.size() < D) {
		let place = cube.position().map(|at| at >> (D - cube.size()));
		*small.entry(place).or_default() += sequence.numbered();
	}
	let area = area(&left);
	population
		.truth
		.iter()
		.map(|(&cube, &systems)| {
			let known = area.sequence(cube).known;
			let estimate = match area.estimate(cube) {
				Outcome::Estimated(estimate) => Some(estimate),
				_ => None,
			};
			Case {
				missing: (systems - known) as f64,
				taken: before.get(&cube).map_or(0, |found| found.known - known) as f64,
				mask: if held.contains(&cube.position().map(|at| at >> 1)) {
					Mask::Cube
				} else if distance(middle(cube)) < 50.0 {
					Mask::Corridor
				} else if cut.contains(&cube) {
					Mask::Numbers
				} else {
					Mask::Nothing
				},
				is_dense: cube.position()[0] < FIRST[0] + EXTENT[0] / 2,
				is_near_route: reporting.is_on_route(middle(cube), 70.0),
				baseline: baseline(&area, cube),
				numbers: numbers(&area, cube),
				mixed: estimate.map_or(0.0, |estimate| mixed(&area, &small, cube, estimate)),
				estimate,
			}
		})
		.collect()
}

#[derive(Clone, Copy, Debug)]
struct Score {
	/// The mean difference from the truth, without and with its sign.
	error: f64,
	bias: f64,
	/// The share of all missing systems that is in the tenth of the boxels with
	/// the highest guesses.
	yielded: f64,
}

type Value = fn(&Case) -> f64;
const BASELINE: Value = |case| case.baseline;
const NUMBERS: Value = |case| case.numbers;
const MIXED: Value = |case| case.mixed;
const MODEL: Value = |case| case.estimate.map_or(0.0, |found| found.additional.expected);
const MISSING: Value = |case| case.missing;

fn score(cases: &[Case], guess: Value, truth: Value) -> Score {
	let mean =
		|value: &dyn Fn(&Case) -> f64| cases.iter().map(value).sum::<f64>() / cases.len() as f64;
	let mut order: Vec<_> = cases.iter().collect();
	order.sort_by(|a, b| guess(b).total_cmp(&guess(a)));
	let first: f64 = order[..cases.len() / 10]
		.iter()
		.map(|case| truth(case))
		.sum();
	Score {
		error: mean(&|case| (guess(case) - truth(case)).abs()),
		bias: mean(&|case| guess(case) - truth(case)),
		yielded: first / (mean(&truth) * cases.len() as f64).max(1.0),
	}
}

/// How often the truth is in the interval.
fn inside(cases: &[Case]) -> f64 {
	let ranges = cases
		.iter()
		.filter_map(|case| Some((case.estimate?.additional, case.missing)));
	let hits =
		ranges.filter(|(range, missing)| (range.low as f64..=range.high as f64).contains(missing));
	hits.count() as f64 / cases.len() as f64
}

/// The boxels of a group that have an estimate, after printing how they do.
fn group(name: &str, cases: &[Case], pick: impl Fn(&Case) -> bool) -> Vec<Case> {
	let all: Vec<_> = cases.iter().copied().filter(pick).collect();
	let (some, none): (Vec<_>, Vec<_>) = all.iter().partition(|case| case.estimate.is_some());
	let mean =
		|cases: &[Case]| cases.iter().map(MISSING).sum::<f64>() / (cases.len() as f64).max(1.0);
	println!(
		"{name}: {} estimated with {:.2} missing, {} not with {:.2}, inside {:.0}%",
		some.len(),
		mean(&some),
		none.len(),
		mean(&none),
		100.0 * inside(&some)
	);
	for (guess, value) in [
		("baseline", BASELINE),
		("numbers", NUMBERS),
		("mixed", MIXED),
		("model", MODEL),
	] {
		let Score {
			error,
			bias,
			yielded,
		} = score(&some, value, MISSING);
		println!(
			"\t{guess:9} error {error:.2} bias {bias:+.2} yield {:.0}%",
			100.0 * yielded
		);
	}
	some
}

#[test]
fn unevenly_reported_regions_are_estimated_better_than_by_the_baseline() {
	let cases = run(WORLD);
	let all = group("all", &cases, |_| true);
	let cubes = group("masked cubes", &cases, |case| case.mask == Mask::Cube);
	let corridor = group("masked corridor", &cases, |case| {
		case.mask == Mask::Corridor
	});
	let numbers = group("masked numbers", &cases, |case| case.mask == Mask::Numbers);
	let dense = group("masked cubes, dense", &cases, |c| {
		c.mask == Mask::Cube && c.is_dense
	});
	let sparse = group("masked cubes, sparse", &cases, |c| {
		c.mask == Mask::Cube && !c.is_dense
	});
	group("near a route", &cases, |case| {
		case.is_near_route && case.mask == Mask::Nothing
	});
	for confidence in [Confidence::Supported, Confidence::Low] {
		group(&format!("{confidence:?}"), &cases, |case| {
			case.estimate
				.is_some_and(|found| found.confidence == confidence)
		});
	}
	for cases in [&all, &cubes, &corridor, &numbers, &dense] {
		let model = score(cases, MODEL, MISSING);
		let baseline = score(cases, BASELINE, MISSING);
		assert!(model.error < 0.9 * baseline.error, "{model:?} {baseline:?}");
		assert!(
			model.bias.abs() < baseline.bias.abs(),
			"{model:?} {baseline:?}"
		);
	}
	for cases in [&all, &cubes, &corridor, &dense, &sparse] {
		assert!(inside(cases) >= 0.8, "{}", inside(cases));
	}
	// The model takes the known numbers for a fair sample. If only low ones are
	// known, it guesses too few, and its interval is too narrow.
	assert!(score(&numbers, MODEL, MISSING).bias < 0.0);
	assert!(
		(0.6..0.8).contains(&inside(&numbers)),
		"{}",
		inside(&numbers)
	);
	let (model, baseline) = (score(&all, MODEL, MISSING), score(&all, BASELINE, MISSING));
	assert!(
		model.yielded > 1.2 * baseline.yielded,
		"{model:?} {baseline:?}"
	);
	// Without any report in the boxel, a dense region still differs from a thin one.
	let mean = |cases: &[Case]| cases.iter().map(MODEL).sum::<f64>() / cases.len() as f64;
	assert!(mean(&dense) > 3.0 * mean(&sparse));

	// Against reports that were taken away the baseline looks better, because it
	// guesses reports. So real reports cannot show which one finds more systems.
	let taken: Value = |case| case.taken;
	let (model, baseline) = (score(&cubes, MODEL, taken), score(&cubes, BASELINE, taken));
	println!("masked cubes against reports: baseline {baseline:.2?} model {model:.2?}");
	assert!(baseline.error < model.error);
}

#[test]
fn a_completely_reported_region_has_little_missing() {
	let cases = run(World {
		is_complete: true,
		..WORLD
	});
	group("masked cubes", &cases, |case| case.mask == Mask::Cube);
	let known = group("complete", &cases, |case| {
		case.mask == Mask::Nothing && case.taken == 0.0
	});
	let model = score(&known, MODEL, MISSING);
	assert!(model.error < 0.3, "{model:?}");
}

/// The model takes the share that is reported to be the same for all classes.
#[test]
fn reports_that_prefer_large_classes_do_not_ruin_the_estimates() {
	let cases = run(World {
		class_bias: 1.6,
		..WORLD
	});
	let all = group("all", &cases, |_| true);
	let (model, baseline) = (score(&all, MODEL, MISSING), score(&all, BASELINE, MISSING));
	assert!(model.error < baseline.error, "{model:?} {baseline:?}");
	assert!(inside(&all) >= 0.8);
}
