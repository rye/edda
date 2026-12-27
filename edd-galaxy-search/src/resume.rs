//! Going on with a search that ran out of time, from the last shell it finished.
//!
//! A caller runs a search inside [`resumable`] and gets a [`Checkpoint`] if a walk
//! ran out of time after at least one whole shell. The same search with the same
//! [`Near`] and this checkpoint begins at the next shell. The shell that was not
//! finished is read again from its start, and those before it are not read again.
//!
//! The answer is that of one uninterrupted search only while the data stay the same,
//! so a caller compares [`data_version`] before and after. [`obstacle`] says which
//! searches depend on more than the data.
use crate::{
	BodySearch, Near,
	measure::{self, category},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgConnection;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

tokio::task_local! {
	static WALK: Slot;
}

/// A row of an answer with what decides its place: its rank and its distance.
pub(crate) type Ranked = (f64, f64, Value);

/// What a walk had after its last whole shell.
#[derive(Clone, PartialEq)]
pub struct Checkpoint {
	near: Near,
	searched_radius_ly: f64,
	/// The best so far, in the order of the answer.
	rows: Vec<Ranked>,
}

impl std::fmt::Debug for Checkpoint {
	/// Without the place, which can be the commander's.
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Checkpoint")
			.field("searched_radius_ly", &self.searched_radius_ly)
			.field("rows", &self.rows.len())
			.finish_non_exhaustive()
	}
}

impl Checkpoint {
	/// The rows are each with its rank and distance, the best first.
	#[must_use]
	pub fn new(near: Near, searched_radius_ly: f64, rows: Vec<(f64, f64, Value)>) -> Self {
		Self {
			near,
			searched_radius_ly,
			rows,
		}
	}

	pub(crate) fn into_parts(self) -> (f64, Vec<Ranked>) {
		(self.searched_radius_ly, self.rows)
	}

	/// Where the search looks. Going on needs exactly this.
	#[must_use]
	pub fn near(&self) -> Near {
		self.near
	}

	/// Nothing nearer is read again.
	#[must_use]
	pub fn searched_radius_ly(&self) -> f64 {
		self.searched_radius_ly
	}

	/// About how much memory the rows take, as the length of their JSON.
	#[must_use]
	pub fn bytes(&self) -> usize {
		self.rows
			.iter()
			.map(|(.., row)| row.to_string().len())
			.sum()
	}
}

#[derive(Default)]
struct Progress {
	from: Option<Checkpoint>,
	left: Option<Checkpoint>,
	walks: u32,
}

#[derive(Clone)]
struct Slot {
	/// The search goes on, so ways that look everywhere at once are not tried again.
	is_resumed: bool,
	progress: Arc<Mutex<Progress>>,
}

impl Slot {
	fn lock(&self) -> MutexGuard<'_, Progress> {
		self.progress.lock().unwrap_or_else(PoisonError::into_inner)
	}
}

/// Runs a search, from a checkpoint if there is one. Also answers the checkpoint of
/// the search, if it ran out of time and can go on.
///
/// A search that walks more than once, or not at all, has no checkpoint. None of
/// those has a [`kind`](obstacle) that can go on.
pub async fn resumable<F: Future>(
	from: Option<Checkpoint>,
	search: F,
) -> (F::Output, Option<Checkpoint>) {
	let slot = Slot {
		is_resumed: from.is_some(),
		progress: Arc::new(Mutex::new(Progress {
			from,
			..Progress::default()
		})),
	};
	let found = WALK.scope(slot.clone(), search).await;
	let mut progress = slot.lock();
	let left = progress.left.take().filter(|_| progress.walks == 1);
	drop(progress);
	(found, left)
}

/// Whether the search in progress goes on from a checkpoint.
pub(crate) fn is_resumed() -> bool {
	WALK.try_with(|slot| slot.is_resumed).unwrap_or(false)
}

/// Begins a walk. Answers the checkpoint to begin from, if there is one.
pub(crate) fn begin(near: &Near) -> Result<Option<Checkpoint>> {
	let from = WALK.try_with(|slot| {
		let mut progress = slot.lock();
		progress.walks += 1;
		progress.left = None;
		let from = progress.from.take();
		// A second walk would begin again at the center and mix its rows in.
		ensure!(
			!slot.is_resumed || from.is_some(),
			"a search with several walks cannot go on"
		);
		Ok(from)
	});
	let from = from.unwrap_or(Ok(None))?;
	ensure!(
		from.as_ref().is_none_or(|from| from.near == *near),
		"a checkpoint of another search"
	);
	Ok(from)
}

