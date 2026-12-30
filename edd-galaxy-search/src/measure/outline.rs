//! What two answers to one request need to be compared, without what is in them.
//!
//! An outline tells rows apart by hashes with keys of this process. It has no name,
//! address or price of a row.
use super::Answer;
use crate::Near;
use serde_json::Value;
use std::{
	collections::{HashMap, HashSet},
	fmt,
	hash::{BuildHasher, Hash, Hasher, RandomState},
	sync::LazyLock,
};

/// The keys of the hashes, so that nobody can look up what a hash stands for.
static KEYS: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// Rows say their distance in hundredths of a light-year.
const ROUNDED: f64 = 0.01;

/// Of a row, what may differ because a search for something near the row had more or
/// less time.
const DETAILS: [&str; 2] = ["sell", "raw_material_trader"];
/// Of a row, what comes from a commander's journal.
const PRIVATE: &str = "technology_broker";

/// One answer, and where it was asked for.
#[derive(Clone, PartialEq)]
pub struct Outline {
	near: Near,
	lists: Vec<List>,
}

/// The place of a request must not reach a log.
impl fmt::Debug for Outline {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("Outline").finish_non_exhaustive()
	}
}

/// Rows in the order of the answer. Nothing is missing nearer than the radius.
#[derive(Clone, PartialEq)]
struct List {
	rows: Vec<Row>,
	searched_radius_ly: f64,
}

#[derive(Clone, Copy, PartialEq)]
struct Row {
	id: u64,
	/// All that the row says of itself, except for when it was reported.
	facts: u64,
	/// What was found near it.
	details: u64,
	distance_ly: f64,
}

/// What became of the best row. The later ones are the greater change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Winner {
	/// Neither answer has a row.
	Nothing,
	/// The same row, and nothing else was found near it.
	Same,
	/// The same row, with something else found near it.
	SameWithOtherDetails,
	/// The first answer had no row.
	Appeared,
	/// The first answer had another row. Also if the later one has none.
	Replaced,
}

/// How a later answer to a request differs from the first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Difference {
	/// The answers contradict each other in what both have searched, so the stored
	/// facts changed in between. The other fields then say nothing about time. If
	/// this is false, the facts may still have changed where it doesn't show.
	pub data_changed: bool,
	/// Whether the later search looked farther. In several lists, whether one did
	/// and none looked less far.
	pub looked_farther: bool,
	/// What became of the best row. Of several lists, the greatest change.
	pub winner: Winner,
	/// Rows that only the later answer has, of all lists together.
	pub new_rows: usize,
	/// Rows that only the first answer has, of all lists together.
	pub gone_rows: usize,
	/// Rows of both answers with something else found near them.
	pub other_details: usize,
	/// How many rows each answer has, of all lists together.
	pub rows: Both<usize>,
	/// Whether the later answer has as many rows as it may have, so that more
	/// matches can exist than it shows.
	pub is_full: bool,
	/// The share of the radius that each answer covers.
	pub shares: Both<f64>,
}

/// A number of the first answer and the same one of the later answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Both<T> {
	/// From the first answer.
	pub first: T,
	/// From the later answer.
	pub later: T,
}

impl Difference {
	/// Whether the later answer looked in the whole radius.
	#[must_use]
	pub fn is_whole_radius(&self) -> bool {
		self.shares.later >= 1.0
	}
}

impl Outline {
	pub(super) fn new(answer: &impl Answer, near: &Near) -> serde_json::Result<Self> {
		let lists = answer.lists()?.into_iter();
		Ok(Self {
			near: *near,
			lists: lists
				.map(|(rows, searched_radius_ly)| List {
					rows: rows.iter().map(Row::new).collect(),
					searched_radius_ly,
				})
				.collect(),
		})
	}

	/// The place that the request was answered for.
	#[must_use]
	pub fn center(&self) -> [f64; 3] {
		self.near.center
	}

	/// Compares the first answer with a later one to the same request.
	#[must_use]
	pub fn compare(&self, later: &Self) -> Difference {
		let limit = self.near.limit;
		let mut difference = Difference {
			data_changed: self.near != later.near || self.lists.len() != later.lists.len(),
			looked_farther: false,
			winner: Winner::Nothing,
			new_rows: 0,
			gone_rows: 0,
			other_details: 0,
			rows: Both {
				first: self.rows(),
				later: later.rows(),
			},
			is_full: later.lists.iter().any(|list| list.rows.len() >= limit),
			shares: Both {
				first: self.share(),
				later: later.share(),
			},
		};
		let mut nearer = false;
		for (first, later) in self.lists.iter().zip(&later.lists) {
			nearer |= later.searched_radius_ly < first.searched_radius_ly;
			difference.looked_farther |= later.searched_radius_ly > first.searched_radius_ly;
			first.compare(later, limit, &mut difference);
		}
		difference.looked_farther &= !nearer;
		difference
	}

