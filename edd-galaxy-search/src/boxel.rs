//! Systems that are probably missing, from gaps in the numbers of a boxel.
//!
//! A boxel is a [`Cube`] of the galaxy with the systems of one size class, which
//! the game numbers from zero. If numbers 0, 1, 3 and 5 are known, somebody can
//! look for 2 and 4. A number counts as missing only after a lookup of its exact
//! address found nothing, so a system with a name of its own, one known only from
//! a route and one whose position is wrong all count as known.
//!
//! What a search reads is about whole boxels, also where the bounds of the request
//! cut through them. An answer ends after so many candidates, lookups or seconds,
//! and the next one goes on at the address where it ended.
use crate::{Refused, SearchError, place::locate, refuse, refuse_unless};
use anyhow::Result;
use edd_galaxy_model::{
	address::{Cube, SECTOR_LY, SystemAddress},
	names::{RegionId, address_of, cube_name, cube_of, generated_name},
};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use std::{
	collections::BTreeMap,
	time::{Duration, Instant},
};

mod records;
mod scope;

use records::{Group, Records, Stored};
use scope::{Scope, Step};

/// The largest edge of the bounds of a request in light-years.
const MOST_EDGE: f64 = SECTOR_LY;
/// Addresses that one answer looks up to see which are missing.
const MOST_LOOKUPS: u64 = 16_384;
/// Addresses in one lookup.
const LOOKUP: u64 = 1_024;

/// A size class of boxels, which is the letter in their names. An edge of `a` is 10
/// light-years, and each class doubles it, up to 1280 light-years for `h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SizeClass {
	/// Cubes with an edge of 10 light-years.
	A,
	/// Cubes with an edge of 20 light-years.
	B,
	/// Cubes with an edge of 40 light-years.
	C,
	/// Cubes with an edge of 80 light-years.
	D,
	/// Cubes with an edge of 160 light-years.
	E,
	/// Cubes with an edge of 320 light-years.
	F,
	/// Cubes with an edge of 640 light-years.
	G,
	/// Cubes with an edge of 1,280 light-years.
	H,
}

impl SizeClass {
	const ALL: [Self; 8] = [
		Self::A,
		Self::B,
		Self::C,
		Self::D,
		Self::E,
		Self::F,
		Self::G,
		Self::H,
	];

	fn of(size: u8) -> Self {
		Self::ALL[usize::from(size & 7)]
	}
}

/// A box in the galaxy, in light-years from Sol as `[x, y, z]`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Bounds {
	/// The corner with the lowest coordinates.
	pub low_ly: [f64; 3],
	/// The corner with the highest coordinates.
	pub high_ly: [f64; 3],
}

/// Where to look for gaps. Give either `boxel` or `bounds`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct GapSearch {
	/// One boxel: its name up to the number of a system, such as `Wregoe AA-A h` or
	/// `Wregoe BC-D d12-`, or the name or address of any system in it.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub boxel: Option<String>,
	/// Every boxel that this box touches, up to 1280 light-years along each edge.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub bounds: Option<Bounds>,
	/// Only boxels of these size classes in `bounds`, `a` to `h`. All if left out.
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub size_classes: Vec<SizeClass>,
	/// Most candidates to answer with, 1 to 100, 20 if left out.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub limit: Option<usize>,
	/// `continue_at` of the answer before, with the rest of the request as it was.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub continue_at: Option<String>,
}

/// One page of missing numbers in boxels, in the same order each time.
///
/// [`find_gaps`] explains the terms.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Gaps {
	/// The boxels with candidates on this page. A boxel that the request names is
	/// here also without any.
	pub boxels: Vec<Boxel>,
	/// Sums of the boxels that this page finished, also those without a gap. Each
	/// boxel is finished on one page, so the pages of a search add up.
	pub finished: Finished,
	/// Parts that took too long to read. Nothing is known about gaps in them.
	pub unread: Vec<Unread>,
	/// The classes of this search in which only the numbers below 4,096 are read, `g` and
	/// `h`. See [`find_gaps`].
	pub limited_size_classes: Vec<SizeClass>,
	/// Whether this is the last page, everything on it was read, and no class is limited.
	///
	/// It is about this page only. An earlier one can have parts in [`Gaps::unread`].
	pub search_complete: bool,
	/// Why this page ended before the search did. `None` on the last page.
	pub stopped_by: Option<Stop>,
	/// The address where the next page starts, for [`GapSearch::continue_at`]. `None` on
	/// the last page.
	pub continue_at: Option<String>,
	/// A fixed text for whoever reads the answer. It says what a candidate means.
	pub note: &'static str,
}

