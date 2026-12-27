use super::*;
use crate::Refused;
use anyhow::bail;
use edd_galaxy_model::names::{Naming, naming};
use serde_json::json;
use std::collections::{BTreeSet, HashMap, HashSet};

const TIME: Duration = Duration::from_secs(60);

/// Records in memory, with the lookups that a search made.
#[derive(Default)]
struct Synthetic {
	systems: HashMap<SystemAddress, System>,
	looked_up: Vec<SystemAddress>,
	/// Boxels whose part of the map takes too long.
	slow: Vec<Cube>,
	/// Lookups that end in time. Later ones do not.
	lookups_in_time: Option<usize>,
	is_broken: bool,
}

#[derive(Clone, Copy, Default)]
struct System {
	region: Option<RegionId>,
	own_name: bool,
	undated: bool,
	/// Reported at a position far from its boxel, so the map does not show it.
	is_misplaced: bool,
}

impl Synthetic {
	fn add(&mut self, name: &str) -> SystemAddress {
		let address = address_of(name).unwrap();
		let region = match naming(address, name) {
			Naming::Region(id) => Some(id),
			_ => None,
		};
		self.systems.insert(
			address,
			System {
				region,
				..System::default()
			},
		);
		address
	}

	fn boxel(&mut self, name: &str, numbers: impl IntoIterator<Item = u64>) {
		for number in numbers {
			self.add(&format!("{name}{number}"));
		}
	}

	fn with(boxel: &str, numbers: impl IntoIterator<Item = u64>) -> Self {
		let mut records = Self::default();
		records.boxel(boxel, numbers);
		records
	}
}

#[expect(
	clippy::unused_async_trait_impl,
	reason = "records in memory need no waiting"
)]
impl Records for Synthetic {
	async fn groups(&mut self, step: &Step, _time: Duration) -> Result<Option<Vec<Group>>> {
		if self.slow.iter().any(|&cube| step.contains(cube)) {
			return Ok(None);
		}
		// Everything on the map, as if the cells around the step had it all.
		Ok(Some(
			self.systems
				.iter()
				.filter(|(_, system)| !system.is_misplaced)
				.map(|(&highest, system)| Group {
					highest,
					region: system.region,
					own_name: system.own_name,
					systems: 1,
					undated: system.undated.into(),
				})
				.collect(),
		))
	}

	async fn known(
		&mut self,
		addresses: &[SystemAddress],
		_time: Duration,
	) -> Result<Option<HashSet<SystemAddress>>> {
		if self.is_broken {
			bail!("the database is gone");
		}
		if let Some(left) = &mut self.lookups_in_time {
			if *left == 0 {
				return Ok(None);
			}
			*left -= 1;
		}
		self.looked_up.extend(addresses);
		Ok(Some(
			addresses
				.iter()
				.copied()
				.filter(|address| self.systems.contains_key(address))
				.collect(),
		))
	}
}

fn named(name: &str) -> Scope {
	Scope::named(cube_of(name).unwrap())
}

async fn page(
	records: &mut Synthetic,
	scope: &Scope,
	from: Option<&str>,
	limit: usize,
) -> Result<Gaps> {
	let from = from.map(address).transpose()?;
	search(records, scope, from, limit, Instant::now() + TIME).await
}

/// Every candidate name or address of a search, page by page.
async fn all(records: &mut Synthetic, scope: &Scope, limit: usize) -> (Vec<String>, Finished) {
	let (mut found, mut finished) = (Vec::new(), Finished::default());
	let mut from: Option<String> = None;
	for _ in 0..1000 {
		let gaps = page(records, scope, from.as_deref(), limit).await.unwrap();
		assert!(candidates(&gaps).len() <= limit);
		found.extend(candidates(&gaps));
		finished.boxels += gaps.finished.boxels;
		finished.known_systems += gaps.finished.known_systems;
		finished.missing_numbers += gaps.finished.missing_numbers;
		assert_eq!(gaps.stopped_by.is_some(), gaps.continue_at.is_some());
		assert_eq!(
			gaps.search_complete,
			gaps.continue_at.is_none() && gaps.limited_size_classes.is_empty()
		);
		let Some(next) = gaps.continue_at else {
			return (found, finished);
		};
		assert_ne!(Some(&next), from.as_ref(), "the search does not go on");
		from = Some(next);
	}
	panic!("the search does not end");
}

