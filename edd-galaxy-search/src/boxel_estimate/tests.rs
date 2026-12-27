use super::*;
use crate::Refused;

const DEEP: [u16; 3] = [608, 508, 400];

fn cube(size: u8, position: [u16; 3]) -> Cube {
	Cube::new(size, position).unwrap()
}

fn at(offset: [u16; 3]) -> Cube {
	cube(3, std::array::from_fn(|axis| DEEP[axis] + offset[axis]))
}

/// Boxels of class d around `at([3, 1, 3])`, each with the smaller boxels in it.
fn area(own: impl Fn(Cube) -> Sequence, small: impl Fn(Cube) -> Sequence) -> Area {
	let last = std::array::from_fn(|axis| DEEP[axis] + [7, 3, 7][axis]);
	let sequences = Scope::cubes((DEEP, last), 3).flat_map(|cube| {
		let child = Cube::new(2, cube.position().map(|at| at * 2)).unwrap();
		[(cube, own(cube)), (child, small(cube))]
	});
	Area::new(3, DEEP, last, sequences.collect::<Vec<_>>())
}

fn known(known: u64, highest: u64) -> Sequence {
	Sequence { known, highest }
}

fn estimated(outcome: Outcome) -> Estimate {
	match outcome {
		Outcome::Estimated(estimate) => estimate,
		other => panic!("no estimate but {other:?}"),
	}
}

#[test]
fn no_reports_thin_regions_and_no_records_are_told_apart() {
	let middle = at([3, 1, 3]);
	let nothing = |_| Sequence::default();
	// Nothing is known in the middle, and its neighbors have ten systems each.
	let hole = area(
		|cube| {
			if cube == middle {
				known(0, 0)
			} else {
				known(10, 9)
			}
		},
		|cube| {
			if cube == middle {
				known(0, 0)
			} else {
				known(10, 9)
			}
		},
	);
	let hole = estimated(hole.estimate(middle));
	assert!(
		hole.additional.low >= 4 && hole.additional.high <= 17,
		"{hole:?}"
	);
	assert!((9.0..11.0).contains(&hole.additional.expected), "{hole:?}");
	assert_eq!(hole.confidence, Confidence::Supported);

	// Small boxels show that everything around is reported, and it has nothing.
	let thin = estimated(area(nothing, |_| known(10, 9)).estimate(middle));
	assert!(thin.additional.expected < 0.05, "{thin:?}");
	assert_eq!((thin.additional.low, thin.additional.high), (0, 0));
	assert_eq!(thin.confidence, Confidence::Supported);

	// No reports anywhere are no evidence of a thin region.
	let Outcome::Insufficient { reason, evidence } = area(nothing, nothing).estimate(middle) else {
		panic!("an estimate from nothing");
	};
	assert_eq!(reason, Reason::UnknownReporting);
	assert_eq!((evidence.neighbors, evidence.used_neighbors), (146, 0));
	assert_eq!(evidence.reported_share, None);
}

#[test]
fn few_neighbors_and_numbers_out_of_line_give_no_estimate() {
	const TWO: &[[u16; 3]] = &[[0, 0, 0], [6, 2, 6]];
	let middle = at([3, 1, 3]);
	let only = |cubes: &'static [[u16; 3]], found| {
		move |cube| {
			if cubes.iter().any(|&near| at(near) == cube) {
				found
			} else {
				known(0, 0)
			}
		}
	};
	// Every system of two places is known, but one number in ten elsewhere.
	let few = area(only(TWO, known(2, 19)), only(TWO, known(2, 19)));
	let Outcome::Insufficient { reason, .. } = few.estimate(middle) else {
		panic!("an estimate from two places");
	};
	assert_eq!(reason, Reason::FewNeighbors);

	// One wrong address must not make everything look unreported.
	let wrong = |cube| {
		if cube == at([1, 1, 1]) {
			known(5, 900_000)
		} else {
			known(5, 4)
		}
	};
	let Outcome::Insufficient { reason, .. } = area(wrong, |_| known(3, 2)).estimate(middle) else {
		panic!("an estimate from a wrong number");
	};
	assert_eq!(reason, Reason::UnknownReporting);
	// In the boxel itself it stays visible, with little confidence.
	let own = estimated(area(wrong, |_| known(3, 2)).estimate(at([1, 1, 1])));
	assert_eq!(own.confidence, Confidence::Low);
}

#[test]
fn gaps_are_in_the_estimate_once() {
	let middle = at([3, 1, 3]);
	// Numbers 0, 1, 3 and 5, where half of everything is reported.
	let area = area(
		|cube| {
			if cube == middle {
				known(4, 5)
			} else {
				known(6, 10)
			}
		},
		|_| known(6, 11),
	);
	let found = estimated(area.estimate(middle));
	let (beyond, all) = (found.beyond_numbers, found.additional);
	assert!((all.expected - beyond.expected - 2.0).abs() < 1e-9);
	assert_eq!((all.low, all.high), (beyond.low + 2, beyond.high + 2));
	assert!(beyond.expected > 1.0, "{found:?}");
	assert_eq!(area.sequence(middle).gaps(), 2);
	// The same records give the same numbers, to the last bit.
	assert_eq!(area.estimate(middle), area.estimate(middle));
}