/// Why a page of [`find_gaps`] is not the last one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stop {
	/// The page has as many candidates as the request allows.
	Limit,
	/// The page looked up as many addresses as it may.
	Lookups,
	/// The time that the caller gave was up.
	Time,
}

/// Sums of the boxels that a page of [`find_gaps`] finished.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Finished {
	/// Boxels with at least one known system.
	pub boxels: u64,
	/// Systems that the catalog has in these boxels.
	pub known_systems: u64,
	/// Numbers below the highest known one of their boxel without a known system.
	pub missing_numbers: u64,
}

/// Boxels that a page of [`find_gaps`] could not read in time.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unread {
	/// The box that they are in.
	pub bounds: Bounds,
	/// The size classes that were not read there.
	pub size_classes: Vec<SizeClass>,
}

/// One boxel with what is known about it and what is missing.
///
/// [`find_gaps`] explains what a boxel is. Its cube is a
/// [`Cube`](edd_galaxy_model::address::Cube) of the model.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Boxel {
	/// How the names of its systems start, if that is known.
	pub name: Option<String>,
	/// The letter in the names of its systems, which also gives its edge.
	pub size_class: SizeClass,
	/// A candidate can be anywhere in here.
	pub bounds: Bounds,
	/// What the catalog has about the boxel.
	pub evidence: Evidence,
	/// The missing numbers on this page, lowest first. The next page can go on with the
	/// same boxel. Empty only in a boxel that the request names.
	pub candidates: Vec<Candidate>,
}

/// What the catalog says about one boxel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Evidence {
	/// Systems that the catalog has in the boxel. In a class of
	/// [`Gaps::limited_size_classes`], these and all other numbers here are only about
	/// systems with a number below 4,096.
	pub known_systems: u64,
	/// Known systems that have a name of their own.
	pub own_names: u64,
	/// Known systems of which nobody knows when they were last visited, for example
	/// because only plotted routes name them.
	pub undated: u64,
	/// The highest number of a known system. `None` if no system is known. The numbers
	/// above it are unknown, not missing.
	pub highest_number: Option<u64>,
	/// Whether a higher number than [`Evidence::highest_number`] can be known. It is true
	/// in a class of [`Gaps::limited_size_classes`].
	pub highest_is_minimum: bool,
	/// Numbers below the highest without a known system in this boxel.
	pub missing_numbers: u64,
	/// How sure it is that the game uses the proposed names here.
	pub names: NameBasis,
}

/// How sure the names are that are proposed for the candidates of a boxel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NameBasis {
	/// Known systems of the boxel have names like this.
	Reported,
	/// The sector has this name, but no known system of the boxel shows that the
	/// game uses it here.
	Assumed,
	/// Nobody knows how the game names systems here.
	Unknown,
}

/// A system that is probably missing in the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
	/// The number that it would have in its boxel.
	pub number: u64,
	/// The address that the system would have, as a decimal string.
	pub address: String,
	/// Names to look for in the game, the likeliest first. A boxel can have more
	/// than one where a named region cuts through it, and none if the name of its
	/// sector is unknown.
	pub proposed_names: Vec<String>,
	/// Why the number counts as missing, as a sentence for people.
	pub reason: String,
}

const NOTE: &str = "A candidate is a number without a public record, not proof that the system \
	exists. Its position is unknown apart from the bounds of the boxel. Look for the name in the \
	galaxy map of the game. Numbers above the highest known one and boxels without a known system \
	are unknown. For limited_size_classes only numbers 0 through 4095 are checked.";