fn candidates(gaps: &Gaps) -> Vec<String> {
	gaps.boxels
		.iter()
		.flat_map(|boxel| &boxel.candidates)
		.map(|candidate| {
			let name = candidate.proposed_names.first();
			name.unwrap_or(&candidate.address).clone()
		})
		.collect()
}

#[tokio::test]
async fn numbers_between_known_systems_are_candidates() {
	let mut records = Synthetic::with("Wregoe BC-D d12-", [0, 1, 3, 5]);
	let scope = named("Wregoe BC-D d12-");
	let gaps = page(&mut records, &scope, None, 20).await.unwrap();
	assert_eq!(
		candidates(&gaps),
		["Wregoe BC-D d12-2", "Wregoe BC-D d12-4"]
	);
	assert!(gaps.search_complete && gaps.continue_at.is_none());
	let boxel = &gaps.boxels[0];
	assert_eq!(boxel.name.as_deref(), Some("Wregoe BC-D d12-"));
	assert_eq!(boxel.size_class, SizeClass::D);
	assert_eq!(
		boxel.evidence,
		Evidence {
			known_systems: 4,
			own_names: 0,
			undated: 0,
			highest_number: Some(5),
			highest_is_minimum: false,
			missing_numbers: 2,
			names: NameBasis::Reported,
		}
	);
	let expected = address_of("Wregoe BC-D d12-2").unwrap();
	let candidate = &boxel.candidates[0];
	assert_eq!(
		(candidate.number, &candidate.address),
		(2, &expected.to_string())
	);
	assert!(candidate.reason.contains("number 5"));
	let cube = expected.cube();
	assert_eq!(boxel.bounds.low_ly, cube.corner_ly());
	assert_eq!(boxel.bounds.high_ly, cube.far_corner_ly());
	// Addresses are text, because a number in JavaScript would lose digits.
	let text = serde_json::to_value(&gaps).unwrap();
	assert_eq!(
		text["boxels"][0]["candidates"][0]["address"],
		json!(expected.to_string())
	);
	assert_eq!(text["boxels"][0]["size_class"], "d");
	assert_eq!(text["stopped_by"], json!(null));
}

#[tokio::test]
async fn any_record_of_an_address_removes_the_candidate() {
	let own_name = System {
		own_name: true,
		..System::default()
	};
	let undated = System {
		undated: true,
		..System::default()
	};
	let is_misplaced = System {
		is_misplaced: true,
		..System::default()
	};
	for (system, own_names, routes) in [(own_name, 1, 0), (undated, 0, 1), (is_misplaced, 0, 0)] {
		let mut records = Synthetic::with("Wregoe BC-D d12-", [0, 1, 3, 5]);
		let two = address_of("Wregoe BC-D d12-2").unwrap();
		records.systems.insert(two, system);
		let gaps = page(&mut records, &named("Wregoe BC-D d12-"), None, 20)
			.await
			.unwrap();
		assert_eq!(candidates(&gaps), ["Wregoe BC-D d12-4"]);
		let evidence = &gaps.boxels[0].evidence;
		assert_eq!((evidence.own_names, evidence.undated), (own_names, routes));
	}
}

#[tokio::test]
async fn neighbors_and_other_size_classes_stay_apart() {
	let d = address_of("Wregoe BC-D d12-0").unwrap().cube();
	let [x, y, z] = d.position();
	let neighbor = Cube::new(3, [x + 1, y, z]).unwrap();
	// These two contain each other.
	let inside = Cube::new(2, [2 * x, 2 * y, 2 * z]).unwrap();
	let mut records = Synthetic::default();
	for (cube, numbers) in [
		(d, &[0, 1, 3][..]),
		(neighbor, &[0, 1, 2, 9]),
		(inside, &[1, 2, 7]),
	] {
		let name = cube_name(cube, None).unwrap();
		records.boxel(&name, numbers.iter().copied());
	}
	for (cube, missing) in [
		(d, &[2][..]),
		(neighbor, &[3, 4, 5, 6, 7, 8]),
		(inside, &[0, 3, 4, 5, 6]),
	] {
		let gaps = page(&mut records, &Scope::named(cube), None, 20)
			.await
			.unwrap();
		let numbers: Vec<_> = gaps.boxels[0]
			.candidates
			.iter()
			.map(|one| one.number)
			.collect();
		assert_eq!(numbers, missing);
	}
	// The bounds of the middle boxel are not about the neighbor.
	let bounds = bounds_of(d);
	let scope = Scope::within(&bounds, &[SizeClass::D, SizeClass::C]).unwrap();
	let gaps = page(&mut records, &scope, None, 20).await.unwrap();
	let found: Vec<_> = gaps
		.boxels
		.iter()
		.map(|boxel| (boxel.size_class, boxel.candidates.len()))
		.collect();
	assert_eq!(found, [(SizeClass::C, 5), (SizeClass::D, 1)]);
	assert_eq!(
		gaps.finished,
		Finished {
			boxels: 2,
			known_systems: 6,
			missing_numbers: 6,
		}
	);
}

