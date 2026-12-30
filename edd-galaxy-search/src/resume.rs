//! Going on with a search that ran out of time, from the last shell it finished.
//!
//! A caller passes an [`Execution`] and gets a [`Checkpoint`] if a walk
//! ran out of time after at least one whole shell. The same search with the same
//! [`Near`] and this checkpoint begins at the next shell. The shell that was not
//! finished is read again from its start, and those before it are not read again.
//!
//! The answer is that of one uninterrupted search only while the data stay the same,
//! so a caller compares [`data_version`] before and after. [`obstacle`] says which
//! searches depend on more than the data.
use crate::{
	BodySearch, Near, SearchKind,
	measure::{self, category},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgConnection;

/// A row of an answer with what decides its place: the greatest rank is first, and of
/// equal ones the nearest.
#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
	pub rank: f64,
	pub distance_ly: f64,
	pub row: Value,
}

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
	/// The rows have to be in their order, the best first.
	#[must_use]
	pub fn new(near: Near, searched_radius_ly: f64, rows: Vec<Ranked>) -> Self {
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
			.map(|found| found.row.to_string().len())
			.sum()
	}
}

/// Continuation state for one invocation of a search, owned by its caller.
///
/// Ordinary calls do not allocate checkpoints. To offer continuation, pass a
/// fresh execution to a resumable search entry point. To resume, construct a
/// new execution from the preceding checkpoint and call the same search with
/// the same filters and area. Take the checkpoint after a successful partial
/// result; an errored or canceled execution must be discarded, not reused. The caller is responsible
/// for checking data version and request identity across invocations.
///
/// ```no_run
/// use edd_galaxy_search::{Execution, Near, SystemSearch, find_systems_with_execution};
/// use std::time::Duration;
///
/// # async fn search(db: &mut sqlx::PgConnection) -> anyhow::Result<()> {
/// let area = Near::new([0.0; 3], 100.0, 10)?;
/// let filter = SystemSearch::default();
/// let time = Duration::from_secs(1);
/// let mut execution = Execution::fresh();
/// let answer = find_systems_with_execution(db, &filter, &area, time, &mut execution).await?;
/// if !answer.search_complete {
///     if let Some(checkpoint) = execution.take_checkpoint() {
///         // After checking request identity and data version, use the same
///         // filter and area in another execution.
///         let _next = Execution::resume(checkpoint);
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default)]
pub struct Execution {
	mode: Mode,
	left: Option<Checkpoint>,
	walks: u32,
	observer: Option<crate::governor::Workload>,
	observing_systems: bool,
}

/// Resuming stays distinct after the incoming checkpoint is consumed, so a
/// second walk can never behave like a fresh one.
#[derive(Debug, Default)]
enum Mode {
	#[default]
	Ordinary,
	Fresh,
	Resumed(Option<Checkpoint>),
}

impl Execution {
	/// An ordinary search that does not save continuation state.
	#[must_use]
	pub fn ordinary() -> Self {
		Self::default()
	}

	/// Begin at the center, saving a checkpoint if a single walk stops early.
	#[must_use]
	pub fn fresh() -> Self {
		Self {
			mode: Mode::Fresh,
			..Self::default()
		}
	}

	/// Continue a previous invocation from the last finished shell.
	#[must_use]
	pub fn resume(checkpoint: Checkpoint) -> Self {
		Self {
			mode: Mode::Resumed(Some(checkpoint)),
			..Self::default()
		}
	}

	/// Construct a continuable invocation from an optional preceding checkpoint.
	#[must_use]
	pub fn from_checkpoint(checkpoint: Option<Checkpoint>) -> Self {
		checkpoint.map_or_else(Self::fresh, Self::resume)
	}

	/// Takes the checkpoint of this invocation, if exactly one walk stopped early after
	/// positive coverage.
	///
	/// A resumed timeout can retain the incoming checkpoint; callers offering new tokens
	/// must check for actual progress.
	pub fn take_checkpoint(&mut self) -> Option<Checkpoint> {
		self.left.take().filter(|_| self.walks == 1)
	}

