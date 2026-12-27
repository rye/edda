//! Which stops to make, and in which order. Pure arithmetic with a fixed limit on its
//! work, so the same question has the same answer.
//!
//! It adds the stop that brings the most for its cost, again and again, then looks for a
//! shorter order and for stops that are better replaced. It starts over with other first
//! stops and keeps the best. This finds good tours, and does not prove that one is best.
//!
//! If a tour has as many stops as it may, a place in it is worth something too. Then it
//! tries again with a price for each stop, so that a few rich ones win over many quick
//! poor ones.

/// The most stops of a tour, without its end. The plotter takes 64 places with the start
/// and the ends to choose from, and an expedition keeps as many stops.
pub(super) const MOST_VISITS: usize = 60;
/// What a place in a full tour costs, in shares of all the time or jumps.
const PLACE_PRICES: [f64; 3] = [1.0, 4.0, 20.0];
/// A stop like one that the tour has counts for so much of its worth, and one like two of
/// them for so much of that.
const ALIKE: f64 = 0.6;
/// First stops to begin with.
const BEGINNINGS: usize = 10;
/// Jumps are what a detour costs. The time counts a little, so that of two equal
/// detours the quicker one wins.
const TIME_IN_JUMPS: f64 = 0.02;

/// What it takes to do the first so many tasks of a stop, and what they bring.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Step {
	pub seconds: f64,
	pub worth: f64,
}

#[derive(Clone, Debug)]
pub(super) struct Spot {
	/// `steps[n]` is for the best `n` tasks, so the first is for a stop without any.
	pub steps: Vec<Step>,
	/// It belongs to the tour, whatever it costs.
	pub pinned: bool,
	/// Stops with such a number stay in the order of the numbers.
	pub order: Option<usize>,
	/// Not to be used now.
	pub banned: bool,
	/// Small numbers that stops of the same kind share. More of the same counts for less.
	pub groups: Vec<usize>,
}

/// All places have an index: the start is 0, then come the spots, then the ends.
#[derive(Clone, Debug)]
pub(super) struct Problem {
	pub spots: Vec<Spot>,
	/// What it takes at each place where the tour may end. Without any it ends at its
	/// last stop.
	pub ends: Vec<f64>,
	/// Between each two places. Infinite if there is no way.
	pub jumps: Vec<Vec<f64>>,
	pub jump_seconds: f64,
	pub most_seconds: Option<f64>,
	pub most_jumps: Option<f64>,
	pub most_visits: usize,
	/// What a stop has to be worth at least beside the others.
	pub least_worth: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Visit {
	/// The index in the spots.
	pub spot: usize,
	/// How many of its tasks to do.
	pub tasks: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Tour {
	pub visits: Vec<Visit>,
	/// The index in the ends.
	pub end: Option<usize>,
	pub jumps: f64,
	pub seconds: f64,
	pub worth: f64,
}

impl Tour {
	fn is_better_than(&self, other: &Self) -> bool {
		let gain = self.worth - other.worth;
		let slight = other.worth.abs() * 1e-9;
		gain > slight || (gain >= -slight && self.seconds < other.seconds - 1e-6)
	}
}

/// How to end a tour from some place.
#[derive(Clone, Copy)]
struct Exit {
	end: Option<usize>,
	jumps: f64,
	seconds: f64,
}

pub(super) struct Solver<'a> {
	problem: &'a Problem,
	exits: Vec<Exit>,
	/// What each stop costs besides its time and jumps.
	place_price: f64,
	/// Comparisons that are left.
	work: u32,
	is_cut_short: bool,
}

impl<'a> Solver<'a> {
	pub(super) fn new(problem: &'a Problem, work: u32) -> Self {
		let exits = (0..=problem.spots.len())
			.map(|from| problem.exit(from))
			.collect();
		Self {
			problem,
			exits,
			place_price: 0.0,
			work,
			is_cut_short: false,
		}
	}

	/// Whether it had to stop before it had a whole tour in a good order. After that it
	/// tries swaps and other first stops, which seldom find something much better.
	pub(super) const fn is_cut_short(&self) -> bool {
		self.is_cut_short
	}

	const fn is_exhausted(&self) -> bool {
		self.work == 0
	}