#[tokio::test]
async fn zero_can_be_missing_and_a_sequence_can_be_whole() {
	let name = "Wregoe AA-A h";
	let mut records = Synthetic::with(name, [1, 2]);
	let gaps = page(&mut records, &named(name), None, 20).await.unwrap();
	assert_eq!(candidates(&gaps), ["Wregoe AA-A h0"]);
	// Only the lowest numbers of so large a boxel are read.
	assert!(gaps.boxels[0].evidence.highest_is_minimum);

	let mut records = Synthetic::with(name, 0..=2);
	let gaps = page(&mut records, &named(name), None, 20).await.unwrap();
	assert!(!gaps.search_complete);
	assert_eq!(gaps.limited_size_classes, [SizeClass::H]);
	assert_eq!(gaps.boxels[0].candidates, []);
	assert_eq!(gaps.boxels[0].evidence.missing_numbers, 0);
	assert_eq!(records.looked_up, []);

	// Nothing says how many systems a boxel without any has.
	let gaps = page(&mut Synthetic::default(), &named(name), None, 20)
		.await
		.unwrap();
	assert_eq!(gaps.boxels[0].candidates, []);
	assert_eq!(gaps.boxels[0].evidence.highest_number, None);
	assert!(!gaps.search_complete);
	assert_eq!(gaps.limited_size_classes, [SizeClass::H]);
	assert_eq!(gaps.finished, Finished::default());
}

#[tokio::test]
async fn names_come_from_the_neighbors_in_the_boxel() {
	// The sector of this address has no known name.
	let nowhere = Cube::new(3, [1, 2, 3]).unwrap();
	let mut records = Synthetic::default();
	for number in [0, 2] {
		records.systems.insert(
			SystemAddress::from_parts(nowhere, number).unwrap(),
			System {
				own_name: true,
				..System::default()
			},
		);
	}
	let gaps = page(&mut records, &Scope::named(nowhere), None, 20)
		.await
		.unwrap();
	let boxel = &gaps.boxels[0];
	assert_eq!(boxel.name, None);
	assert_eq!(boxel.evidence.names, NameBasis::Unknown);
	assert_eq!(boxel.candidates[0].number, 1);
	assert_eq!(boxel.candidates[0].proposed_names, [] as [String; 0]);

	// A region that cuts through a boxel gives it a second name.
	let region = "Col 359 Sector IL-V c3-";
	let mut records = Synthetic::with(region, [0, 1, 4]);
	let cube = cube_of(region).unwrap();
	let sector = cube_name(cube, None).unwrap();
	records.boxel(&sector, [3]);
	let gaps = page(&mut records, &Scope::named(cube), None, 20)
		.await
		.unwrap();
	let boxel = &gaps.boxels[0];
	assert_eq!(boxel.name.as_deref(), Some(region));
	assert_eq!(boxel.candidates.len(), 1);
	assert_eq!(
		boxel.candidates[0].proposed_names,
		[format!("{region}2"), format!("{sector}2")]
	);

	// Without any generated name, the sector is the best guess.
	let mut records = Synthetic::default();
	records.systems.insert(
		SystemAddress::from_parts(cube, 1).unwrap(),
		System {
			own_name: true,
			..System::default()
		},
	);
	let gaps = page(&mut records, &Scope::named(cube), None, 20)
		.await
		.unwrap();
	let boxel = &gaps.boxels[0];
	assert_eq!(boxel.evidence.names, NameBasis::Assumed);
	assert_eq!(boxel.candidates[0].proposed_names, [format!("{sector}0")]);
}

