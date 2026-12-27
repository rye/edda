//! The search against one that tries everything, in small made-up regions.
use super::{graph::is_scoopable, *};

/// Numbers from 0 to 1 that look random and are the same each time.
struct Dice(u64);

impl Dice {
	fn roll(&mut self) -> f64 {
		self.0 = self
			.0
			.wrapping_mul(6_364_136_223_846_793_005)
			.wrapping_add(1_442_695_040_888_963_407);
		f64::from(u32::try_from(self.0 >> 33).unwrap()) / f64::from(1_u32 << 31)
	}
}

fn star(address: i64, at: [f64; 3], class: i16) -> Star {
	#[expect(clippy::cast_possible_truncation, reason = "small made-up positions")]
	Star {
		address,
		at: at.map(|at| at as f32),
		class,
	}
}

/// A start, an end, and systems of several classes around the line between them.
fn region(dice: &mut Dice, count: i64) -> Vec<Star> {
	let classes = [5, 7, 9, 0, 60, 41, 8, 0];
	let mut stars = vec![star(1, [0.0; 3], 8), star(2, [100.0, 20.0, -30.0], 9)];
	stars.extend((3..count).map(|address| {
		let at = [
			dice.roll() * 120.0 - 10.0,
			dice.roll() * 60.0 - 20.0,
			dice.roll() * 60.0 - 45.0,
		];
		#[expect(
			clippy::cast_possible_truncation,
			clippy::cast_sign_loss,
			reason = "a small number"
		)]
		let class = classes[(dice.roll() * 8.0) as usize];
		star(address, at, class)
	}));
	stars
}

/// The fewest jumps and the shortest way with so many, by trying every jump from
/// every state.
fn try_all(stars: &[Star], rules: &RouteRules, goes_on: bool) -> Option<(usize, f64)> {
	let tank = rules.tank();
	let mut states: HashMap<(usize, u8), f64> = HashMap::from([((0, 0), 0.0)]);
	for jumps in 1..200 {
		let range = rules
			.first_jump_range_ly
			.filter(|_| jumps == 1)
			.unwrap_or(rules.jump_range_ly);
		let mut next: HashMap<(usize, u8), f64> = HashMap::new();
		for (&(from, used), &length) in &states {
			let is_remnant = (40..=60).contains(&stars[from].class);
			let is_avoided = rules.avoid_remnants && is_remnant && from > 1;
			let reach = range * stars[from].boost(rules);
			for (to, star) in stars.iter().enumerate() {
				let distance = stars[from].distance(star);
				let used = if tank == ENDLESS || is_scoopable(star.class) == Some(true) {
					0
				} else {
					used + 1
				};
				let is_far = distance > reach || (is_avoided && distance <= range);
				if is_far || to == from || used > tank || (used == tank && (to != 1 || goes_on)) {
					continue;
				}
				let least = next.entry((to, used)).or_insert(f64::INFINITY);
				*least = least.min(length + distance);
			}
		}
		let ends = next.iter().filter(|((star, _), _)| *star == 1);
		if let Some(length) = ends.map(|(_, length)| *length).min_by(f64::total_cmp) {
			return Some((jumps, length));
		}
		states = next;
	}
	None
}

fn search(stars: &[Star], rules: &RouteRules, goes_on: bool, end: Instant) -> Option<Path> {
	let axis = [100.0, 20.0, -30.0];
	let graph = Graph::new(&stars[..2], stars[2..].iter().copied(), rules, axis);
	let task = Task {
		from: 0,
		wanted: 1..2,
		tank: rules.tank(),
		used: 0,
		goes_on,
		first_range: rules.first_jump_range_ly.unwrap_or(rules.jump_range_ly),
		most_jumps: u16::MAX,
		end,
	};
	let reached = graph.search(&task);
	graph.path(&task, &reached)
}