	/// The best tour that it finds. The pinned stops are always in it, so it can take
	/// longer than it may.
	pub(super) fn solve(&mut self) -> Tour {
		let base = self.pinned();
		let mut best = self.measure(base.clone());
		if !self.fits(&best) {
			return best;
		}
		// Half of the work is for the plan as such, and the rest for a full one.
		let half = self.work / 2;
		self.work -= half;
		best = self.solve_from(&base, best);
		if best.visits.len() >= self.problem.most_visits {
			let share = self.share();
			for price in PLACE_PRICES {
				self.place_price = share * price;
				self.work = half / 3;
				best = self.solve_from(&base, best);
			}
			self.place_price = 0.0;
		}
		best
	}

	/// What one of all the stops may take, in the measure of the limit that matters.
	#[expect(clippy::cast_precision_loss, reason = "a few stops")]
	fn share(&self) -> f64 {
		let limit = self.problem.most_jumps.or(self.problem.most_seconds);
		(limit.unwrap_or(3600.0) / self.problem.most_visits as f64).max(1.0)
	}

	/// The best tour with the pinned stops, or the one from before if that is better.
	fn solve_from(&mut self, base: &[Visit], mut best: Tour) -> Tour {
		let mut beginnings: Vec<_> = (0..self.problem.spots.len())
			.filter(|spot| self.is_free(base, *spot))
			.collect();
		let most = |spot: &usize| {
			let steps = &self.problem.spots[*spot].steps;
			steps.last().map_or(0.0, |step| step.worth)
		};
		beginnings.sort_by(|a, b| most(b).total_cmp(&most(a)).then(a.cmp(b)));
		beginnings.truncate(BEGINNINGS);
		for beginning in std::iter::once(None).chain(beginnings.into_iter().map(Some)) {
			let mut tour = self.measure(base.to_vec());
			if let Some(spot) = beginning {
				let Some(with) = self.with_best(&tour, spot) else {
					continue;
				};
				tour = with;
			}
			tour = self.build(tour);
			self.is_cut_short |= beginning.is_none() && self.is_exhausted();
			tour = self.improve(tour);
			if tour.is_better_than(&best) {
				best = tour;
			}
			if self.is_exhausted() {
				break;
			}
		}
		best
	}

	fn build(&mut self, mut tour: Tour) -> Tour {
		// What the player had stays, as far as it fits.
		tour = self.fill(tour, None, |spot| spot.order.is_some());
		tour = self.fill(tour, None, |_| true);
		tour = self.shorten(tour);
		self.fill(tour, None, |_| true)
	}

	/// Swaps stops for better ones.
	fn improve(&mut self, mut tour: Tour) -> Tour {
		let mut place = 0;
		let mut unchanged = 0;
		while unchanged < tour.visits.len() && !self.is_exhausted() {
			place %= tour.visits.len();
			let spot = tour.visits[place].spot;
			unchanged += 1;
			if !self.problem.spots[spot].pinned {
				let mut visits = tour.visits.clone();
				visits.remove(place);
				let without = self.measure(visits);
				let mut other = self.fill(without, Some(spot), |_| true);
				other = self.shorten(other);
				if other.is_better_than(&tour) && self.fits(&other) {
					tour = self.fill(other, None, |_| true);
					unchanged = 0;
				}
			}
			place += 1;
		}
		tour
	}

	/// The stops that have to be made, each where it costs the least. What a player gave
	/// an order keeps it.
	fn pinned(&self) -> Vec<Visit> {
		let spots = &self.problem.spots;
		let mut pins: Vec<_> = (0..spots.len())
			.filter(|spot| spots[*spot].pinned)
			.collect();
		pins.sort_by_key(|spot| (spots[*spot].order.is_none(), spots[*spot].order));
		let mut visits: Vec<Visit> = Vec::new();
		for spot in pins {
			let visit = Visit {
				spot,
				tasks: spots[spot].steps.len() - 1,
			};
			let gaps = (0..=visits.len()).filter(|gap| self.may_go(&visits, spot, *gap));
			let detour = |gap: &usize| self.detour(&visits, spot, *gap).0;
			let gap = gaps.min_by(|a, b| detour(a).total_cmp(&detour(b)));
			visits.insert(gap.unwrap_or(visits.len()), visit);
		}
		visits
	}