#[tokio::test]
async fn a_very_high_number_is_searched_in_pages() {
	let name = "Wregoe BC-D d12-";
	let highest = (1 << 20) - 1;
	let mut records = Synthetic::with(name, [0, 3, highest]);
	let scope = named(name);
	let first = page(&mut records, &scope, None, 3).await.unwrap();
	assert_eq!(first.stopped_by, Some(Stop::Limit));
	assert!(!first.search_complete);
	assert_eq!(
		candidates(&first),
		[1, 2, 4].map(|number| format!("{name}{number}"))
	);
	let next = address_of(&format!("{name}5")).unwrap().to_string();
	assert_eq!(first.continue_at.as_deref(), Some(&*next));
	assert_eq!(first.boxels[0].evidence.missing_numbers, highest - 2);
	assert!(records.looked_up.len() as u64 <= LOOKUP);
	// The boxel is not finished before its last page.
	assert_eq!(first.finished, Finished::default());

	// Numbers that the map did not show take lookups but give no candidates.
	let mut records = Synthetic::with(name, [40_000]);
	for number in 0..40_000 {
		let address = SystemAddress::from_parts(cube_of(name).unwrap(), number).unwrap();
		records.systems.insert(
			address,
			System {
				is_misplaced: true,
				..System::default()
			},
		);
	}
	let first = page(&mut records, &scope, None, 3).await.unwrap();
	assert_eq!(first.stopped_by, Some(Stop::Lookups));
	assert_eq!(records.looked_up.len() as u64, MOST_LOOKUPS);
	let (found, _) = all(&mut records, &scope, 3).await;
	assert_eq!(found, [] as [String; 0]);
}

#[tokio::test]
async fn pages_add_up_to_the_whole_search() {
	let mut records = Synthetic::default();
	let mut expected = BTreeSet::new();
	let mut state = 7_u64;
	let mut random = |below: u64| {
		state = state
			.wrapping_mul(6_364_136_223_846_793_005)
			.wrapping_add(1_442_695_040_888_963_407);
		(state >> 33) % below
	};
	let bounds = Bounds {
		low_ly: [-90.0, -50.0, -300.0],
		high_ly: [120.0, 40.0, 60.0],
	};
	for _ in 0..150 {
		let size = u8::try_from(random(8)).unwrap();
		// Some of them are outside the bounds.
		let at = std::array::from_fn(|axis| {
			let edge = bounds.high_ly[axis] - bounds.low_ly[axis];
			#[expect(clippy::cast_precision_loss, reason = "a small number")]
			let part = random(1300) as f64 / 1000.0;
			bounds.low_ly[axis] + edge * part
		});
		let cube = Cube::at(size, at).unwrap();
		let is_inside = (0..3).all(|axis| {
			cube.corner_ly()[axis] < bounds.high_ly[axis]
				&& cube.far_corner_ly()[axis] > bounds.low_ly[axis]
		});
		let numbers: BTreeSet<_> = (0..4).map(|_| random(12)).collect();
		for &number in &numbers {
			let address = SystemAddress::from_parts(cube, number).unwrap();
			records.systems.insert(address, System::default());
		}
		if is_inside {
			expected.insert(cube);
		}
	}
	let expected: BTreeSet<_> = expected
		.into_iter()
		.flat_map(|cube| {
			let numbers = records.systems.keys().filter(|one| one.cube() == cube);
			let highest = numbers.map(|one| one.number()).max().unwrap();
			(0..highest).map(move |number| SystemAddress::from_parts(cube, number).unwrap())
		})
		.filter(|address| !records.systems.contains_key(address))
		.map(|address| generated_name(address, None).unwrap())
		.collect();
	assert!(expected.len() > 200);

	let scope = Scope::within(&bounds, &[]).unwrap();
	let (whole, finished) = all(&mut records, &scope, 100).await;
	let distinct: BTreeSet<_> = whole.iter().cloned().collect();
	assert_eq!(distinct.len(), whole.len());
	assert_eq!(distinct, expected);
	assert_eq!(finished.missing_numbers, whole.len() as u64);
	for limit in [1, 7] {
		assert_eq!(
			all(&mut records, &scope, limit).await,
			(whole.clone(), finished)
		);
	}
}