/// Finds systems that are probably missing in the catalog, by gaps in their numbers.
///
/// A **boxel** is a cube of the galaxy with the systems of one [size class](SizeClass).
/// The game numbers these systems from zero, and the number is part of a system's
/// address. If the numbers 0, 1, 3 and 5 of a boxel are known, somebody can look for 2
/// and 4 in the galaxy map. Such a missing number is a **candidate**. It is not proof
/// that the system exists.
///
/// A number counts as missing only after a lookup of its exact address found nothing.
/// Numbers above the highest known one are not candidates. For how many systems may be
/// there, see [`boxel_estimate`](crate::boxel_estimate).
///
/// One call answers with one page. The page ends when it has as many candidates as the
/// request allows, when it looked up 16,384 addresses, or when `time` is up. If
/// [`Gaps::continue_at`] is set, repeat the request with it for the next page.
///
/// What the answer says about a boxel is about the whole boxel, also where the bounds of
/// the request cut through it.
///
/// In the classes `g` and `h`, only the numbers below 4,096 are read, because such a boxel
/// is too large to read it all. A higher number is neither known nor missing for this
/// search, so [`Gaps::search_complete`] stays false.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request does not have exactly one of a boxel
/// and bounds, if a number is outside its range, if the boxel is unknown, or if
/// [`GapSearch::continue_at`] is from another search. Returns [`SearchError::Execution`]
/// if the database fails.
pub async fn find_gaps(
	db: &mut PgConnection,
	request: &GapSearch,
	time: Duration,
) -> Result<Gaps, SearchError> {
	let end = Instant::now() + time;
	let limit = request.limit.unwrap_or(20);
	refuse_unless!((1..=100).contains(&limit), "the limit must be 1 to 100");
	let scope = match (&request.boxel, &request.bounds) {
		(Some(boxel), None) => {
			refuse_unless!(
				request.size_classes.is_empty(),
				"a boxel has one size class, so size_classes needs bounds"
			);
			Scope::named(find_cube(db, boxel).await?)
		}
		(None, Some(bounds)) => Scope::within(bounds, &request.size_classes)?,
		_ => return Err(refuse("give either boxel or bounds").into()),
	};
	let from = request.continue_at.as_deref().map(address).transpose()?;
	Ok(search(&mut Stored(db), &scope, from, limit, end).await?)
}

/// The cube of a boxel or of a system in it.
async fn find_cube(db: &mut PgConnection, text: &str) -> Result<Cube, SearchError> {
	let text = text.trim();
	refuse_unless!(
		!text.is_empty() && text.len() <= 256 && !text.contains('\0'),
		"the name of a boxel must have 1 to 256 bytes"
	);
	if let Some(cube) = cube_of(text) {
		return Ok(cube);
	}
	if text.bytes().all(|byte| byte.is_ascii_digit()) {
		return Ok(address(text)?.cube());
	}
	if let Some(address) = address_of(text) {
		return Ok(address.cube());
	}
	let place = locate(db, text).await?.ok_or_else(|| {
		refuse(format!(
			"unknown boxel {text:?}: write it like \"Wregoe AA-A h\" or \"Wregoe BC-D d12-\", \
				or give a known system or an address in it"
		))
	})?;
	Ok(place.address.cube())
}

fn address(text: &str) -> Result<SystemAddress, Refused> {
	text.parse()
		.ok()
		.and_then(SystemAddress::new)
		.ok_or_else(|| refuse(format!("{text:?} is not the address of a system")))
}

/// A page while the search fills it.
struct Page {
	answer: Gaps,
	/// Candidates that still have a place.
	room: usize,
	lookups: u64,
}

impl Page {
	fn stop(mut self, stop: Stop, at: SystemAddress) -> Gaps {
		self.answer.stopped_by = Some(stop);
		self.answer.continue_at = Some(at.to_string());
		self.answer
	}
}