	fn is_free(&self, visits: &[Visit], spot: usize) -> bool {
		!self.problem.spots[spot].banned && visits.iter().all(|visit| visit.spot != spot)
	}

	/// Whether the stops keep their order with this one there.
	fn may_go(&self, visits: &[Visit], spot: usize, gap: usize) -> bool {
		let order = |visit: &Visit| self.problem.spots[visit.spot].order;
		self.problem.spots[spot].order.is_none_or(|own| {
			visits[..gap].iter().filter_map(order).all(|at| at <= own)
				&& visits[gap..].iter().filter_map(order).all(|at| at >= own)
		})
	}

	/// The jumps and seconds of the way that this stop adds there.
	fn detour(&self, visits: &[Visit], spot: usize, gap: usize) -> (f64, f64) {
		let before = gap.checked_sub(1).map_or(0, |gap| visits[gap].spot + 1);
		let here = spot + 1;
		let to = self.problem.jumps[before][here];
		let (jumps, seconds) = if let Some(after) = visits.get(gap) {
			let after = after.spot + 1;
			let old = self.problem.jumps[before][after];
			(to + self.problem.jumps[here][after] - old, 0.0)
		} else {
			let (old, new) = (self.exits[before], self.exits[here]);
			// The old one may be no way at all.
			(to + new.jumps - old.jumps, new.seconds - old.seconds)
		};
		(jumps, seconds + jumps * self.problem.jump_seconds)
	}

	/// What a tour takes and brings.
	pub(super) fn measure(&self, visits: Vec<Visit>) -> Tour {
		let mut tour = Tour::default();
		let mut from = 0;
		for visit in &visits {
			let step = self.problem.spots[visit.spot].steps[visit.tasks];
			tour.jumps += self.problem.jumps[from][visit.spot + 1];
			tour.seconds += step.seconds;
			tour.worth += step.worth;
			from = visit.spot + 1;
		}
		let exit = self.exits[from];
		tour.jumps += exit.jumps;
		tour.seconds += exit.seconds + tour.jumps * self.problem.jump_seconds;
		tour.end = exit.end;
		// Without groups nothing is like another.
		if self.has_groups() {
			tour.worth = self.worth_of_kinds(&visits);
		}
		tour.visits = visits;
		tour
	}

	fn has_groups(&self) -> bool {
		self.problem
			.spots
			.iter()
			.any(|spot| !spot.groups.is_empty())
	}

	/// The worth if more of the same counts for less, the best of each kind in full.
	fn worth_of_kinds(&self, visits: &[Visit]) -> f64 {
		let worth = |visit: &Visit| self.problem.spots[visit.spot].steps[visit.tasks].worth;
		let mut order: Vec<_> = visits.iter().collect();
		order.sort_by(|a, b| worth(b).total_cmp(&worth(a)).then(a.spot.cmp(&b.spot)));
		let mut sum = 0.0;
		let mut seen = Vec::new();
		for visit in order {
			sum += worth(visit) * self.left_of(&seen, visit.spot) - self.problem.least_worth;
			self.count(&mut seen, visit.spot);
		}
		sum
	}

	/// Counts the groups of a stop.
	fn count(&self, seen: &mut Vec<i32>, spot: usize) {
		for group in &self.problem.spots[spot].groups {
			if seen.len() <= *group {
				seen.resize(group + 1, 0);
			}
			seen[*group] += 1;
		}
	}

	/// How much of its worth a stop has beside these.
	fn left_of(&self, seen: &[i32], spot: usize) -> f64 {
		let groups = &self.problem.spots[spot].groups;
		let alike = groups.iter().map(|group| seen.get(*group).unwrap_or(&0));
		ALIKE.powi(alike.sum())
	}

	pub(super) fn fits(&self, tour: &Tour) -> bool {
		self.fits_in(tour.jumps, tour.seconds)
	}

	fn fits_in(&self, jumps: f64, seconds: f64) -> bool {
		jumps.is_finite()
			&& self
				.problem
				.most_jumps
				.is_none_or(|most| jumps <= most + 1e-6)
			&& self
				.problem
				.most_seconds
				.is_none_or(|most| seconds <= most + 1e-6)
	}

