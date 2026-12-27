//! The fewest jumps between systems that were read before. It knows no database.
//!
//! The search goes jump by jump: all systems that one jump reaches, then all that a
//! second one reaches from those, and so on. A system that was reached in the best
//! state it can have leaves the grid, so no later jump looks at it again.
use super::RouteRules;
use std::{
	collections::HashSet,
	ops::Range,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Instant,
};

/// A system as it was read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Star {
	pub address: i64,
	pub at: [f32; 3],
	/// 0 if nobody reported it.
	pub class: i16,
}

/// What the class of an arrival star means for a route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
	Fuel,
	Neutron,
	WhiteDwarf,
	Other,
}

impl Kind {
	/// Players report that ships can scoop at stars of class O, B, A, F, G, K and M
	/// and at their giants. The dashboard's expedition planner has the same list.
	const fn of(class: i16) -> Self {
		match class {
			1..=7 | 11..=17 => Self::Fuel,
			60 => Self::Neutron,
			40..=54 => Self::WhiteDwarf,
			_ => Self::Other,
		}
	}
}

/// Whether ships can scoop fuel at an arrival star. Nothing if its class is unknown.
pub(super) fn is_scoopable(class: i16) -> Option<bool> {
	(class != 0).then(|| Kind::of(class) == Kind::Fuel)
}

impl Star {
	/// How many times farther a jump from here goes.
	pub(super) fn boost(&self, rules: &RouteRules) -> f64 {
		match Kind::of(self.class) {
			Kind::Neutron if rules.neutron_boost => 4.0,
			Kind::WhiteDwarf if rules.white_dwarf_boost => 1.5,
			_ => 1.0,
		}
	}

	fn is_avoided(&self, rules: &RouteRules) -> bool {
		rules.avoid_remnants && matches!(Kind::of(self.class), Kind::Neutron | Kind::WhiteDwarf)
	}

	/// Jumps since the last fuel star after a jump to here.
	pub(super) fn used_after(&self, used: u8, tank: u8) -> u8 {
		if tank == ENDLESS || Kind::of(self.class) == Kind::Fuel {
			0
		} else {
			used + 1
		}
	}

	pub(super) fn distance(&self, other: &Self) -> f64 {
		square(self.at, other.at).sqrt()
	}
}

fn square(a: [f32; 3], b: [f32; 3]) -> f64 {
	a.into_iter()
		.zip(b)
		.map(|(a, b)| (f64::from(a) - f64::from(b)).powi(2))
		.sum()
}

/// A tank that never ends.
pub(super) const ENDLESS: u8 = u8::MAX;
/// Not reached yet.
const NEVER: u8 = u8::MAX;

/// When a search has to end, because the time is up or nobody waits for it any more.
#[derive(Clone)]
pub(super) struct Deadline {
	pub end: Instant,
	pub is_given_up: Arc<AtomicBool>,
}

impl Deadline {
	pub(super) fn is_over(&self) -> bool {
		self.is_given_up.load(Ordering::Relaxed) || Instant::now() >= self.end
	}
}

/// Systems that jumps can connect.
pub(super) struct Graph {
	/// The named stops first, then every other system that a route may pass.
	stars: Vec<Star>,
	stops: usize,
	rules: RouteRules,
	grid: Grid,
}

/// Where a search begins and what it may do.
pub(super) struct Task {
	pub from: usize,
	/// The stops to reach. The search ends when it has them all.
	pub wanted: Range<usize>,
	/// Jumps that a full tank lasts, or [`ENDLESS`].
	pub tank: u8,
	/// Jumps since the last fuel star at the beginning.
	pub used: u8,
	/// Whether the ship has to be able to jump on from a wanted stop.
	pub goes_on: bool,
	/// The range of the first jump without a boost.
	pub first_range: f64,
	pub most_jumps: u16,
	pub deadline: Deadline,
}

/// One system that a jump reached.
#[derive(Clone, Copy, Debug)]
struct Visit {
	star: u32,
	/// Jumps since the last fuel star.
	used: u8,
	/// Its place in the layer before.
	from: u32,
}