fn request(size_class: char, low_ly: [f64; 3], high_ly: [f64; 3]) -> EstimateSearch {
	EstimateSearch {
		bounds: Bounds { low_ly, high_ly },
		size_class,
	}
}

fn scope(size_class: char, low_ly: [f64; 3], high_ly: [f64; 3]) -> Result<Scope> {
	Scope::new(&request(size_class, low_ly, high_ly))
}

#[test]
fn the_bounds_of_a_boxel_ask_for_that_boxel() {
	for (size, class) in (0..=7).zip('a'..='h') {
		let cube = cube(
			size,
			[624, 512, 301].map(|at: u16| at >> size.saturating_sub(3)),
		);
		let one = scope(class, cube.corner_ly(), cube.far_corner_ly()).unwrap();
		assert_eq!(one.wanted, (cube.position(), cube.position()), "{class}");
		for axis in 0..3 {
			let (first, last) = (one.read.0[axis], one.read.1[axis]);
			let at = cube.position()[axis];
			assert!(first + reach(size)[axis] <= at && at + reach(size)[axis] <= last);
			assert!(
				size == 7 || (first % 2 == 0 && last % 2 == 1),
				"whole parents"
			);
		}
	}
	// At the edge of the grid there are fewer neighbors.
	let corner = cube(7, [0, 0, 0]);
	let one = scope('h', corner.corner_ly(), corner.far_corner_ly()).unwrap();
	assert_eq!(one.read, ([0, 0, 0], [1, 0, 1]));
	let corner = cube(7, [127, 63, 127]);
	let one = scope('h', corner.corner_ly(), corner.far_corner_ly()).unwrap();
	assert_eq!(one.read, ([126, 63, 126], [127, 63, 127]));
}

#[test]
fn requests_that_make_no_sense_or_too_much_work_are_refused() {
	for (class, low, high, hint) in [
		('i', [0.0; 3], [1.0; 3], "a to h"),
		('D', [0.0; 3], [1.0; 3], "a to h"),
		('d', [0.0; 3], [1.0, 0.0, 1.0], "longer than 0"),
		('d', [f64::NAN; 3], [1.0; 3], "longer than 0"),
		('d', [0.0; 3], [f64::INFINITY; 3], "not in the galaxy"),
		('d', [-60_000.0, 0.0, 0.0], [1.0; 3], "not in the galaxy"),
		('d', [0.0; 3], [1_000.0; 3], "2366 boxels"),
		('h', [0.0; 3], [2_000.0, 1.0, 1.0], "smaller part"),
		('a', [0.0; 3], [30_000.0; 3], "smaller part"),
	] {
		let error = scope(class, low, high).err().unwrap();
		let Refused(text) = error.downcast().unwrap();
		assert!(text.contains(hint), "{text}");
	}
}

#[test]
fn an_answer_has_every_boxel_once_and_says_when_nothing_was_read() {
	let cube = at([2, 0, 2]);
	let high = at([4, 2, 4]).far_corner_ly();
	let scope = scope('d', cube.corner_ly(), high).unwrap();
	let area = area(|_| known(3, 4), |_| known(4, 5));
	let answer = scope.answer(Some(&area));
	assert_eq!(answer.boxels.len(), 27);
	let mut addresses: Vec<_> = answer
		.boxels
		.iter()
		.map(|boxel| &boxel.first_address)
		.collect();
	addresses.sort_unstable();
	addresses.dedup();
	assert_eq!(addresses.len(), 27);
	let Totals {
		estimated,
		known_systems,
		numbered_gaps,
		..
	} = answer.totals;
	assert_eq!((estimated, known_systems, numbered_gaps), (27, 81, 54));
	let difference = answer.totals.expected_additional - answer.totals.expected_beyond_numbers;
	assert!((difference - 54.0).abs() < 1e-9);

	let unread = scope.answer(None);
	assert_eq!(
		(unread.totals.unavailable, unread.totals.known_systems),
		(27, 0)
	);
	let json = serde_json::to_value(&unread.boxels[0]).unwrap();
	assert_eq!(json["state"], "unavailable");
	assert!(json["known_systems"].is_null(), "{json}");
	assert_eq!(
		json["first_address"],
		SystemAddress::from_parts(cube, 0).unwrap().to_string()
	);
}

#[test]
fn a_thin_slice_at_the_corner_stays_in_its_cube() {
	let corner = [15.0_f64, -25.0, -25.0];
	let thin = scope('d', corner, corner.map(f64::next_up)).unwrap();
	assert_eq!(thin.wanted.0, thin.wanted.1);
	assert_eq!(cube(3, thin.wanted.0).corner_ly(), corner);
}