	/// What something costs, in the measure of the limit that matters.
	fn price(&self, jumps: f64, seconds: f64) -> f64 {
		if self.problem.most_jumps.is_some() {
			(jumps + TIME_IN_JUMPS * seconds / self.problem.jump_seconds).max(0.01)
		} else {
			seconds.max(1.0)
		}
	}

	/// The tour with this spot, with its first task, where it costs the least.
	fn with_best(&mut self, tour: &Tour, spot: usize) -> Option<Tour> {
		let (_, visit, gap) = self.best_place(tour, spot, &[])?;
		let mut visits = tour.visits.clone();
		visits.insert(gap, visit);
		Some(self.measure(visits))
	}

	/// The worth for its price, and where.
	fn best_place(
		&mut self,
		tour: &Tour,
		spot: usize,
		seen: &[i32],
	) -> Option<(f64, Visit, usize)> {
		let step = self.problem.spots[spot].steps.get(1)?;
		let worth = step.worth * self.left_of(seen, spot) - self.problem.least_worth;
		if worth <= 0.0 {
			return None;
		}
		let mut best: Option<(f64, Visit, usize)> = None;
		for gap in 0..=tour.visits.len() {
			self.work = self.work.saturating_sub(1);
			if !self.may_go(&tour.visits, spot, gap) {
				continue;
			}
			let (jumps, seconds) = self.detour(&tour.visits, spot, gap);
			let seconds = seconds + step.seconds;
			if !self.fits_in(tour.jumps + jumps, tour.seconds + seconds) {
				continue;
			}
			let rate = worth / (self.price(jumps, seconds) + self.place_price);
			if best.is_none_or(|(most, ..)| rate > most) {
				best = Some((rate, Visit { spot, tasks: 1 }, gap));
			}
		}
		best
	}

	/// Adds what brings the most for its price as long as something fits.
	fn fill(&mut self, mut tour: Tour, not: Option<usize>, may: impl Fn(&Spot) -> bool) -> Tour {
		while !self.is_exhausted() {
			let mut best: Option<(f64, Visit, usize)> = None;
			let mut seen = Vec::new();
			for visit in &tour.visits {
				self.count(&mut seen, visit.spot);
			}
			for (place, visit) in tour.visits.iter().enumerate() {
				let steps = &self.problem.spots[visit.spot].steps;
				let Some(next) = steps.get(visit.tasks + 1) else {
					continue;
				};
				let seconds = next.seconds - steps[visit.tasks].seconds;
				if !self.fits_in(tour.jumps, tour.seconds + seconds) {
					continue;
				}
				let more = next.worth - steps[visit.tasks].worth;
				let alike = (
					self.left_of(&seen, visit.spot),
					&self.problem.spots[visit.spot],
				);
				// It is one of those that it is like.
				let groups = i32::try_from(alike.1.groups.len()).unwrap_or(0);
				let rate = more * alike.0 / ALIKE.powi(groups) / self.price(0.0, seconds);
				if best.is_none_or(|(most, ..)| rate > most) {
					let visit = Visit {
						spot: visit.spot,
						tasks: visit.tasks + 1,
					};
					best = Some((rate, visit, place));
				}
			}
			if tour.visits.len() < self.problem.most_visits {
				for spot in 0..self.problem.spots.len() {
					let is_wanted = not != Some(spot) && may(&self.problem.spots[spot]);
					if !is_wanted || !self.is_free(&tour.visits, spot) {
						continue;
					}
					if let Some(place) = self.best_place(&tour, spot, &seen)
						&& best.is_none_or(|(most, ..)| place.0 > most)
					{
						best = Some(place);
					}
				}
			}
			let Some((_, visit, place)) = best else {
				break;
			};
			let mut visits = tour.visits;
			if visit.tasks > 1 {
				visits[place] = visit;
			} else {
				visits.insert(place, visit);
			}
			tour = self.measure(visits);
		}
		tour
	}