/// Everything that a search reached.
pub(super) struct Reached {
	/// What each jump reached first. The first layer has only the start.
	layers: Vec<Vec<Visit>>,
	/// Jumps to each wanted stop.
	pub jumps: Vec<Option<u16>>,
	/// Whether the time was up.
	pub is_late: bool,
}

/// A route through a graph.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Path {
	pub stars: Vec<Star>,
	pub distance: f64,
	/// Jumps since the last fuel star at its end.
	pub used: u8,
}

impl Path {
	/// A route without anything on the way.
	pub(super) fn direct(stars: Vec<Star>, used: u8, tank: u8) -> Self {
		let jumps = stars.windows(2);
		Self {
			distance: jumps.map(|jump| jump[0].distance(&jump[1])).sum(),
			used: stars[1..]
				.iter()
				.fold(used, |used, star| star.used_after(used, tank)),
			stars,
		}
	}

	pub(super) fn jumps(&self) -> usize {
		self.stars.len() - 1
	}
}

impl Graph {
	/// `axis` is the line that most systems are near. It only decides how the grid lies.
	pub(super) fn new(
		stops: &[Star],
		others: impl IntoIterator<Item = Star>,
		rules: &RouteRules,
		axis: [f64; 3],
	) -> Self {
		let named: HashSet<i64> = stops.iter().map(|star| star.address).collect();
		let mut stars = stops.to_vec();
		stars.extend(others.into_iter().filter(|star| {
			!named.contains(&star.address) && (!star.is_avoided(rules) || star.boost(rules) > 1.0)
		}));
		let grid = Grid::new(&stars, axis, rules.jump_range_ly / 2.0);
		Self {
			stars,
			stops: stops.len(),
			rules: rules.clone(),
			grid,
		}
	}

	/// The longest jump that leaves a system, and the distance that a jump from there
	/// has to exceed, if there is one.
	fn reach(&self, star: usize, range: f64, is_start: bool) -> (Option<f64>, f64) {
		let star = &self.stars[star];
		// An avoided star is worth a stop only for its boost.
		let least = (star.is_avoided(&self.rules) && !is_start).then_some(range);
		(least, range * star.boost(&self.rules))
	}

	/// The fewest jumps since a fuel star with which a system is reached already before
	/// a search begins. A later visit is worth something only with fewer.
	fn best_at_start(&self, task: &Task) -> u8 {
		if task.first_range < self.rules.jump_range_ly {
			// Coming back pays, because the next jump from there goes farther.
			NEVER
		} else {
			task.used
		}
	}

	pub(super) fn search(&self, task: &Task) -> Reached {
		let mut open = self.grid.open.clone();
		let mut best = vec![NEVER; self.stars.len()];
		best[task.from] = self.best_at_start(task);
		let mut reached = Reached {
			layers: vec![vec![Visit {
				star: index(task.from),
				used: task.used,
				from: 0,
			}]],
			jumps: task
				.wanted
				.clone()
				.map(|stop| (stop == task.from).then_some(0))
				.collect(),
			is_late: false,
		};
		let mut missing = reached.jumps.iter().filter(|jumps| jumps.is_none()).count();
		for jumps in 1..=task.most_jumps {
			let mut next: Vec<Visit> = Vec::new();
			let is_start = jumps == 1;
			let range = if is_start {
				task.first_range
			} else {
				self.rules.jump_range_ly
			};
			let frontier = &reached.layers[reached.layers.len() - 1];
			for (place, visit) in frontier.iter().enumerate() {
				if place % 64 == 0 && task.deadline.is_over() {
					reached.is_late = true;
					return reached;
				}
				let star = visit.star as usize;
				if visit.used >= task.tank {
					continue;
				}
				let (least, most) = self.reach(star, range, is_start);
				let at = self.stars[star].at;
				self.grid.near(at, most, |cell| {
					let mut place_in_cell = self.grid.starts[cell] as usize;
					let mut end = place_in_cell + open.left[cell] as usize;
					while place_in_cell < end {
						let other = open.stars[place_in_cell] as usize;
						let square = square(at, self.stars[other].at);
						let used = self.stars[other].used_after(visit.used, task.tank);
						let is_wanted = task.wanted.contains(&other);
						// Two systems can have the same position. A jump between them is
						// like any other short one.
						let is_near = square <= most * most
							&& other != star && least.is_none_or(|least| square > least * least)
							// With an empty tank only the end of a leg is worth reaching.
							&& (used < task.tank || (is_wanted && !task.goes_on));
						if is_near && used < best[other] {
							if is_wanted {
								let first = &mut reached.jumps[other - task.wanted.start];
								if first.is_none() {
									*first = Some(jumps);
									missing -= 1;
								}
							}
							best[other] = used;
							next.push(Visit {
								star: index(other),
								used,
								from: index(place),
							});
						}
						if best[other] <= self.stars[other].used_after(0, task.tank) {
							end -= 1;
							open.stars.swap(place_in_cell, end);
							open.left[cell] -= 1;
						} else {
							place_in_cell += 1;
						}
					}
				});
			}
			if next.is_empty() {
				break;
			}
			// Another jump of the same layer can have come to a system with more fuel.
			next.retain(|visit| visit.used <= best[visit.star as usize]);
			reached.layers.push(next);
			if missing == 0 {
				break;
			}
		}
		reached
	}