	/// Attaches a workload that only observes the shell walk of a system search.
	///
	/// Only systems without name-prefix or survey logic use it; other searches ignore it.
	/// It does not affect checkpoint creation or search output.
	#[must_use]
	pub fn with_systems_observer(mut self, observer: crate::governor::Workload) -> Self {
		self.observer = Some(observer);
		self
	}

	pub(crate) fn observe_systems(&mut self, enabled: bool) {
		self.observing_systems = enabled;
	}

	pub(crate) fn observe_shell(
		&mut self,
		cells: usize,
		left: std::time::Duration,
	) -> Option<crate::governor::Operation> {
		self.observer
			.as_mut()
			.filter(|_| self.observing_systems)
			.map(|observer| observer.begin(cells, left, measure::current_pool_wait()))
	}

	/// Whether the search goes on rather than retrying alternative strategies.
	#[must_use]
	pub fn is_resumed(&self) -> bool {
		matches!(self.mode, Mode::Resumed(_))
	}

	/// Begin a walk. The saved state must belong to this area, and a resumed
	/// execution may never fall back to a second fresh walk.
	pub(crate) fn begin(&mut self, near: &Near) -> Result<Option<Checkpoint>> {
		self.walks = self.walks.saturating_add(1);
		self.left = None;
		let from = match &mut self.mode {
			Mode::Ordinary | Mode::Fresh => None,
			Mode::Resumed(from) => Some(
				from.take()
					.ok_or_else(|| anyhow::anyhow!("a search with several walks cannot go on"))?,
			),
		};
		ensure!(
			from.as_ref().is_none_or(|from| from.near == *near),
			"a checkpoint of another search"
		);
		Ok(from)
	}

	/// Keep only the last completed shell and its bounded best rows.
	pub(crate) fn stopped(&mut self, near: &Near, searched_radius_ly: f64, rows: &[Ranked]) {
		if !matches!(self.mode, Mode::Ordinary) && self.walks == 1 && searched_radius_ly > 0.0 {
			self.left = Some(Checkpoint::new(*near, searched_radius_ly, rows.to_vec()));
		}
	}

	/// Another strategy completed the answer; no checkpoint is needed.
	pub(crate) fn completed(&mut self) {
		self.left = None;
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

/// Why a search of this kind with this filter can't go on, or nothing if it can.
///
/// # Errors
/// Returns an error if the filter cannot be written as JSON.
pub fn obstacle<T: Serialize + Default>(kind: SearchKind, filter: &T) -> Result<Option<Obstacle>> {
	if !kind.is_resumable() {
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
		kind: SearchKind,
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
				of::<SystemSearch>(SearchKind::Systems, filter.clone()),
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
				of::<BodySearch>(SearchKind::Bodies, filter.clone()),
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
				of::<StationSearch>(SearchKind::Stations, filter.clone()),
				expected,
				"{filter}"
			);
			let nested = json!({"commodity": "gold", "station": filter});
			assert_eq!(
				of::<MarketSearch>(SearchKind::Markets, nested),
				expected,
				"{filter}"
			);
		}
		let aged = json!({"commodity": "gold", "max_market_age_hours": 5});
		assert_eq!(
			of::<MarketSearch>(SearchKind::Markets, aged),
			Some(RelativeTime)
		);
		let carriers = |filter| of::<CarrierMaterialSearch>(SearchKind::CarrierMaterials, filter);
		assert_eq!(
			carriers(json!({"material": "aerogel", "price_limit": 3})),
			None
		);
		assert_eq!(carriers(json!({"max_age_hours": 3})), Some(RelativeTime));
		// Two lists, or a search around each row.
		assert_eq!(
			of::<HotspotSearch>(SearchKind::Hotspots, json!({})),
			Some(UnsupportedSearch)
		);
		assert_eq!(field_obstacle("a_later_filter"), Some(UnsupportedSearch));
	}