/// What is known about one boxel before its missing numbers are looked up.
struct Found {
	cube: Cube,
	evidence: Evidence,
	/// Regions that name its systems, or nothing for the sector.
	namings: Vec<Option<RegionId>>,
}

async fn search(
	records: &mut impl Records,
	scope: &Scope,
	from: Option<SystemAddress>,
	limit: usize,
	end: Instant,
) -> Result<Gaps> {
	let left = || end.saturating_duration_since(Instant::now());
	let mut page = Page {
		answer: Gaps {
			boxels: Vec::new(),
			finished: Finished::default(),
			unread: Vec::new(),
			limited_size_classes: scope.limited_size_classes(),
			search_complete: false,
			stopped_by: None,
			continue_at: None,
			note: NOTE,
		},
		room: limit,
		lookups: 0,
	};
	let steps = scope.steps();
	let first = match from {
		Some(from) => steps
			.iter()
			.position(|step| step.contains(from.cube()))
			.ok_or_else(|| refuse("continue_at is not from a search like this one"))?,
		None => 0,
	};
	for (index, step) in steps.iter().enumerate().skip(first) {
		// The first part must leave time for lookups, or every page could end where
		// it began.
		let time = if index == first {
			left() * 3 / 4
		} else {
			left()
		};
		let Some(groups) = records.groups(step, time).await? else {
			// With all the time a page has, trying again would not help.
			if index == first {
				page.answer.unread.push(step.unread());
				continue;
			}
			return Ok(page.stop(Stop::Time, step.first()));
		};
		for found in gather(step, &groups, scope.is_named) {
			let start = match from {
				Some(from) if found.cube < from.cube() && index == first => continue,
				Some(from) if found.cube == from.cube() => from.number(),
				_ => 0,
			};
			if let Some((stop, at)) = check(records, &mut page, &found, start, scope, end).await? {
				// A retry of the same batch with a fresh budget still timed out.
				// Leave this part explicitly unread instead of returning a stuck cursor.
				if stop == Stop::Time && from == Some(at) {
					page.answer.unread.push(step.unread());
					break;
				}
				return Ok(page.stop(stop, at));
			}
			if found.evidence.known_systems > 0 {
				let finished = &mut page.answer.finished;
				finished.boxels += 1;
				finished.known_systems += found.evidence.known_systems;
				finished.missing_numbers += found.evidence.missing_numbers;
			}
		}
	}
	page.answer.search_complete =
		page.answer.unread.is_empty() && page.answer.limited_size_classes.is_empty();
	Ok(page.answer)
}

/// Adds the candidates of one boxel from a number on. Returns where and why it
/// ended if that was too early.
async fn check(
	records: &mut impl Records,
	page: &mut Page,
	found: &Found,
	start: u64,
	scope: &Scope,
	end: Instant,
) -> Result<Option<(Stop, SystemAddress)>> {
	if scope.is_named {
		page.answer.boxels.push(found.boxel());
	}
	let highest = found.evidence.highest_number.unwrap_or(0);
	// As many systems as numbers up to the highest leave no gap.
	if found.evidence.missing_numbers == 0 {
		return Ok(None);
	}
	let mut number = start;
	while number < highest {
		let numbers = number..highest.min(number + LOOKUP);
		let addresses: Vec<_> = numbers
			.filter_map(|number| SystemAddress::from_parts(found.cube, number))
			.collect();
		let Some(&at) = addresses.first() else {
			break;
		};
		page.lookups += addresses.len() as u64;
		if page.lookups > MOST_LOOKUPS {
			return Ok(Some((Stop::Lookups, at)));
		}
		let left = end.saturating_duration_since(Instant::now());
		let Some(known) = records.known(&addresses, left).await? else {
			return Ok(Some((Stop::Time, at)));
		};
		number += addresses.len() as u64;
		for address in addresses {
			if known.contains(&address) {
				continue;
			}
			if page.room == 0 {
				return Ok(Some((Stop::Limit, address)));
			}
			page.room -= 1;
			let boxels = &mut page.answer.boxels;
			let boxel = match boxels.last_mut() {
				Some(last) if last.bounds == bounds_of(found.cube) => last,
				_ => {
					boxels.push(found.boxel());
					let last = boxels.len() - 1;
					&mut boxels[last]
				}
			};
			boxel.candidates.push(found.candidate(address, highest));
		}
	}
	Ok(None)
}