	/// The shortest route of a search that ended with its one wanted stop, or nothing
	/// if it is not there. Without enough time it is any route with as few jumps.
	pub(super) fn path(&self, task: &Task, reached: &Reached) -> Option<Path> {
		let goal = task.wanted.start;
		let last = reached.layers.last()?;
		let (place, arrival) = last
			.iter()
			.enumerate()
			.filter(|(_, visit)| visit.star as usize == goal)
			.min_by_key(|(_, visit)| visit.used)?;
		let mut stars = vec![goal];
		let mut place_before = arrival.from as usize;
		for layer in reached.layers[..reached.layers.len() - 1].iter().rev() {
			stars.push(layer[place_before].star as usize);
			place_before = layer[place_before].from as usize;
		}
		stars.reverse();
		let length = |stars: &[usize]| {
			stars
				.windows(2)
				.map(|jump| self.stars[jump[0]].distance(&self.stars[jump[1]]))
				.sum::<f64>()
		};
		if let Some(shorter) = self.shorter(task, reached, place, length(&stars)) {
			stars = shorter;
		}
		let stars = stars.into_iter().map(|star| self.stars[star]).collect();
		Some(Path::direct(stars, task.used, task.tank))
	}

	/// The shortest route through the layers to one arrival, if it is shorter than
	/// `most` and the time is enough to look at all of them.
	fn shorter(
		&self,
		task: &Task,
		reached: &Reached,
		arrival: usize,
		most: f64,
	) -> Option<Vec<usize>> {
		struct Onward {
			visit: Visit,
			/// Light-years from here to the end.
			left: f64,
			/// Its place among those of the next layer.
			next: usize,
		}
		let (last, before) = reached.layers.split_last()?;
		let mut goal = last[arrival];
		if !task.goes_on {
			// The tank may be empty in the end.
			goal.used = task.tank;
		}
		let start = &self.stars[task.from];
		let mut onward: Vec<Vec<Onward>> = vec![vec![Onward {
			visit: goal,
			left: 0.0,
			next: 0,
		}]];
		for (jumps, layer) in before.iter().enumerate().rev() {
			let range = if jumps == 0 {
				task.first_range
			} else {
				self.rules.jump_range_ly
			};
			let nexts = &onward[onward.len() - 1];
			let mut found = Vec::new();
			for (place, &visit) in layer.iter().enumerate() {
				if place % 64 == 0 && task.deadline.is_over() {
					return None;
				}
				let star = &self.stars[visit.star as usize];
				let from_start = start.distance(star);
				if visit.used >= task.tank
					|| from_start + star.distance(&self.stars[goal.star as usize]) > most
				{
					continue;
				}
				let (exceeded, longest) = self.reach(visit.star as usize, range, jumps == 0);
				let mut best: Option<(f64, usize)> = None;
				for (place, next) in nexts.iter().enumerate() {
					let square = square(star.at, self.stars[next.visit.star as usize].at);
					if square > longest * longest
						|| visit.star == next.visit.star
						|| exceeded.is_some_and(|range| square <= range * range)
						|| self.stars[next.visit.star as usize].used_after(visit.used, task.tank)
							> next.visit.used
					{
						continue;
					}
					let left = square.sqrt() + next.left;
					if best.is_none_or(|(shortest, _)| left < shortest) {
						best = Some((left, place));
					}
				}
				if let Some((left, next)) = best
					&& from_start + left <= most
				{
					found.push(Onward { visit, left, next });
				}
			}
			onward.push(found);
		}
		let mut route = Vec::with_capacity(onward.len());
		let mut place = 0;
		for layer in onward.iter().rev() {
			let stop = layer.get(place)?;
			route.push(stop.visit.star as usize);
			place = stop.next;
		}
		Some(route)
	}