	#[test]
	fn only_one_walk_leaves_a_checkpoint() {
		let near = Near::new([1.0; 3], 50.0, 2).unwrap();
		let row = Ranked {
			rank: 1.0,
			distance_ly: 3.0,
			row: json!({"name": "A"}),
		};
		let walk = |execution: &mut Execution, searched: f64| {
			execution.begin(&near).unwrap();
			execution.stopped(&near, searched, std::slice::from_ref(&row));
		};
		let mut fresh = Execution::fresh();
		walk(&mut fresh, 16.0);
		let left = fresh.take_checkpoint().unwrap();
		assert_eq!((left.near(), left.searched_radius_ly()), (near, 16.0));
		assert_eq!(left.bytes(), r#"{"name":"A"}"#.len());
		assert!(!format!("{left:?}").contains("1.0"), "{left:?}");
		let mut fresh = Execution::fresh();
		walk(&mut fresh, 0.0);
		assert_eq!(fresh.take_checkpoint(), None, "no shell was finished");
		let mut fresh = Execution::fresh();
		walk(&mut fresh, 16.0);
		walk(&mut fresh, 32.0);
		assert_eq!(fresh.take_checkpoint(), None, "two walks");
		let mut fresh = Execution::fresh();
		walk(&mut fresh, 16.0);
		fresh.completed();
		assert_eq!(
			fresh.take_checkpoint(),
			None,
			"another strategy completed the answer"
		);
		let mut ordinary = Execution::ordinary();
		walk(&mut ordinary, 16.0);
		assert_eq!(ordinary.take_checkpoint(), None);
		assert!(!ordinary.is_resumed());

		let elsewhere = Near::new([1.0; 3], 50.0, 3).unwrap();
		let mut resumed = Execution::resume(left.clone());
		assert!(resumed.is_resumed());
		resumed.begin(&elsewhere).unwrap_err();
		resumed.begin(&near).unwrap_err(); // never fall back
		let mut resumed = Execution::resume(left.clone());
		let begun = resumed.begin(&near).unwrap().unwrap();
		assert_eq!(begun, left);
		let (searched, rows) = begun.into_parts();
		resumed.stopped(&near, searched, &rows);
		assert_eq!(
			resumed.take_checkpoint(),
			Some(left),
			"timeout before progress retains saved state"
		);
		resumed.begin(&near).unwrap_err();
	}

	#[tokio::test]
	#[ignore = "starts an isolated PostgreSQL server"]
	async fn a_whole_answer_by_name_leaves_no_checkpoint() -> Result<()> {
		let mut server = edd_test_support::IsolatedPostgres::start().await?;
		let mut db = server.create_database().await?.connect().await?;
		edd_galaxy_store::install(&mut db).await?;
		let near = Near::new([0.0; 3], 100.0, 2)?;
		let mut execution = Execution::fresh();
		execution.begin(&near)?;
		execution.stopped(&near, 16.0, &[]);
		let search = SystemSearch {
			name_prefix: Some("Nowhere".into()),
			..SystemSearch::default()
		};
		// This looks up the name and does not walk.
		let time = std::time::Duration::from_secs(60);
		let found =
			crate::find_systems_with_execution(&mut db, &search, &near, time, &mut execution)
				.await?;
		assert!(found.search_complete);
		assert_eq!(execution.take_checkpoint(), None);
		drop(db);
		server.stop().await
	}

	#[tokio::test]
	async fn interleaved_executions_do_not_share_checkpoints() {
		let near = Near::new([0.0; 3], 100.0, 2).unwrap();
		let row = Ranked {
			rank: 1.0,
			distance_ly: 3.0,
			row: json!({"name": "A"}),
		};
		let incoming = Checkpoint::new(near, 16.0, vec![row.clone()]);
		let mut resumed = Execution::resume(incoming.clone());
		let mut fresh = Execution::fresh();
		tokio::join!(
			async {
				assert_eq!(resumed.begin(&near).unwrap(), Some(incoming));
				tokio::task::yield_now().await;
				resumed.stopped(&near, 32.0, std::slice::from_ref(&row));
			},
			async {
				assert_eq!(fresh.begin(&near).unwrap(), None);
				tokio::task::yield_now().await;
				fresh.stopped(&near, 16.0, &[]);
			},
		);
		assert_eq!(
			resumed.take_checkpoint().unwrap().searched_radius_ly(),
			32.0
		);
		assert_eq!(fresh.take_checkpoint().unwrap().searched_radius_ly(), 16.0);
	}
}