#[test]
fn a_route_is_as_good_as_the_best_of_all() {
	let end = Instant::now() + Duration::from_mins(1);
	let mut dice = Dice(7);
	let (mut found, mut missing) = (0, 0);
	for round in 0..240_i64 {
		let stars = region(&mut dice, 20 + round % 60);
		let rules = RouteRules {
			first_jump_range_ly: (round % 5 == 0).then_some(12.0),
			scoopable_every: [None, Some(1), Some(2), Some(4)][usize::try_from(round % 4).unwrap()],
			avoid_remnants: round % 3 == 0,
			neutron_boost: round % 7 < 3,
			white_dwarf_boost: round % 11 < 4,
			..RouteRules::new(18.0 + dice.roll() * 14.0)
		};
		let goes_on = round % 13 == 0;
		let best = try_all(&stars, &rules, goes_on);
		let path = search(&stars, &rules, goes_on, end);
		assert_eq!(
			path.as_ref().map(Path::jumps),
			best.map(|(jumps, _)| jumps),
			"{round} {rules:?}"
		);
		let (Some(path), Some((_, shortest))) = (path, best) else {
			missing += 1;
			continue;
		};
		found += 1;
		assert!(path.distance >= shortest - 1e-6, "{round}");
		if rules.scoopable_every.is_none() {
			assert!((path.distance - shortest).abs() < 1e-6, "{round} {rules:?}");
		}
	}
	// Both happen often enough to mean something.
	assert!(found > 60 && missing > 60, "{found} {missing}");
}

#[test]
fn without_time_there_is_no_answer() {
	let stars = region(&mut Dice(1), 80);
	assert!(search(&stars, &RouteRules::new(30.0), false, Instant::now()).is_none());
}

#[test]
fn a_table_has_the_jumps_of_single_routes() {
	let end = Instant::now() + Duration::from_mins(1);
	let mut stars = region(&mut Dice(5), 90);
	for rules in [
		RouteRules::new(24.0),
		RouteRules {
			scoopable_every: Some(2),
			neutron_boost: true,
			avoid_remnants: true,
			..RouteRules::new(24.0)
		},
	] {
		let graph = Graph::new(&stars[..12], stars[12..].iter().copied(), &rules, [0.0; 3]);
		let (table, is_late) = count(&graph, &rules, end);
		assert!(!is_late);
		for (from, row) in table.iter().enumerate() {
			for (to, &counted) in row.iter().enumerate() {
				if from == to {
					assert_eq!(counted, Some(0));
					continue;
				}
				// The other stops are systems on the way like any other.
				stars.swap(0, from);
				let to_now = if to == 0 { from } else { to };
				stars.swap(1, to_now);
				let one = search(&stars, &rules, false, end).map(|path| path.jumps());
				assert_eq!(counted.map(usize::from), one, "{from} {to} {rules:?}");
				stars.swap(1, to_now);
				stars.swap(0, from);
			}
		}
	}
}

#[test]
fn the_straight_line_gives_the_fewest_jumps() {
	let leg = |length: f64, first_range: f64| Leg {
		from: star(1, [0.0; 3], 60),
		to: star(2, [length, 0.0, 0.0], 5),
		used: 0,
		first_range,
		goes_on: false,
	};
	let plain = RouteRules::new(50.0);
	for (length, fewest) in [
		(1.0, 1),
		(50.0, 1),
		(50.5, 2),
		(100.0, 2),
		(1000.0, 20),
		(1001.0, 21),
	] {
		assert_eq!(leg(length, 50.0).fewest(&plain), fewest, "{length}");
	}
	assert_eq!(leg(1000.0, 20.0).fewest(&plain), 21);
	let boosted = RouteRules {
		neutron_boost: true,
		..plain.clone()
	};
	assert_eq!(leg(1000.0, 50.0).fewest(&boosted), 5);
	// 3, 4 and 5: twenty jumps of 50 reach 600 off the middle of 1,600.
	assert!((leg(1600.0, 50.0).widest(&plain, 40) - 600.0).abs() < 1e-9);
	assert!(leg(1001.0, 50.0).widest(&plain, 20).abs() < 1e-9);
}