	/// The system that a search reached nearest to a stop, and how many jumps it took.
	pub(super) fn nearest(&self, reached: &Reached, stop: usize) -> Option<(Star, usize)> {
		let stop = self.stars[stop];
		let all = reached.layers.iter().enumerate();
		all.flat_map(|(jumps, layer)| layer.iter().map(move |visit| (visit.star, jumps)))
			.map(|(star, jumps)| (self.stars[star as usize], jumps))
			.min_by(|a, b| a.0.distance(&stop).total_cmp(&b.0.distance(&stop)))
	}

	/// How far a search could have jumped away from what `distance` measures, at most.
	/// If every system up to there was in the graph, more systems would not help.
	pub(super) fn farthest(
		&self,
		task: &Task,
		reached: &Reached,
		distance: impl Fn([f32; 3]) -> f64,
	) -> f64 {
		let all = reached.layers.iter().enumerate();
		all.flat_map(|(jumps, layer)| layer.iter().map(move |visit| (jumps, visit.star as usize)))
			.map(|(jumps, star)| {
				let range = if jumps == 0 {
					task.first_range
				} else {
					self.rules.jump_range_ly
				};
				distance(self.stars[star].at) + self.reach(star, range, jumps == 0).1
			})
			.fold(0.0, f64::max)
	}

	/// Whether a search reached anything within some light-years of a stop.
	pub(super) fn came_near(&self, reached: &Reached, stop: usize, distance: f64) -> bool {
		let stop = self.stars[stop];
		reached
			.layers
			.iter()
			.flatten()
			.any(|visit| self.stars[visit.star as usize].distance(&stop) <= distance)
	}

	/// How many of the systems are named stops.
	pub(super) fn stops(&self) -> usize {
		self.stops
	}
}

fn index(at: usize) -> u32 {
	u32::try_from(at).unwrap_or(u32::MAX)
}

/// The systems sorted into cubes, so that a jump only looks at those around it.
struct Grid {
	/// Three directions at right angles, the first along the route.
	axes: [[f64; 3]; 3],
	low: [f64; 3],
	edge: f64,
	size: [usize; 3],
	/// Where the systems of each cube begin.
	starts: Vec<u32>,
	open: Open,
}

/// The systems that a search can still reach.
#[derive(Clone)]
struct Open {
	/// By cube, in each those that are left first.
	stars: Vec<u32>,
	left: Vec<u32>,
}

/// More cubes than this cost more to look at than the systems in them.
const MOST_CUBES: f64 = 500_000.0;