	fn rows(&self) -> usize {
		self.lists.iter().map(|list| list.rows.len()).sum()
	}

	fn share(&self) -> f64 {
		let searched = self.lists.iter().map(|list| list.searched_radius_ly);
		super::share(searched.fold(f64::INFINITY, f64::min), self.near.radius_ly)
	}
}

impl List {
	fn compare(&self, later: &Self, limit: usize, difference: &mut Difference) {
		let first: HashMap<u64, &Row> = self.rows.iter().map(|row| (row.id, row)).collect();
		let kept: HashSet<u64> = later.rows.iter().map(|row| row.id).collect();
		// Of what the first search had seen, it answered with the best. So a search
		// that saw at least as much can find nothing else there, and leaves a row out
		// only for a better one.
		let as_far = later.searched_radius_ly >= self.searched_radius_ly;
		for row in &later.rows {
			let Some(before) = first.get(&row.id) else {
				difference.new_rows += 1;
				difference.data_changed |=
					as_far && row.distance_ly + ROUNDED <= self.searched_radius_ly;
				continue;
			};
			difference.data_changed |= before.facts != row.facts;
			difference.other_details += usize::from(before.details != row.details);
		}
		let gone = self.rows.iter().filter(|row| !kept.contains(&row.id));
		let gone = gone.count();
		difference.gone_rows += gone;
		difference.data_changed |= gone > 0 && as_far && later.rows.len() < limit;
		let winner = match (self.rows.first(), later.rows.first()) {
			(None, None) => Winner::Nothing,
			(None, Some(_)) => Winner::Appeared,
			(Some(first), Some(later)) if first.id == later.id => {
				if first.details == later.details {
					Winner::Same
				} else {
					Winner::SameWithOtherDetails
				}
			}
			(Some(_), _) => Winner::Replaced,
		};
		difference.winner = difference.winner.max(winner);
	}
}

impl Row {
	fn new(row: &Value) -> Self {
		let hash = |add: &dyn Fn(&mut dyn Hasher)| {
			let mut hasher = KEYS.build_hasher();
			add(&mut hasher);
			hasher.finish()
		};
		let distance = |row: &Value| row["distance_ly"].as_f64();
		// A trade is between two stations, and each has its own distance.
		let ends = [&row["first"], &row["second"]].map(distance);
		Self {
			id: hash(&|to| {
				for part in identity(row) {
					add(part, to);
				}
			}),
			facts: hash(&|to| add(row, to)),
			details: hash(&|to| {
				let best = &row["sell"]["best"];
				let trader = &row["raw_material_trader"]["station"];
				for part in [&best["station"]["id"], &best["sell_price"], &trader["id"]] {
					add(part, to);
				}
			}),
			distance_ly: match (distance(row), ends) {
				(Some(distance), _) => distance,
				(None, [Some(first), Some(second)]) => first.max(second),
				// Then it cannot contradict what was searched.
				_ => f64::INFINITY,
			},
		}
	}
}

/// What makes a row the same in two answers.
fn identity(row: &Value) -> Vec<&Value> {
	if row.get("id").is_some() {
		// A station, and what it trades if that was asked for.
		return vec![&row["id"], &row["commodity"], &row["material"]];
	}
	if row.get("first").is_some() {
		return vec![&row["first"]["id"], &row["second"]["id"]];
	}
	if row.get("address").is_some() {
		return vec![&row["address"]];
	}
	vec![
		&row["system"]["address"],
		&row["body_id"],
		&row["ring"]["ordinal"],
	]
}