/// Keeps where a walk ran out of time.
pub(crate) fn stopped(near: &Near, searched_radius_ly: f64, rows: &[Ranked]) {
	// Before the first whole shell there is nothing to go on from.
	if searched_radius_ly > 0.0 {
		let _none = WALK.try_with(|slot| {
			slot.lock().left = Some(Checkpoint::new(*near, searched_radius_ly, rows.to_vec()));
		});
	}
}

/// Which transactions a statement can see. While it stays the same, every table has
/// the same rows.
///
/// It names all transactions that had ended, in any database of the server. So it
/// also changes with a write that has nothing to do with a search, but never misses
/// one that has. The default is the version of no data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataVersion {
	snapshot: String,
	/// When the server started. Another server has other transaction numbers.
	server: DateTime<Utc>,
}

/// Reads the version of the data. It writes nothing and holds no transaction.
///
/// If it is the same before and after some statements, they all saw the same data:
/// a transaction that has ended stays so, and thus none ended in between.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn data_version(db: &mut PgConnection) -> Result<DataVersion> {
	let _measured = measure::statement();
	let (snapshot, server) =
		sqlx::query_as("SELECT pg_current_snapshot()::text, pg_postmaster_start_time()")
			.fetch_one(db)
			.await?;
	Ok(DataVersion { snapshot, server })
}

/// Why a search can only start over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Obstacle {
	/// It is not one walk from the inside out, or has a filter that nobody has
	/// checked for this.
	UnsupportedSearch,
	/// What matches depends on the time of the search, so rows of finished shells
	/// can stop to match while the data stay the same.
	RelativeTime,
	/// What matches depends on the commander's journal, which [`DataVersion`] does
	/// not cover.
	PrivateEvidence,
}

/// The searches in [`measure::KINDS`] that are one walk from the inside out.
pub const RESUMABLE_KINDS: [&str; 6] = [
	"systems",
	"bodies",
	"stations",
	"markets",
	"carrier-materials",
	"colonies",
];

/// Why a search of this kind with this filter can't go on, or nothing if it can.
///
/// # Errors
/// Returns an error if the filter cannot be written as JSON.
pub fn obstacle<T: Serialize + Default>(kind: &str, filter: &T) -> Result<Option<Obstacle>> {
	if !RESUMABLE_KINDS.contains(&kind) {
		return Ok(Some(Obstacle::UnsupportedSearch));
	}
	check(
		&serde_json::to_value(filter)?,
		&serde_json::to_value(T::default())?,
	)
}

fn check(filter: &Value, default: &Value) -> Result<Option<Obstacle>> {
	for (field, value) in filter.as_object().into_iter().flatten() {
		let usual = default.get(field).unwrap_or(&Value::Null);
		if value == usual {
			continue;
		}
		let found = match (field.as_str(), value) {
			("station", station) => check(station, usual)?,
			("bodies", Value::Array(counts)) => {
				let usual = serde_json::to_value(BodySearch::default())?;
				let mut found = None;
				for count in counts {
					found = found.or(check(&count["like"], &usual)?);
				}
				found
			}
			(field, _) => field_obstacle(field),
		};
		if found.is_some() {
			return Ok(found);
		}
	}
	Ok(None)
}