impl Grid {
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		clippy::cast_precision_loss,
		reason = "there are fewer than a million cubes"
	)]
	fn new(stars: &[Star], axis: [f64; 3], edge: f64) -> Self {
		let mut grid = Self {
			axes: axes(axis),
			low: [f64::INFINITY; 3],
			edge,
			size: [1; 3],
			starts: Vec::new(),
			open: Open {
				stars: vec![0; stars.len()],
				left: Vec::new(),
			},
		};
		let places: Vec<[f64; 3]> = stars.iter().map(|star| grid.turn(star.at)).collect();
		let mut high = [f64::NEG_INFINITY; 3];
		for place in &places {
			for axis in 0..3 {
				grid.low[axis] = grid.low[axis].min(place[axis]);
				high[axis] = high[axis].max(place[axis]);
			}
		}
		if stars.is_empty() {
			return grid;
		}
		loop {
			grid.size = std::array::from_fn(|axis| {
				((high[axis] - grid.low[axis]) / grid.edge) as usize + 1
			});
			if grid.size.iter().map(|&size| size as f64).product::<f64>() <= MOST_CUBES {
				break;
			}
			grid.edge *= 1.3;
		}
		let cubes: Vec<usize> = places.iter().map(|place| grid.cube(place)).collect();
		let count = grid.size.iter().product();
		grid.open.left = vec![0; count];
		for &cube in &cubes {
			grid.open.left[cube] += 1;
		}
		let mut sum = 0;
		grid.starts = grid
			.open
			.left
			.iter()
			.map(|&count| {
				sum += count;
				sum - count
			})
			.collect();
		let mut next = grid.starts.clone();
		for (star, cube) in cubes.into_iter().enumerate() {
			grid.open.stars[next[cube] as usize] = index(star);
			next[cube] += 1;
		}
		grid
	}

	fn turn(&self, at: [f32; 3]) -> [f64; 3] {
		self.axes.map(|axis| {
			axis.iter()
				.zip(at)
				.map(|(part, at)| part * f64::from(at))
				.sum()
		})
	}

	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "every place is above the lowest"
	)]
	fn cube(&self, place: &[f64; 3]) -> usize {
		let [x, y, z] = std::array::from_fn(|axis| {
			(((place[axis] - self.low[axis]) / self.edge) as usize).min(self.size[axis] - 1)
		});
		(x * self.size[1] + y) * self.size[2] + z
	}

	/// Calls `look` with every cube that has a place within the distance.
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		clippy::cast_precision_loss,
		reason = "there are fewer than a million cubes"
	)]
	fn near(&self, at: [f32; 3], distance: f64, mut look: impl FnMut(usize)) {
		// Turning a place rounds it.
		let distance = distance + 0.01;
		let at: [f64; 3] = {
			let turned = self.turn(at);
			std::array::from_fn(|axis| turned[axis] - self.low[axis])
		};
		let range = |axis: usize| {
			let low = ((at[axis] - distance) / self.edge).max(0.0) as usize;
			let high = ((at[axis] + distance) / self.edge).max(0.0) as usize;
			low..(high + 1).min(self.size[axis])
		};
		let gap = |axis: usize, cube: usize| {
			let low = cube as f64 * self.edge;
			(low - at[axis])
				.max(at[axis] - low - self.edge)
				.max(0.0)
				.powi(2)
		};
		let most = distance * distance;
		for x in range(0) {
			let gap_x = gap(0, x);
			for y in range(1) {
				let gap_y = gap_x + gap(1, y);
				if gap_y > most {
					continue;
				}
				for z in range(2) {
					if gap_y + gap(2, z) <= most {
						look((x * self.size[1] + y) * self.size[2] + z);
					}
				}
			}
		}
	}
}

/// Three directions at right angles, of which the first is along `axis`.
fn axes(axis: [f64; 3]) -> [[f64; 3]; 3] {
	let unit = |of: [f64; 3]| {
		let length = of.iter().map(|part| part * part).sum::<f64>().sqrt();
		of.map(|part| part / length)
	};
	let cross = |a: [f64; 3], b: [f64; 3]| {
		[
			a[1] * b[2] - a[2] * b[1],
			a[2] * b[0] - a[0] * b[2],
			a[0] * b[1] - a[1] * b[0],
		]
	};
	if axis.iter().all(|part| part.abs() < 1e-6) {
		return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
	}
	let first = unit(axis);
	// Any direction that is not nearly the same.
	let other = if first[1].abs() < 0.8 {
		[0.0, 1.0, 0.0]
	} else {
		[1.0, 0.0, 0.0]
	};
	let second = unit(cross(first, other));
	[first, second, cross(first, second)]
}