#[tokio::test]
async fn what_could_not_be_looked_up_is_no_gap() {
	let name = "Wregoe BC-D d12-";
	let scope = named(name);
	let mut records = Synthetic::with(name, [0, 1, 3, 1500, 3000]);
	records.lookups_in_time = Some(1);
	let gaps = page(&mut records, &scope, None, 100).await.unwrap();
	// Everything looked up is in the first page.
	assert_eq!(gaps.stopped_by, Some(Stop::Limit));
	records.lookups_in_time = Some(0);
	let from = gaps.continue_at.unwrap();
	let gaps = page(&mut records, &scope, Some(&from), 100).await.unwrap();
	assert_eq!(candidates(&gaps), [] as [String; 0]);
	assert_eq!(gaps.stopped_by, None);
	assert_eq!(gaps.continue_at, None);
	assert_eq!(gaps.unread.len(), 1);
	assert!(!gaps.search_complete);

	records.is_broken = true;
	let failure = page(&mut records, &scope, None, 100).await.unwrap_err();
	assert!(!failure.is::<Refused>());
}

#[tokio::test]
async fn parts_that_take_too_long_are_named_and_passed() {
	// Three blocks along x.
	let bounds = Bounds {
		low_ly: [0.0; 3],
		high_ly: [700.0, 10.0, 10.0],
	};
	let scope = Scope::within(&bounds, &[SizeClass::D, SizeClass::E]).unwrap();
	let blocks: Vec<_> = scope.steps().iter().map(Step::first).collect();
	assert_eq!(blocks.len(), 3);
	let mut records = Synthetic::default();
	for block in &blocks {
		let name = cube_name(block.cube(), None).unwrap();
		records.boxel(&name, [1]);
	}
	records.slow = vec![blocks[1].cube()];
	let first = page(&mut records, &scope, None, 20).await.unwrap();
	assert_eq!(first.boxels.len(), 1);
	assert_eq!(first.unread, []);
	assert_eq!(first.stopped_by, Some(Stop::Time));
	assert_eq!(first.continue_at, Some(blocks[1].to_string()));

	// A page that starts with the slow part has all the time for it, says that it
	// is missing and goes on.
	let second = page(&mut records, &scope, first.continue_at.as_deref(), 20)
		.await
		.unwrap();
	assert_eq!(second.boxels.len(), 1);
	assert_eq!(second.unread.len(), 1);
	assert_eq!(second.unread[0].size_classes, [SizeClass::D, SizeClass::E]);
	assert!(second.unread[0].bounds.low_ly[0] > 0.0);
	assert_eq!(second.continue_at, None);
	assert!(!second.search_complete);
}

#[test]
fn bounds_are_checked_and_touch_whole_boxels() {
	let bounds = |low_ly, high_ly| Bounds { low_ly, high_ly };
	for wrong in [
		bounds([0.0; 3], [0.0, 1.0, 1.0]),
		bounds([5.0; 3], [1.0; 3]),
		bounds([0.0; 3], [1280.5, 1.0, 1.0]),
		bounds([f64::NAN, 0.0, 0.0], [1.0; 3]),
		bounds([0.0; 3], [f64::INFINITY; 3]),
		bounds([-60_000.0; 3], [-59_900.0; 3]),
	] {
		let refused = Scope::within(&wrong, &[]).err().unwrap();
		assert!(refused.is::<Refused>(), "{wrong:?}: {refused}");
	}
	// A boxel's own bounds mean that boxel, those around it and those in it.
	let cube = Cube::at(5, [0.0; 3]).unwrap();
	let steps = Scope::within(&bounds_of(cube), &[]).unwrap().steps();
	assert_eq!(steps.len(), 3);
	assert_eq!(steps[0].bounds(), bounds_of(cube));
	assert_eq!(steps[0].sizes().collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
	assert_eq!(steps[1].large().map(Cube::size), Some(6));
	assert_eq!(steps[2].large().map(Cube::size), Some(7));
	// The most that a search can be about.
	let most = bounds([0.0; 3], [1280.0; 3]);
	assert!(Scope::within(&most, &[]).unwrap().steps().len() <= 125 + 27 + 8);
}

#[tokio::test]
async fn a_page_starts_only_where_the_search_looks() {
	let mut records = Synthetic::with("Wregoe BC-D d12-", [1]);
	let scope = named("Wregoe BC-D d12-");
	let elsewhere = address_of("Wregoe AA-A h0").unwrap().to_string();
	for from in [&*elsewhere, "", "-5", "Sol", "99999999999999999999"] {
		let refused = page(&mut records, &scope, Some(from), 5).await;
		assert!(refused.unwrap_err().is::<Refused>(), "{from:?}");
	}
}