/// Adds a value to a hash, without what is private, what depends on the time of a
/// search and when something was reported.
fn add(value: &Value, mut to: &mut dyn Hasher) {
	match value {
		Value::Null => to.write_u8(0),
		Value::Bool(value) => to.write_u8(1 + u8::from(*value)),
		Value::Number(value) => {
			to.write_u8(3);
			value.hash(&mut to);
		}
		Value::String(value) => {
			to.write_u8(4);
			value.hash(&mut to);
		}
		Value::Array(values) => {
			to.write_u8(5);
			to.write_usize(values.len());
			for value in values {
				add(value, to);
			}
		}
		Value::Object(fields) => {
			to.write_u8(6);
			for (name, value) in fields {
				if name.ends_with("_at") || name == PRIVATE || DETAILS.contains(&name.as_str()) {
					continue;
				}
				name.hash(&mut to);
				add(value, to);
			}
			to.write_u8(7);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Found;
	use serde_json::json;

	/// Systems by address and distance, as the best of what is within a radius.
	fn answer(rows: &[(u64, f64)], searched: f64) -> Outline {
		let rows = rows.iter().map(|(address, distance)| {
			json!({"address": address.to_string(), "distance_ly": distance, "population": 5})
		});
		outline(rows.collect(), searched)
	}

	fn outline(rows: Vec<Value>, searched_radius_ly: f64) -> Outline {
		let near = Near {
			center: [1.0, 2.0, 3.0],
			radius_ly: 100.0,
			limit: 3,
		};
		let found = Found {
			rows,
			search_complete: false,
			searched_radius_ly,
		};
		Outline::new(&found, &near).unwrap()
	}

	#[test]
	fn more_time_can_change_the_answer_or_not() {
		let first = answer(&[(1, 5.0)], 16.0);
		let same = first.compare(&answer(&[(1, 5.0), (2, 60.0)], 100.0));
		assert!(!same.data_changed && same.looked_farther && same.is_whole_radius());
		assert_eq!((same.winner, same.new_rows), (Winner::Same, 1));
		assert_eq!(same.rows, Both { first: 1, later: 2 });
		assert_eq!((same.shares.first, same.shares.later), (0.16, 1.0));
		assert!(!same.is_full, "two rows are all there are");

		let better = first.compare(&answer(&[(2, 60.0), (3, 70.0), (4, 80.0)], 100.0));
		assert!(!better.data_changed, "three better rows displaced it");
		assert_eq!(better.winner, Winner::Replaced);
		assert_eq!((better.new_rows, better.gone_rows), (3, 1));
		assert!(better.is_full);

		let nothing = answer(&[], 16.0);
		let appeared = nothing.compare(&answer(&[(2, 60.0)], 100.0));
		assert_eq!(appeared.winner, Winner::Appeared);
		assert!(!appeared.data_changed);
		let still = nothing.compare(&answer(&[], 40.0));
		assert_eq!(still.winner, Winner::Nothing);
		assert!(still.looked_farther && !still.is_whole_radius());
	}

	#[test]
	fn a_contradiction_is_changed_data() {
		let first = answer(&[(1, 5.0)], 16.0);
		for (later, why) in [
			(answer(&[(1, 5.0), (2, 9.0)], 100.0), "a row where none was"),
			(answer(&[(2, 60.0)], 100.0), "gone, with room for it"),
			(answer(&[(1, 6.0)], 100.0), "the row says something else"),
		] {
			assert!(first.compare(&later).data_changed, "{why}");
		}
		let rounded = first.compare(&answer(&[(1, 5.0), (2, 16.0)], 100.0));
		assert!(!rounded.data_changed, "it can be a little farther");
		// Whoever looked less far can miss a row, and have one that is not as good.
		let less = first.compare(&answer(&[(2, 3.0)], 8.0));
		assert!(!less.data_changed && !less.looked_farther);
	}

	#[test]
	fn times_private_facts_and_details_are_no_changed_data() {
		let row = |more: Value| {
			let mut row = json!({"id": "7", "distance_ly": 5.0, "commodity": "Gold"});
			row.as_object_mut()
				.unwrap()
				.extend(more.as_object().unwrap().clone());
			outline(vec![row], 16.0)
		};
		let first = row(json!({"updated_at": "2026-01-01T00:00:00Z",
			"technology_broker": {"status": "verified"}, "raw_material_trader": {"station": null}}));
		let later = row(json!({"updated_at": "2026-01-02T00:00:00Z",
			"raw_material_trader": {"station": {"id": "9"}}}));
		let found = first.compare(&later);
		assert!(!found.data_changed);
		assert_eq!(found.winner, Winner::SameWithOtherDetails);
		assert_eq!(found.other_details, 1);
		let other_good = json!({"commodity": "Silver"});
		assert_eq!(first.compare(&row(other_good)).winner, Winner::Replaced);
	}

	#[test]
	fn every_kind_of_row_has_an_identity() {
		let rows = [
			json!({"address": "1"}),
			json!({"id": "1", "commodity": "Gold"}),
			json!({"id": "1", "material": "Aerogel"}),
			json!({"first": {"id": "1"}, "second": {"id": "2"}}),
			json!({"system": {"address": "1"}}),
			json!({"system": {"address": "1"}, "body_id": 3}),
			json!({"system": {"address": "1"}, "body_id": 3, "ring": {"ordinal": 1}}),
			json!({"system": {"address": "1"}, "body_id": 3, "ring": {"ordinal": 2}}),
		];
		let ids: HashSet<u64> = rows.iter().map(|row| Row::new(row).id).collect();
		assert_eq!(ids.len(), rows.len());
		let trade = json!({"first": {"distance_ly": 4.0}, "second": {"distance_ly": 9.5}});
		assert_eq!(Row::new(&trade).distance_ly, 9.5);
	}

	#[test]
	fn an_outline_shows_nothing_of_a_request() {
		let shown = format!("{:?}", answer(&[(123_456, 5.0)], 16.0));
		assert_eq!(shown, "Outline { .. }");
	}
}