/// A field that nobody has put in a category is an obstacle until somebody does.
fn field_obstacle(field: &str) -> Option<Obstacle> {
	match field {
		"order" => return None,
		"hide_completed" | "technology_broker_type" | "max_broker_evidence_age_hours" => {
			return Some(Obstacle::PrivateEvidence);
		}
		_ => {}
	}
	match category(field) {
		// The last two count recent scans without footfall in each row.
		Some("age" | "footfall" | "survey" | "catalog") => Some(Obstacle::RelativeTime),
		None | Some("other") => Some(Obstacle::UnsupportedSearch),
		Some(_) => None,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{CarrierMaterialSearch, HotspotSearch, MarketSearch, StationSearch, SystemSearch};
	use serde::de::DeserializeOwned;
	use serde_json::json;

	fn of<T: DeserializeOwned + Serialize + Default>(
		kind: &str,
		filter: Value,
	) -> Option<Obstacle> {
		obstacle(kind, &serde_json::from_value::<T>(filter).unwrap()).unwrap()
	}

	#[test]
	fn a_search_goes_on_only_if_it_depends_on_the_data_alone() {
		use Obstacle::{PrivateEvidence, RelativeTime, UnsupportedSearch};
		for (filter, expected) in [
			(json!({}), None),
			(
				json!({"star_classes": ["K"], "min_population": 1, "name_prefix": "Col"}),
				None,
			),
			(
				json!({"bodies": [{"like": {"landable": true, "order": "value"}}]}),
				None,
			),
			(json!({"max_age_hours": 3}), Some(RelativeTime)),
			(json!({"min_age_hours": 3}), Some(RelativeTime)),
			(json!({"survey": "overview"}), Some(RelativeTime)),
			(json!({"catalog": ["undated"]}), Some(RelativeTime)),
			(
				json!({"bodies": [{"like": {}}, {"like": {"no_footfall": true}}]}),
				Some(RelativeTime),
			),
			(
				json!({"bodies": [{"like": {"hide_completed": true}}]}),
				Some(PrivateEvidence),
			),
		] {
			assert_eq!(
				of::<SystemSearch>("systems", filter.clone()),
				expected,
				"{filter}"
			);
		}
		for (filter, expected) in [
			(json!({"min_value_cr": 0, "order": "value"}), None),
			(json!({"no_footfall": false, "hide_completed": false}), None),
			(json!({"no_footfall": true}), Some(RelativeTime)),
			(json!({"max_age_hours": 0}), Some(RelativeTime)),
			(json!({"hide_completed": true}), Some(PrivateEvidence)),
		] {
			assert_eq!(
				of::<BodySearch>("bodies", filter.clone()),
				expected,
				"{filter}"
			);
		}
		for (filter, expected) in [
			(json!({"services": ["dock"], "min_pad": "large"}), None),
			(
				json!({"technology_broker_type": "human"}),
				Some(PrivateEvidence),
			),
		] {
			assert_eq!(
				of::<StationSearch>("stations", filter.clone()),
				expected,
				"{filter}"
			);
			let nested = json!({"commodity": "gold", "station": filter});
			assert_eq!(of::<MarketSearch>("markets", nested), expected, "{filter}");
		}
		let aged = json!({"commodity": "gold", "max_market_age_hours": 5});
		assert_eq!(of::<MarketSearch>("markets", aged), Some(RelativeTime));
		let carriers = |filter| of::<CarrierMaterialSearch>("carrier-materials", filter);
		assert_eq!(
			carriers(json!({"material": "aerogel", "price_limit": 3})),
			None
		);
		assert_eq!(carriers(json!({"max_age_hours": 3})), Some(RelativeTime));
		// Two lists, or a search around each row.
		assert_eq!(
			of::<HotspotSearch>("hotspots", json!({})),
			Some(UnsupportedSearch)
		);
		assert_eq!(field_obstacle("a_later_filter"), Some(UnsupportedSearch));
	}

	#[tokio::test]
	async fn only_one_walk_leaves_a_checkpoint() {
		let near = Near {
			center: [1.0; 3],
			radius_ly: 50.0,
			limit: 2,
		};
		let row = (1.0, 3.0, json!({"name": "A"}));
		let walk = |searched: f64| {
			begin(&near).unwrap();
			stopped(&near, searched, std::slice::from_ref(&row));
		};
		let ((), left) = resumable(None, async { walk(16.0) }).await;
		let left = left.unwrap();
		assert_eq!((left.near(), left.searched_radius_ly()), (near, 16.0));
		assert_eq!(left.bytes(), r#"{"name":"A"}"#.len());
		assert!(!format!("{left:?}").contains("1.0"), "{left:?}");
		let ((), none) = resumable(None, async { walk(0.0) }).await;
		assert_eq!(none, None, "no shell was finished");
		let ((), none) = resumable(None, async {
			walk(16.0);
			walk(16.0);
		})
		.await;
		assert_eq!(none, None);
		// Outside of all this a walk begins at the center, as ever.
		assert_eq!(begin(&near).unwrap(), None);
		assert!(!is_resumed());

		let elsewhere = Near { limit: 3, ..near };
		resumable(Some(left.clone()), async {
			assert!(is_resumed());
			begin(&elsewhere).unwrap_err();
		})
		.await;
		resumable(Some(left.clone()), async {
			assert_eq!(begin(&near).unwrap(), Some(left));
			begin(&near).unwrap_err();
		})
		.await;
	}
}