	/// Turns parts of the tour around and moves stops, as long as that saves time.
	fn shorten(&mut self, mut tour: Tour) -> Tour {
		loop {
			let mut best = None;
			let count = tour.visits.len();
			for from in 0..count {
				for to in 0..count {
					if from == to || self.is_exhausted() {
						continue;
					}
					self.work = self.work.saturating_sub(1);
					let mut moved = tour.visits.clone();
					let visit = moved.remove(from);
					moved.insert(to, visit);
					let mut turned = tour.visits.clone();
					if from < to {
						turned[from..=to].reverse();
					}
					for visits in [moved, turned] {
						if !self.is_in_order(&visits) {
							continue;
						}
						let other = self.measure(visits);
						let least = best.as_ref().unwrap_or(&tour);
						if other.seconds < least.seconds - 1e-6 && self.fits(&other) {
							best = Some(other);
						}
					}
				}
			}
			match best {
				Some(shorter) => tour = shorter,
				None => return tour,
			}
		}
	}

	fn is_in_order(&self, visits: &[Visit]) -> bool {
		visits
			.iter()
			.filter_map(|visit| self.problem.spots[visit.spot].order)
			.is_sorted()
	}
}

impl Problem {
	pub(super) fn has_pins(&self) -> bool {
		self.spots.iter().any(|spot| spot.pinned)
	}

