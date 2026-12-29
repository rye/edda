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

fn deadline(seconds: u64) -> Deadline {
	Deadline {
		end: Instant::now() + Duration::from_secs(seconds),
		is_given_up: Arc::default(),
	}
}

/// What the tests ask of a route besides the rules.
#[derive(Clone, Copy, Debug, Default)]
struct Trip {
	used: u8,
	goes_on: bool,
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
/// every state. It may come back to where it was, also to the start.
fn try_all(stars: &[Star], rules: &RouteRules, trip: Trip) -> Option<(usize, f64)> {
	let tank = rules.tank();
	let mut states: HashMap<(usize, u8), f64> = HashMap::from([((0, trip.used), 0.0)]);
	// A shortest way is in no state twice.
	for jumps in 1..=stars.len() * usize::from(rules.scoopable_every.unwrap_or(1)) + 1 {
		let range = rules
			.first_jump_range_ly
			.filter(|_| jumps == 1)
			.unwrap_or(rules.jump_range_ly);
		let mut next: HashMap<(usize, u8), f64> = HashMap::new();
		for (&(from, used), &length) in &states {
			let is_remnant = (40..=60).contains(&stars[from].class);
			// The start is a stop like any other for who comes back to it.
			let is_avoided = rules.avoid_remnants && is_remnant && jumps > 1;
			let reach = range * stars[from].boost(rules);
			for (to, star) in stars.iter().enumerate() {
				let distance = stars[from].distance(star);
				let used = if tank == ENDLESS || is_scoopable(star.class) == Some(true) {
					0
				} else {
					used + 1
				};
				let is_far = distance > reach || (is_avoided && distance <= range);
				if is_far
					|| to == from
					|| used > tank
					|| (used == tank && (to != 1 || trip.goes_on))
				{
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

const AXIS: [f64; 3] = [100.0, 20.0, -30.0];

fn task(rules: &RouteRules, trip: Trip, deadline: Deadline) -> Task {
	Task {
		from: 0,
		wanted: 1..2,
		tank: rules.tank(),
		used: trip.used,
		goes_on: trip.goes_on,
		first_range: rules.first_jump_range_ly.unwrap_or(rules.jump_range_ly),
		most_jumps: u16::MAX,
		deadline,
	}
}

fn search(stars: &[Star], rules: &RouteRules, trip: Trip, deadline: Deadline) -> Option<Path> {
	let graph = Graph::new(&stars[..2], stars[2..].iter().copied(), rules, AXIS);
	let task = task(rules, trip, deadline);
	let reached = graph.search(&task);
	graph.path(&task, &reached)
}

/// A map with rules of all kinds: every part of them, and what the leg before left.
fn some_case(dice: &mut Dice, round: i64) -> (Vec<Star>, RouteRules, Trip) {
	let mut stars = region(dice, 4 + round % 37);
	if round % 3 == 0 {
		stars[0].class = [5, 60, 41][usize::try_from(round / 3 % 3).unwrap()];
	}
	if round % 5 == 0 {
		// Some systems have the same position.
		let last = stars.len() - 1;
		stars[last].at = stars[usize::from(round % 2 == 0)].at;
	}
	let range = 18.0 + dice.roll() * 30.0;
	let first = [None, Some(0.4), Some(0.7), Some(1.3)][usize::try_from(round / 2 % 4).unwrap()];
	let every = [None, Some(1), Some(2), Some(3), Some(5)][usize::try_from(round % 5).unwrap()];
	let rules = RouteRules {
		first_jump_range_ly: first.map(|part| part * range),
		scoopable_every: every,
		avoid_remnants: dice.roll() < 0.4,
		neutron_boost: dice.roll() < 0.3,
		white_dwarf_boost: dice.roll() < 0.3,
		..RouteRules::new(range)
	};
	let trip = Trip {
		used: every.map_or(0, |every| {
			u8::try_from(round / 5 % i64::from(every)).unwrap()
		}),
		goes_on: dice.roll() < 0.3,
	};
	(stars, rules, trip)
}

#[test]
fn a_route_is_as_good_as_the_best_of_all() {
	let deadline = deadline(300);
	let mut dice = Dice(7);
	let (mut found, mut missing) = (0, 0);
	for round in 0..12_000 {
		let (stars, rules, trip) = some_case(&mut dice, round);
		let best = try_all(&stars, &rules, trip);
		let path = search(&stars, &rules, trip, deadline.clone());
		assert_eq!(
			path.as_ref().map(Path::jumps),
			best.map(|(jumps, _)| jumps),
			"{round} {rules:?} {trip:?}"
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
	assert!(found > 3_000 && missing > 3_000, "{found} {missing}");
}

/// A route may come back to its start: for a farther jump than the first, or with fuel.
#[test]
fn a_route_can_come_back_to_its_start() {
	let at = |address, x: f64, y: f64, class| star(address, [x, y, 0.0], class);
	let heavy = RouteRules {
		first_jump_range_ly: Some(10.0),
		..RouteRules::new(30.0)
	};
	let mut stars = vec![at(1, 0.0, 0.0, 8), at(2, 29.5, 0.0, 8), at(3, -8.0, 0.0, 8)];
	let route = search(&stars, &heavy, Trip::default(), deadline(60)).unwrap();
	let stops: Vec<_> = route.stars.iter().map(|star| star.address).collect();
	assert_eq!(stops, [1, 3, 1, 2]);
	// Also if there is a way around, which takes more jumps.
	stars.extend([at(4, 7.0, 25.0, 8), at(5, 14.0, 25.0, 8)]);
	let route = search(&stars, &heavy, Trip::default(), deadline(60)).unwrap();
	assert_eq!(route.jumps(), 3);

	let fuel = RouteRules {
		scoopable_every: Some(3),
		..RouteRules::new(20.0)
	};
	let row = [
		at(1, 40.0, 0.0, 8),
		at(2, 80.0, 0.0, 8),
		at(3, 60.0, 0.0, 8),
		at(4, 40.0, 5.0, 5),
	];
	let trip = |used| Trip {
		used,
		goes_on: false,
	};
	assert_eq!(
		search(&row, &fuel, trip(1), deadline(60)).unwrap().jumps(),
		2
	);
	let route = search(&row, &fuel, trip(2), deadline(60)).unwrap();
	let stops: Vec<_> = route.stars.iter().map(|star| star.address).collect();
	assert_eq!((stops, route.used), (vec![1, 4, 1, 3, 2], 3));
}

/// What a look at a part of a map calls certain has to hold for all of it.
#[test]
fn what_is_certain_in_a_corridor_holds_everywhere() {
	let deadline = deadline(300);
	let mut dice = Dice(11);
	let (mut fewest, mut cut_start, mut cut_end) = (0, 0, 0);
	for round in 0..12_000 {
		let (stars, rules, trip) = some_case(&mut dice, round);
		let leg = Leg {
			from: stars[0],
			to: stars[1],
			used: trip.used,
			first_range: rules.first_jump_range_ly.unwrap_or(rules.jump_range_ly),
			goes_on: trip.goes_on,
		};
		let corridor = leg.corridor(dice.roll() * 60.0);
		let near = stars[2..].iter().copied();
		let near = near.filter(|star| corridor.distance(star.at.map(f64::from)) <= corridor.radius);
		let graph = Graph::new(&stars[..2], near, &rules, AXIS);
		let task = task(&rules, trip, deadline.clone());
		let look = look(&graph, &rules, &task, corridor, true, true);
		let best = try_all(&stars, &rules, trip).map(|(jumps, _)| jumps);
		if let Some(path) = &look.path {
			let is_all = corridor.radius >= leg.widest(&rules, path.jumps() - 1);
			if is_all || path.jumps() <= leg.fewest(&rules) {
				fewest += 1;
				assert_eq!(Some(path.jumps()), best, "{round} {rules:?} {trip:?}");
			}
		}
		match look.cut_off {
			Some(RouteEnd::Start) => cut_start += 1,
			Some(RouteEnd::End) => cut_end += 1,
			None => continue,
		}
		assert_eq!(best, None, "{round} {rules:?} {trip:?}");
	}
	assert!(
		fewest > 500 && cut_start > 500 && cut_end > 100,
		"{fewest} {cut_start} {cut_end}"
	);
}

#[test]
fn without_time_or_a_caller_there_is_no_answer() {
	let stars = region(&mut Dice(1), 80);
	let rules = RouteRules::new(30.0);
	assert!(search(&stars, &rules, Trip::default(), deadline(60)).is_some());
	assert!(search(&stars, &rules, Trip::default(), deadline(0)).is_none());
	let asked = Asked(Arc::default());
	let deadline = Deadline {
		is_given_up: Arc::clone(&asked.0),
		..deadline(60)
	};
	assert!(!deadline.is_over());
	drop(asked);
	assert!(search(&stars, &rules, Trip::default(), deadline).is_none());
}

#[test]
fn a_table_has_the_jumps_of_single_routes() {
	let deadline = deadline(60);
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
		let (table, is_late) = count(&graph, &rules, &[true; 12], &deadline);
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
				let one = search(&stars, &rules, Trip::default(), deadline.clone());
				let one = one.map(|path| path.jumps());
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

/// Two stars at the ends of a synthetic leg; addresses remain decimal strings
/// even when they lie beyond JavaScript's exact integer range.
fn wire_leg() -> Leg {
	Leg {
		from: star(9_007_199_254_740_993, [0.0; 3], 60),
		to: star(9_007_199_254_740_995, [40.0, 0.0, 0.0], 5),
		used: 0,
		first_range: 10.0,
		goes_on: false,
	}
}

#[test]
fn found_route_serializes_the_legacy_shape() -> Result<()> {
	use serde_json::json;

	let leg = wire_leg();
	let middle = star(9_007_199_254_740_994, [30.0, 0.0, 0.0], 0);
	let rules = RouteRules {
		neutron_boost: true,
		..RouteRules::new(10.0)
	};
	let facts = HashMap::from([(
		leg.from.address,
		Facts {
			name: Some("Synthetic start".into()),
			star_class: Some("Neutron Star".into()),
			updated_at: None,
		},
	)]);
	let searched = Searched {
		corridor_ly: 12.0,
		systems: 42,
		crowded_cells: 2,
	};
	let start = json!({
		"address": "9007199254740993", "name": "Synthetic start",
		"position_ly": [0.0, 0.0, 0.0], "star_class": "Neutron Star",
		"scoopable": false, "jump_ly": null, "boost": null, "updated_at": null
	});
	for (constraint, used) in [(None, None), (Some(4), Some(0))] {
		let rules = RouteRules {
			scoopable_every: constraint,
			..rules.clone()
		};
		let path = Path::direct(vec![leg.from, middle, leg.to], leg.used, rules.tank());
		let plot = Plot {
			status: RouteStatus::Found,
			path: Some(path),
			is_fewest: false,
			cut_off: None,
			nearest: None,
			searched,
		};
		let route = plot.answer(&leg, &rules, &facts)?;
		let Route::Found(found) = &route else {
			panic!("expected a found route")
		};
		assert_eq!(found.itinerary.jumps(), 2);
		assert_eq!(found.itinerary.distance_ly(), 40.0);
		assert_eq!(found.itinerary.stops().len(), 3);
		assert_eq!(found.jumps_since_fuel, used);
		assert_eq!(
			serde_json::to_value(&route)?,
			json!({
				"status":"found",
				"stops":[
					start.clone(),
					{"address":"9007199254740994", "name":null, "position_ly":[30.0,0.0,0.0],
					 "star_class":null,"scoopable":null,"jump_ly":30.0,"boost":4.0,"updated_at":null},
					{"address":"9007199254740995", "name":null, "position_ly":[40.0,0.0,0.0],
					 "star_class":null,"scoopable":true,"jump_ly":10.0,"boost":null,"updated_at":null}
				],
				"jumps":2,"distance_ly":40.0,"straight_line_ly":40.0,"fewest_possible_jumps":1,
				"is_fewest":false,"jumps_since_fuel":used,"cut_off":null,"nearest_reached":null,
				"searched":{"corridor_ly":12.0,"systems":42,"crowded_cells":2}
			})
		);
	}
	Ok(())
}

#[test]
fn unsuccessful_routes_serialize_null_success_fields() -> Result<()> {
	use serde_json::json;
	let leg = wire_leg();
	let rules = RouteRules::new(10.0);
	let facts = HashMap::new();
	for (status, wire_status, cutoff, nearest) in [
		(
			RouteStatus::NotFoundInCorridor,
			"not_found_in_corridor",
			Some(RouteEnd::Start),
			Some((leg.from, 0)),
		),
		(
			RouteStatus::OutOfTime,
			"out_of_time",
			None,
			Some((leg.from, 0)),
		),
		(RouteStatus::ReadLimit, "read_limit", None, None),
	] {
		let route = Plot {
			status,
			path: None,
			is_fewest: false,
			cut_off: cutoff,
			nearest,
			searched: Searched {
				corridor_ly: 12.0,
				systems: 42,
				crowded_cells: 2,
			},
		}
		.answer(&leg, &rules, &facts)?;
		assert_eq!(route.status(), status);
		assert!(route.found().is_none());
		let failed = route.failure().unwrap();
		assert_eq!(failed.cut_off, cutoff);
		let nearest_wire = nearest.map(|_| {
			json!({
				"system":{"address":"9007199254740993","name":null,"position_ly":[0.0,0.0,0.0],
					"star_class":null,"scoopable":false,"jump_ly":null,"boost":null,"updated_at":null},
				"jumps":0,"left_ly":40.0
			})
		});
		assert_eq!(
			serde_json::to_value(&route)?,
			json!({
				"status":wire_status,"stops":[],"jumps":null,"distance_ly":null,
				"straight_line_ly":40.0,"fewest_possible_jumps":4,"is_fewest":false,
				"jumps_since_fuel":null,"cut_off":cutoff,"nearest_reached":nearest_wire,
				"searched":{"corridor_ly":12.0,"systems":42,"crowded_cells":2}
			})
		);
	}
	Ok(())
}

#[test]
fn same_system_and_colocated_systems_have_distinct_jump_counts() -> Result<()> {
	let mut leg = wire_leg();
	let rules = RouteRules::new(10.0);
	let facts = HashMap::new();
	leg.to = leg.from;
	let route = Plot::direct(&leg, &rules).answer(&leg, &rules, &facts)?;
	let found = route.found().unwrap();
	assert_eq!(found.itinerary.jumps(), 0);
	assert_eq!(found.itinerary.stops().len(), 1);
	assert_eq!(found.itinerary.distance_ly(), 0.0);
	let answer = serde_json::to_value(&route)?;
	assert_eq!(answer["jumps"], 0);
	assert_eq!(answer["distance_ly"], 0.0);
	assert_eq!(answer["stops"][0]["jump_ly"], serde_json::Value::Null);

	leg.to = star(2, leg.from.at.map(f64::from), 0);
	let route = Plot::direct(&leg, &rules).answer(&leg, &rules, &facts)?;
	let found = route.found().unwrap();
	assert_eq!(found.itinerary.jumps(), 1);
	assert_eq!(found.itinerary.stops().len(), 2);
	assert_eq!(found.itinerary.distance_ly(), 0.0);
	assert_ne!(
		found.itinerary.stops()[0].address,
		found.itinerary.stops()[1].address
	);
	assert_eq!(found.itinerary.stops()[1].jump_ly, Some(0.0));
	Ok(())
}

#[test]
fn an_empty_graph_path_cannot_become_a_found_itinerary() {
	let leg = wire_leg();
	let rules = RouteRules::new(10.0);
	let path = Path {
		stars: vec![],
		distance: 0.0,
		used: 0,
	};
	let plot = Plot {
		status: RouteStatus::Found,
		path: Some(path),
		is_fewest: false,
		cut_off: None,
		nearest: None,
		searched: Searched::default(),
	};
	let error = plot.answer(&leg, &rules, &HashMap::new()).unwrap_err();
	assert_eq!(
		error.to_string(),
		"route path must contain at least one stop"
	);
}