fn bounds_of(cube: Cube) -> Bounds {
	Bounds {
		low_ly: cube.corner_ly(),
		high_ly: cube.far_corner_ly(),
	}
}

impl Found {
	fn boxel(&self) -> Boxel {
		Boxel {
			name: self
				.namings
				.iter()
				.find_map(|&naming| cube_name(self.cube, naming)),
			size_class: SizeClass::of(self.cube.size()),
			bounds: bounds_of(self.cube),
			evidence: self.evidence.clone(),
			candidates: Vec::new(),
		}
	}

	fn candidate(&self, address: SystemAddress, highest: u64) -> Candidate {
		let number = address.number();
		Candidate {
			number,
			address: address.to_string(),
			proposed_names: self
				.namings
				.iter()
				.filter_map(|&naming| generated_name(address, naming))
				.collect(),
			reason: format!(
				"No public record has the address of number {number}, but number {highest} of the same boxel is known."
			),
		}
	}
}

/// Puts together what is known about each boxel of a step, in their order.
fn gather(step: &Step, groups: &[Group], is_named: bool) -> Vec<Found> {
	let mut cubes: BTreeMap<Cube, Vec<&Group>> = BTreeMap::new();
	if is_named {
		cubes.insert(step.first().cube(), Vec::new());
	}
	for group in groups {
		// Cells of the map reach over the edge of the step.
		if step.contains(group.highest.cube()) {
			cubes.entry(group.highest.cube()).or_default().push(group);
		}
	}
	cubes
		.into_iter()
		.map(|(cube, groups)| Found::new(cube, &groups))
		.collect()
}

impl Found {
	fn new(cube: Cube, groups: &[&Group]) -> Self {
		let sum = |count: fn(&Group) -> u64| groups.iter().map(|group| count(group)).sum::<u64>();
		let known_systems = sum(|group| group.systems);
		let highest_number = groups.iter().map(|group| group.highest.number()).max();
		let mut counts: BTreeMap<Option<RegionId>, u64> = BTreeMap::new();
		for group in groups.iter().filter(|group| !group.own_name) {
			*counts.entry(group.region).or_default() += group.systems;
		}
		let mut namings: Vec<_> = counts.into_iter().collect();
		// Of two that name as many, the sector or the lower region ID comes first.
		namings.sort_by_key(|&(_, systems)| std::cmp::Reverse(systems));
		let mut namings: Vec<_> = namings
			.into_iter()
			.map(|(naming, _)| naming)
			.filter(|&naming| cube_name(cube, naming).is_some())
			.collect();
		let names = if !namings.is_empty() {
			NameBasis::Reported
		} else if cube_name(cube, None).is_some() {
			namings.push(None);
			NameBasis::Assumed
		} else {
			NameBasis::Unknown
		};
		Self {
			cube,
			evidence: Evidence {
				known_systems,
				own_names: sum(|group| if group.own_name { group.systems } else { 0 }),
				undated: sum(|group| group.undated),
				highest_number,
				highest_is_minimum: scope::is_large(cube.size()),
				missing_numbers: highest_number
					.map_or(0, |highest| (highest + 1).saturating_sub(known_systems)),
				names,
			},
			namings,
		}
	}
}

impl Bounds {
	/// First and last cubes with positive overlap. Every face of a cube is at a
	/// whole light-year, so use the last whole coordinate below the open end.
	/// This also works at the far edge of the grid and for very thin slices.
	pub(crate) fn cubes(&self, size: u8) -> Option<(Cube, Cube)> {
		let low = Cube::at(size, self.low_ly.map(f64::floor))?;
		let high = Cube::at(size, self.high_ly.map(|at| at.ceil() - 1.0))?;
		Some((low, high))
	}
}

#[cfg(test)]
mod tests;