	fn exit(&self, from: usize) -> Exit {
		if self.ends.is_empty() {
			return Exit {
				end: None,
				jumps: 0.0,
				seconds: 0.0,
			};
		}
		let exits = self.ends.iter().enumerate().map(|(end, seconds)| Exit {
			end: Some(end),
			jumps: self.jumps[from][self.spots.len() + 1 + end],
			seconds: *seconds,
		});
		let time = |exit: &Exit| exit.jumps * self.jump_seconds + exit.seconds;
		exits
			.min_by(|a, b| time(a).total_cmp(&time(b)))
			.unwrap_or(Exit {
				end: None,
				jumps: f64::INFINITY,
				seconds: 0.0,
			})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// More than any of these needs.
	const WORK: u32 = 1_000_000;

	fn spot(steps: &[(f64, f64)]) -> Spot {
		let steps = std::iter::once(&(0.0, 0.0)).chain(steps);
		Spot {
			steps: steps
				.map(|(seconds, worth)| Step {
					seconds: *seconds,
					worth: *worth,
				})
				.collect(),
			pinned: false,
			order: None,
			banned: false,
			groups: Vec::new(),
		}
	}

	/// Places on a line, one jump of a minute for each unit: the start, the spots, the ends.
	fn line(places: &[f64], spots: Vec<Spot>, ends: Vec<f64>, minutes: f64) -> Problem {
		assert_eq!(places.len(), 1 + spots.len() + ends.len());
		let to = |a: f64| places.iter().map(|b| (a - b).abs().ceil()).collect();
		Problem {
			jumps: places.iter().map(|a| to(*a)).collect(),
			spots,
			ends,
			jump_seconds: 60.0,
			most_seconds: Some(minutes * 60.0),
			most_jumps: None,
			most_visits: 24,
			least_worth: 0.0,
		}
	}

	fn solve(problem: &Problem) -> (Vec<(usize, usize)>, Tour) {
		let tour = Solver::new(problem, WORK).solve();
		let visits = tour.visits.iter().map(|visit| (visit.spot, visit.tasks));
		(visits.collect(), tour)
	}

	#[test]
	fn the_time_goes_to_what_brings_the_most() {
		let spots = vec![
			spot(&[(60.0, 10.0), (600.0, 11.0)]),
			spot(&[(60.0, 100.0), (120.0, 150.0)]),
			spot(&[(60.0, 30.0)]),
		];
		// The way to all three takes 12 jumps, and the poor second task of the first one
		// would take 9 more minutes.
		let problem = line(&[0.0, -1.0, 5.0, 6.0], spots, vec![], 14.0);
		let (visits, tour) = solve(&problem);
		assert_eq!(visits, [(0, 1), (1, 2), (2, 1)]);
		assert_eq!((tour.jumps, tour.worth), (8.0, 190.0));
		assert_eq!(tour.seconds, 720.0);
		// With less time the far ones are better than the near one.
		let short = Problem {
			most_seconds: Some(9.0 * 60.0),
			..problem
		};
		assert_eq!(solve(&short).0, [(1, 2), (2, 1)]);
	}

	#[test]
	fn a_tour_ends_where_it_should_within_the_time() {
		let spots = vec![spot(&[(60.0, 10.0)]), spot(&[(60.0, 90.0)])];
		let problem = line(&[0.0, 2.0, 9.0, 1.0, 12.0], spots, vec![0.0, 120.0], 20.0);
		let (visits, tour) = solve(&problem);
		// The second end takes longer, but is nearer to the last stop.
		assert_eq!((visits, tour.end), (vec![(0, 1), (1, 1)], Some(1)));
		assert_eq!((tour.jumps, tour.seconds), (12.0, 960.0));
		let short = Problem {
			most_seconds: Some(300.0),
			..problem.clone()
		};
		let (visits, tour) = solve(&short);
		assert_eq!((visits, tour.end), (vec![(0, 1)], Some(0)));
		// Nothing can be reached from a place without a way.
		let mut cut_off = problem;
		cut_off.jumps[0] = vec![f64::INFINITY; 5];
		let solver = Solver::new(&cut_off, WORK);
		assert!(!solver.fits(&solver.measure(Vec::new())));
	}

	#[test]
	fn detours_are_worth_their_jumps() {
		let spots = vec![
			// On the way, one jump off, and four jumps off.
			spot(&[(600.0, 5.0)]),
			spot(&[(60.0, 5.0)]),
			spot(&[(60.0, 90.0)]),
		];
		let mut problem = line(&[0.0, 5.0, 6.0, 7.0, 10.0], spots, vec![0.0], 1.0);
		problem.most_seconds = None;
		for (spot, extra) in [(1, 1.0), (2, 4.0)] {
			for place in 0..5 {
				if place != spot + 1 {
					problem.jumps[place][spot + 1] += extra / 2.0;
					problem.jumps[spot + 1][place] += extra / 2.0;
				}
			}
		}
		let visited = |most| {
			let problem = Problem {
				most_jumps: Some(most),
				..problem.clone()
			};
			solve(&problem).0
		};
		assert_eq!(visited(10.0), [(0, 1)]);
		assert_eq!(visited(11.0), [(0, 1), (1, 1)]);
		assert_eq!(visited(14.0), [(0, 1), (2, 1)]);
		assert_eq!(visited(15.0), [(0, 1), (1, 1), (2, 1)]);
	}

	#[test]
	fn pins_and_a_given_order_stay() {
		let spots = vec![
			spot(&[(60.0, 1.0)]),
			spot(&[(60.0, 1.0)]),
			spot(&[(60.0, 50.0)]),
		];
		let mut problem = line(&[0.0, 8.0, 2.0, 3.0], spots, vec![], 20.0);
		assert_eq!(solve(&problem).0, [(1, 1), (2, 1), (0, 1)]);
		// First the far one and then the near one, and the rest wherever it is on the way.
		problem.spots[0].order = Some(0);
		problem.spots[1].order = Some(1);
		let (visits, tour) = solve(&problem);
		let place = |spot| visits.iter().position(|visit| *visit == (spot, 1));
		assert!(place(0) < place(1) && place(2).is_some());
		assert_eq!(tour.jumps, 14.0);
		problem.most_seconds = Some(300.0);
		assert_eq!(solve(&problem).0, [(1, 1), (2, 1)]);
		// A pinned stop doesn't have to fit, but then nothing else does.
		problem.spots[0].pinned = true;
		let tour = Solver::new(&problem, WORK).solve();
		assert_eq!(tour.visits, [Visit { spot: 0, tasks: 1 }]);
		assert!(!Solver::new(&problem, WORK).fits(&tour));
		problem.spots[0].banned = false;
		problem.most_seconds = Some(1200.0);
		problem.spots[2].banned = true;
		assert_eq!(solve(&problem).0, [(0, 1), (1, 1)]);
	}

	/// Compared with every order of every choice.
	#[test]
	fn small_tours_are_nearly_as_good_as_the_best() {
		fn best(problem: &Problem, visits: &mut Vec<Visit>) -> f64 {
			let solver = Solver::new(problem, 0);
			let tour = solver.measure(visits.clone());
			let mut most = if solver.fits(&tour) { tour.worth } else { 0.0 };
			for spot in 0..problem.spots.len() {
				if visits.iter().all(|visit| visit.spot != spot) {
					visits.push(Visit { spot, tasks: 1 });
					most = most.max(best(problem, visits));
					visits.pop();
				}
			}
			most
		}
		let mut seed = 7_u64;
		let mut below = |most: u32| {
			seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
			f64::from(u32::try_from(seed >> 40).unwrap() % most)
		};
		let (mut found, mut possible) = (0.0, 0.0);
		for _ in 0..40 {
			let places: Vec<_> = (0..8).map(|_| (below(12), below(12))).collect();
			let spots = (0..6).map(|_| spot(&[(60.0 + below(300), 1.0 + below(50))]));
			let far = |a: &(f64, f64), b: &(f64, f64)| (a.0 - b.0).hypot(a.1 - b.1).ceil();
			let problem = Problem {
				jumps: places
					.iter()
					.map(|a| places.iter().map(|b| far(a, b)).collect())
					.collect(),
				spots: spots.collect(),
				ends: vec![60.0],
				jump_seconds: 60.0,
				most_seconds: Some(2400.0),
				most_jumps: None,
				most_visits: 24,
				least_worth: 0.0,
			};
			let mut solver = Solver::new(&problem, WORK);
			let tour = solver.solve();
			assert!(solver.fits(&tour) || tour.visits.is_empty());
			found += tour.worth;
			possible += best(&problem, &mut Vec::new());
		}
		assert!(found >= 0.98 * possible, "{found} of {possible}");
	}

	/// Forty quick poor stops and as many rich ones as a tour can have.
	#[test]
	fn poor_stops_do_not_take_the_places_of_rich_ones() {
		let poor = (0..40).map(|_| spot(&[(60.0, 3.0)]));
		let rich = (0..24).map(|_| spot(&[(1200.0, 11.0)]));
		let spots: Vec<_> = poor.chain(rich).collect();
		let problem = line(&vec![0.0; spots.len() + 1], spots, vec![], 1200.0);
		let mut solver = Solver::new(&problem, WORK);
		let tour = solver.solve();
		assert!(solver.fits(&tour) && tour.visits.len() == 24);
		assert!(tour.worth >= 0.95 * 264.0, "{} of 264", tour.worth);
	}

	#[test]
	fn a_tour_has_some_of_each_kind_and_not_all_at_its_start() {
		// Ten of one kind, then a single one of another that is worth half as much.
		let many = (0..10).map(|_| Spot {
			groups: vec![0, 2],
			..spot(&[(60.0, 10.0)])
		});
		let other = Spot {
			groups: vec![1, 3],
			..spot(&[(60.0, 5.0)])
		};
		let spots: Vec<_> = many.chain([other]).collect();
		let mut problem = line(&[0.0; 12], spots, vec![], 60.0);
		problem.most_visits = 3;
		let (visits, tour) = solve(&problem);
		assert!(visits.contains(&(10, 1)), "{visits:?}");
		// The second of a kind at the same part of the way counts for 0.36.
		assert!(
			(tour.worth - (10.0 + 3.6 + 5.0)).abs() < 1e-9,
			"{}",
			tour.worth
		);
		// The third one is no longer worth a stop, even if there is room for it.
		problem.most_visits = 24;
		problem.least_worth = 1.5;
		let (_, tour) = solve(&problem);
		let worth = tour.worth;
		assert!((worth - (10.0 + 3.6 + 5.0 - 4.5)).abs() < 1e-9, "{worth}");
	}

	#[test]
	fn the_work_has_a_limit() {
		let spots = (0..200).map(|number| spot(&[(60.0, f64::from(number % 7))]));
		let places: Vec<_> = (0..201).map(|number| f64::from(number * 31 % 50)).collect();
		let problem = line(&places, spots.collect(), vec![], 200.0);
		let mut solver = Solver::new(&problem, 20_000);
		let tour = solver.solve();
		assert!(solver.is_cut_short() && solver.fits(&tour));
		assert!(tour.worth > 0.0);
	}
}
