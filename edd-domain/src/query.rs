//! What a program with read access can ask the server.
//!
//! Each struct whose name ends with `Query` holds the parameters of one HTTP address,
//! which its comment names. They are sent in the URL, as in
//! `GET /v1/commander/trades?view=cargo&limit=10`. The MCP server has a tool for each of
//! them except [`ConstructionSourcesQuery`]. The answers are not defined here.
//!
//! # Whose data
//!
//! The requests under `/v1/commander/` are about one commander. The program that asks
//! names them with one more parameter, `commander`, which is their
//! [`CommanderId`](crate::CommanderId). It is not in these structs, because it is the same
//! for all of them. It may be left out if the server knows only one commander. If there
//! are several, the server refuses the request. `GET /v1/commanders` lists them.
//!
//! # Rules for all requests
//!
//! - **Fields.** A field that does not exist is refused, so that a typing error can't
//!   change the question unnoticed. Most fields may be left out, and their comments say
//!   what then applies.
//! - **Views.** A request with a `view` can list different things. If the view is an
//!   enum, the first variant is the default, and the text is the name of the variant in
//!   lowercase with underscores, such as `former_ships`.
//! - **Pages.** `limit` is the number of rows on a page, and `offset` how many rows to
//!   skip. A limit that is too high is refused and not lowered. The answer says where the
//!   next page starts, in `next_offset`, which is null on the last one.
//!   [`ConstructionQuery`] pages by sequence instead.
//! - **Times.** *Game time* is the time that the journal gives an event. Times are texts
//!   in the format RFC 3339, such as `2026-12-01T00:00:00Z`.
//! - **Large numbers.** IDs and sequences are decimal texts, because many JSON readers
//!   round large numbers.
//!
//! Reading a request from JSON checks only its fields and types. The methods, such as
//! `rows`, `range`, `bounds` and `validate`, check the values. Two things are checked only
//! by the server: all of [`ConstructionQuery`], and [`OwnedShipsQuery::ship_id`].
//!
//! ```
//! use edd_domain::query::{UnsoldDataQuery, UnsoldDataView};
//!
//! let query: UnsoldDataQuery = serde_json::from_str(r#"{"view": "sales"}"#)?;
//! assert_eq!(query.view, UnsoldDataView::Sales);
//! assert_eq!(query.rows(), Some(10));
//!
//! let too_many = UnsoldDataQuery { limit: Some(51), ..Default::default() };
//! assert_eq!(too_many.rows(), None);
//!
//! assert!(serde_json::from_str::<UnsoldDataQuery>(r#"{"veiw": "sales"}"#).is_err());
//! # Ok::<(), serde_json::Error>(())
//! ```
use serde::{Deserialize, Serialize};

/// Asks about the depots of construction sites: what each one still needs, and earlier
/// reports.
///
/// The address is `GET /v1/commander/construction`.
///
/// A depot is chosen with a market ID or a station name, not both. The name must be
/// complete, but its case does not matter. If several depots have it, the answer lists
/// their market IDs instead. With neither, it is the depot where the commander is docked.
///
/// Some filters belong to one view, and the server refuses them in the others. The view
/// latest takes `remaining_only`, and `at_sequence` or `at_time` but not both. The view
/// history takes `changes_only` and `before_sequence`. The view sites lists all depots, so
/// none can be chosen. A sequence is the number of a journal record, as a decimal string.
/// For the next page of the history, pass the `next_before_sequence` of the answer.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ConstructionQuery {
	#[expect(
		clippy::doc_markdown,
		reason = "preserve the published JSON Schema description"
	)]
	/// Exact market ID as a decimal string. Cannot be combined with station_name.
	pub market_id: Option<String>,
	/// Exact station label; ambiguous matches return alternatives.
	pub station_name: Option<String>,
	/// latest (default), history (newest sequence first), or sites (all retained depots).
	pub view: Option<String>,
	/// Canonical commodity name or localized display name, for example structuralregulators.
	pub commodity: Option<String>,
	/// In latest view, include only resources with positive remaining amounts.
	pub remaining_only: bool,
	/// In history view, omit repeated reports with unchanged full state.
	pub changes_only: bool,
	/// Exclusive sequence cursor returned by history paging.
	pub before_sequence: Option<String>,
	/// In latest view, select the last processed report at or before this sequence.
	pub at_sequence: Option<String>,
	/// In latest view, select a retained report at or before this RFC3339 source timestamp.
	pub at_time: Option<String>,
	/// History page size, 1..100; default 25. Latest requirements are bounded separately.
	pub limit: Option<usize>,
}

/// What a page about unsold exploration data lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum UnsoldDataView {
	/// Systems with unsold scans, the one held longest first.
	#[default]
	Systems,
	/// Completed samples of organisms that are not sold, oldest first.
	Organisms,
	/// Past sales of scans and samples, newest first.
	Sales,
	/// Deaths and the unsold data that each one cost, newest first.
	Losses,
	/// Systems whose scans were lost, the latest death first.
	LostSystems,
	/// Samples of organisms that were lost, the latest death first.
	LostOrganisms,
}

impl UnsoldDataView {
	/// The most rows that a page of this view may have: 10 sales, or 50 of anything else.
	///
	/// A sale lists the systems that were sold, so its row is much longer.
	#[must_use]
	pub fn max_rows(self) -> usize {
		if self == Self::Sales { 10 } else { 50 }
	}
}

/// Asks for exploration and exobiology data that the commander holds, has sold or has
/// lost.
///
/// The address is `GET /v1/commander/unsold-data`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct UnsoldDataQuery {
	/// systems (default) and organisms list unsold data, oldest first. sales and
	/// losses list past sales and deaths, newest first. `lost_systems` and
	/// `lost_organisms` list what each death lost.
	pub view: UnsoldDataView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 50; default 20. The sales view allows at most 10, which
	/// is also its default.
	pub limit: Option<usize>,
	/// Optional start of a realized-earnings window, inclusive: an RFC 3339 game
	/// time such as 2026-12-01T00:00:00Z. Requires `earnings_to`. With both, the
	/// answer adds `realized_earnings` in every view: the credits of all known sales
	/// in the window, and the credits per hour of its length.
	pub earnings_from: Option<String>,
	/// Optional end of the realized-earnings window, exclusive: an RFC 3339
	/// game time at least one second after `earnings_from`. Requires
	/// `earnings_from`.
	pub earnings_to: Option<String>,
}

impl UnsoldDataQuery {
	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 20, or 10 for sales.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let max = self.view.max_rows();
		let rows = self.limit.unwrap_or(max.min(20));
		(1..=max).contains(&rows).then_some(rows)
	}

	/// The time range for which realized earnings are asked, or `Ok(None)` if they are
	/// not.
	///
	/// # Errors
	///
	/// Returns an error if only one bound is given, if a bound is not an RFC 3339 time or
	/// longer than 64 bytes, or if the range is shorter than one second.
	pub fn earnings_window(&self) -> Result<Option<EarningsWindow>, InvalidEarningsWindow> {
		let (from, to) = match (&self.earnings_from, &self.earnings_to) {
			(None, None) => return Ok(None),
			(Some(from), Some(to)) => (from, to),
			_ => return Err(InvalidEarningsWindow),
		};
		let time = |text: &str| {
			(text.len() <= 64)
				.then(|| chrono::DateTime::parse_from_rfc3339(text).ok())
				.flatten()
				.ok_or(InvalidEarningsWindow)
		};
		let window = EarningsWindow {
			from: time(from)?,
			to: time(to)?,
		};
		if window.elapsed_milliseconds() < 1_000 {
			return Err(InvalidEarningsWindow);
		}
		Ok(Some(window))
	}
}

/// A range of game time in which sales are counted.
///
/// [`UnsoldDataQuery::earnings_window`] makes one that is at least a second long. A range
/// that is built by hand is not checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EarningsWindow {
	/// The start, which belongs to the range.
	pub from: chrono::DateTime<chrono::FixedOffset>,
	/// The end, which does not belong to the range.
	pub to: chrono::DateTime<chrono::FixedOffset>,
}

impl EarningsWindow {
	/// The length in whole milliseconds. It is negative if the range ends before it
	/// starts.
	#[must_use]
	pub fn elapsed_milliseconds(&self) -> i64 {
		(self.to - self.from).num_milliseconds()
	}

	/// Whether a time falls into the range. Times in different time zones are compared
	/// correctly.
	#[must_use]
	pub fn contains(&self, time: &chrono::DateTime<chrono::FixedOffset>) -> bool {
		self.from <= *time && *time < self.to
	}
}

/// The time range for realized earnings is incomplete or invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the earnings window needs two RFC 3339 times that are at least a second apart")]
pub struct InvalidEarningsWindow;

/// What a page about the commander's ships lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OwnedShipsView {
	/// Owned ships, the active one first. That is the ship that the commander is in, or
	/// was in last.
	#[default]
	Ships,
	/// The modules that were fitted to one ship when the game last listed them.
	Modules,
	/// Modules in storage, as the game last listed them.
	StoredModules,
	/// Ships that were sold, lost or left out of a later list, newest first.
	FormerShips,
}

/// Asks for the ships and modules that the commander owns or owned.
///
/// The address is `GET /v1/commander/ships`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct OwnedShipsQuery {
	/// ships (default) lists owned ships, the active one first. modules lists
	/// what is fitted to one ship. `stored_modules` lists modules in storage.
	/// `former_ships` lists ships sold, lost or no longer listed, newest first.
	pub view: OwnedShipsView,
	/// The game's decimal ID of the ship, for the modules view only; default the active
	/// ship. It is refused with another view.
	pub ship_id: Option<String>,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 50; default 20.
	pub limit: Option<usize>,
}

impl OwnedShipsQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 20.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// Asks for the commander's reputation with minor factions, the latest change first.
///
/// The address is `GET /v1/commander/factions`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct FactionReputationQuery {
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 100; default 50.
	pub limit: Option<usize>,
}

impl FactionReputationQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 100;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 50.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(50);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// Asks for the commander's credits and wealth at each start of the game, the latest
/// first.
///
/// The address is `GET /v1/commander/wealth`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct WealthQuery {
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 250; default 100.
	pub limit: Option<usize>,
}

impl WealthQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 250;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 100.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(100);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// What a page about missions lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MissionsView {
	/// Missions that have not ended. The soonest expiry comes first, then missions
	/// without a known expiry, then expired ones.
	#[default]
	Open,
	/// Missions that ended recently, newest first.
	Ended,
}

/// Asks for the commander's missions.
///
/// The address is `GET /v1/commander/missions`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct MissionsQuery {
	/// open (default) lists open missions, the soonest expiry first and expired
	/// ones last. ended lists recently ended missions, newest first.
	pub view: MissionsView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 50; default 20.
	pub limit: Option<usize>,
}

impl MissionsQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 20.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// What a page about vouchers lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum VouchersView {
	/// Bounty vouchers and combat bonds that are not redeemed.
	#[default]
	Held,
	/// Vouchers taken off that list at a death. The game never says what a death cost, so
	/// some of them may not be lost. The field `loss_is_certain` of a row tells.
	Lost,
}

/// Asks for the bounty vouchers and combat bonds that the commander earned.
///
/// The address is `GET /v1/commander/vouchers`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct VouchersQuery {
	/// held (default) lists vouchers that are not redeemed, one row for each type and
	/// faction: bounties before combat bonds, the largest known amount first. lost lists
	/// what deaths took off that list, the latest death first.
	pub view: VouchersView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 50; default 20.
	pub limit: Option<usize>,
}

impl VouchersQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 20.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// What a page about the commander's crimes lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CrimeDebtsView {
	/// What is owed to each faction or power.
	#[default]
	Debts,
	/// The crimes behind those debts. Old ones can be missing, but still count in the
	/// debts.
	Crimes,
}

/// Asks for the fines and bounties that the commander has to pay.
///
/// The address is `GET /v1/commander/crime-debts`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct CrimeDebtsQuery {
	/// debts (default) lists what is owed to each faction or power, confirmed debts
	/// first. A debt is confirmed once the authorities have the crime on record. crimes
	/// lists the crimes behind them, the latest first.
	pub view: CrimeDebtsView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 50; default 20.
	pub limit: Option<usize>,
}

impl CrimeDebtsQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 20.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// What a page about trades lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TradesView {
	/// Purchases and sales in the time range, the latest first.
	#[default]
	Trades,
	/// What is aboard now and what it cost. The time range does not matter, but an
	/// invalid one is still refused.
	Cargo,
}

/// Asks what the commander bought and sold, and what the cargo aboard cost.
///
/// The address is `GET /v1/commander/trades`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct TradesQuery {
	/// trades (default) lists purchases and sales in the time range, the latest
	/// first. cargo lists what is aboard now with its cost, the largest known
	/// cost first.
	pub view: TradesView,
	/// Optional start of the time range, inclusive: an RFC 3339 game time such as
	/// 2026-12-01T00:00:00Z. Without it, the range starts with the first record.
	pub from: Option<String>,
	/// Optional end of the time range, exclusive: an RFC 3339 game time after
	/// `from`. Without it, the range has no end.
	pub to: Option<String>,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Rows on a page, from 1 to 50; default 20.
	pub limit: Option<usize>,
}

/// A bound of the time range is not an RFC 3339 time, or the range is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the time range needs RFC 3339 times, the first before the second")]
pub struct InvalidTradeRange;

type GameTime = chrono::DateTime<chrono::FixedOffset>;

impl TradesQuery {
	/// The largest page that [`rows`](Self::rows) allows.
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	///
	/// Without a [`limit`](Self::limit), it is 20.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}

	/// The start and the end of the time range. `None` means that the bound was not
	/// given.
	///
	/// The start belongs to the range, and the end does not.
	///
	/// # Errors
	///
	/// Returns an error if a bound is not an RFC 3339 time or is longer than 64 bytes, or
	/// if the start is not before the end.
	pub fn range(&self) -> Result<(Option<GameTime>, Option<GameTime>), InvalidTradeRange> {
		let time = |bound: &Option<String>| {
			bound
				.as_deref()
				.map(|text| {
					(text.len() <= 64)
						.then(|| GameTime::parse_from_rfc3339(text).ok())
						.flatten()
						.ok_or(InvalidTradeRange)
				})
				.transpose()
		};
		let (from, to) = (time(&self.from)?, time(&self.to)?);
		if from.zip(to).is_some_and(|(from, to)| from >= to) {
			return Err(InvalidTradeRange);
		}
		Ok((from, to))
	}
}

/// A check that can report a finding about the database's performance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PerformanceRule {
	/// A statement takes a large part of all execution time. That alone is not a fault.
	TopTotalTime,
	/// A statement is slow on average, or one call of it took very long.
	SlowStatement,
	/// A statement ran long and was probably canceled, or is still running.
	IncompleteStatement,
	/// A statement has become much slower than it was in the last days.
	Regression,
	/// A statement writes large temporary files.
	TempSpill,
	/// A transaction stays open for long, or is idle in between.
	LongTransaction,
	/// A session waits for a lock that another one holds.
	LockWait,
	/// Several sessions wait for storage at the same time.
	IoStall,
	/// A large table is read without an index.
	SequentialScan,
	/// An index takes space, but no use of it has been recorded.
	UnusedIndex,
	/// Another index starts with the same columns and covers the same rows.
	RedundantIndex,
	/// Much of a table is rows that were deleted or replaced and not cleaned up yet.
	DeadTuples,
	/// Much of a table has changed since PostgreSQL last analyzed it, or it never did.
	StaleStatistics,
}

impl PerformanceRule {
	/// Every rule once, in the order of the variants.
	pub const ALL: [Self; 13] = [
		Self::TopTotalTime,
		Self::SlowStatement,
		Self::IncompleteStatement,
		Self::Regression,
		Self::TempSpill,
		Self::LongTransaction,
		Self::LockWait,
		Self::IoStall,
		Self::SequentialScan,
		Self::UnusedIndex,
		Self::RedundantIndex,
		Self::DeadTuples,
		Self::StaleStatistics,
	];

	/// The name of the rule, as in JSON and in the database.
	#[must_use]
	pub fn name(self) -> &'static str {
		match self {
			Self::TopTotalTime => "top_total_time",
			Self::SlowStatement => "slow_statement",
			Self::IncompleteStatement => "incomplete_statement",
			Self::Regression => "regression",
			Self::TempSpill => "temp_spill",
			Self::LongTransaction => "long_transaction",
			Self::LockWait => "lock_wait",
			Self::IoStall => "io_stall",
			Self::SequentialScan => "sequential_scan",
			Self::UnusedIndex => "unused_index",
			Self::RedundantIndex => "redundant_index",
			Self::DeadTuples => "dead_tuples",
			Self::StaleStatistics => "stale_statistics",
		}
	}
}

/// Asks which SQL statements cost the database the most time, and what looks wrong with
/// them.
///
/// The address is `GET /v1/dashboard/galaxy/query-performance`. It is about the server's
/// own database and no commander.
///
/// The answer comes from measurements that were stored earlier. The question itself
/// measures nothing.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct QueryPerformanceQuery {
	/// How many hours back the totals go, from 1 to 336; default 24.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 336)))]
	pub hours: Option<i32>,
	/// Most findings and most statements to list, from 1 to 50; default 30.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 50)))]
	pub limit: Option<i64>,
	/// List and count only findings of this rule. Statements are not filtered.
	pub rule: Option<PerformanceRule>,
	/// A statement's decimal `query_id`, which can be negative. Lists only that
	/// statement and the findings that name it.
	pub query_id: Option<String>,
}

impl QueryPerformanceQuery {
	/// The checked request with its defaults, or `None` when a part is not usable.
	///
	/// It is `None` if [`hours`](Self::hours) or [`limit`](Self::limit) is out of range,
	/// or if [`query_id`](Self::query_id) is not a signed 64-bit number.
	/// [`rule`](Self::rule) needs no check and is not part of the result.
	#[must_use]
	pub fn bounds(&self) -> Option<QueryPerformanceBounds> {
		let hours = self.hours.unwrap_or(24);
		let limit = self.limit.unwrap_or(30);
		let query_id = match &self.query_id {
			Some(id) => Some(id.parse().ok()?),
			None => None,
		};
		((1..=336).contains(&hours) && (1..=50).contains(&limit)).then_some(
			QueryPerformanceBounds {
				hours,
				limit,
				query_id,
			},
		)
	}
}

/// A [`QueryPerformanceQuery`] that was checked, with its defaults filled in.
///
/// [`QueryPerformanceQuery::bounds`] makes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryPerformanceBounds {
	/// How many hours back to look, from 1 to 336.
	pub hours: i32,
	/// The most findings and the most statements to list, from 1 to 50.
	pub limit: i64,
	/// The PostgreSQL query ID of the only statement to report, or `None` for all.
	pub query_id: Option<i64>,
}

/// Asks what to load next for a construction site, and where to buy it.
///
/// The address is `GET /v1/commander/construction/haul`. The depot is chosen as in
/// `ConstructionQuery`.
#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ConstructionHaulQuery {
	#[expect(
		clippy::doc_markdown,
		reason = "preserve the published JSON Schema description"
	)]
	/// Exact market ID as a decimal string. Cannot be combined with station_name.
	pub market_id: Option<String>,
	/// Exact station label. With neither selector, use only the explicitly docked depot.
	pub station_name: Option<String>,
	/// Stated free cargo space in units.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 4096)))]
	pub cargo_capacity: u64,
	/// Maximum age of the game's market observation in seconds. Defaults to 3600.
	#[cfg_attr(feature = "schemars", schemars(range(min = 60, max = 604_800)))]
	pub max_market_age_seconds: Option<u64>,
	/// Also consider public market reports near the depot. Off unless true; the options below need it.
	pub public_supply: Option<bool>,
	/// Search radius around the depot in light-years, 1..250; default 50.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 250)))]
	pub radius_ly: Option<f64>,
	/// Smallest landing pad the ship needs. Markets without a known pad that large are excluded.
	pub min_pad: Option<LandingPad>,
	/// Farthest station distance from the arrival star in light-seconds.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 1_000_000)))]
	pub max_arrival_ls: Option<f64>,
}

/// The smallest landing pad a ship needs.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LandingPad {
	/// Every landing pad will do.
	Small,
	/// A medium or large pad.
	Medium,
	/// A large pad.
	Large,
}

fn validate_public_options(
	enabled: bool,
	radius_ly: Option<f64>,
	min_pad: Option<LandingPad>,
	max_arrival_ls: Option<f64>,
) -> anyhow::Result<()> {
	use anyhow::ensure;
	ensure!(
		enabled || (radius_ly.is_none() && min_pad.is_none() && max_arrival_ls.is_none()),
		"radius_ly, min_pad and max_arrival_ls need public_supply=true"
	);
	ensure!(
		radius_ly.is_none_or(|radius| (1.0..=250.0).contains(&radius)),
		"radius_ly must be 1..250"
	);
	ensure!(
		max_arrival_ls.is_none_or(|distance| (1.0..=1_000_000.0).contains(&distance)),
		"max_arrival_ls must be 1..1000000"
	);
	Ok(())
}

fn validate_depot_selector(
	market_id: Option<&String>,
	station_name: Option<&String>,
) -> anyhow::Result<()> {
	use anyhow::ensure;
	ensure!(
		market_id.is_none() || station_name.is_none(),
		"choose market_id or station_name"
	);
	ensure!(
		market_id.is_none_or(|id| id.parse::<u64>().is_ok_and(|v| v.to_string() == *id)),
		"market_id must be a canonical decimal string"
	);
	ensure!(
		station_name.is_none_or(|name| !name.is_empty() && name.len() <= 512),
		"invalid station name"
	);
	Ok(())
}

/// Asks where each remaining construction requirement can be bought.
///
/// The address is `GET /v1/commander/construction/sources`. The answer uses the
/// commander's own market snapshots and public market reports near the depot. The depot is
/// chosen as in `ConstructionQuery`.
#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ConstructionSourcesQuery {
	#[expect(
		clippy::doc_markdown,
		reason = "preserve the published JSON Schema description"
	)]
	/// Exact market ID as a decimal string. Cannot be combined with station_name.
	pub market_id: Option<String>,
	/// Complete name of the station. Without a market ID or a name, it is the depot where
	/// the commander is docked.
	pub station_name: Option<String>,
	/// Only this requirement, by canonical commodity name or display name.
	pub commodity: Option<String>,
	/// Maximum age of a market report in seconds, from 60 to 604800; default 3600. It
	/// applies to private and public reports.
	#[cfg_attr(feature = "schemars", schemars(range(min = 60, max = 604_800)))]
	pub max_market_age_seconds: Option<u64>,
	/// Search radius around the depot in light-years, from 1 to 250; default 50.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 250)))]
	pub radius_ly: Option<f64>,
	/// Smallest landing pad the ship needs. Markets without a known pad that large are
	/// excluded.
	pub min_pad: Option<LandingPad>,
	/// Farthest station distance from the arrival star in light-seconds. Markets with an
	/// unknown distance are excluded.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 1_000_000)))]
	pub max_arrival_ls: Option<f64>,
	/// Most private and most public markets to list for each requirement, from 1 to 10;
	/// default 5.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 10)))]
	pub limit: Option<u64>,
}

impl ConstructionSourcesQuery {
	/// Checks the limits, the filters and the depot of the query.
	///
	/// [`ConstructionHaulQuery::validate`] explains the rules for the depot.
	///
	/// # Errors
	///
	/// Returns an error if a number is out of range, if [`commodity`](Self::commodity) is
	/// blank or longer than 128 bytes, or if the depot is not chosen correctly. The
	/// distance from the arrival star may be 1 to 1,000,000, and the other fields name
	/// their range.
	pub fn validate(&self) -> anyhow::Result<()> {
		use anyhow::ensure;
		ensure!(
			self.max_market_age_seconds
				.is_none_or(|age| (60..=604_800).contains(&age)),
			"max_market_age_seconds must be 60..604800"
		);
		ensure!(
			self.limit.is_none_or(|limit| (1..=10).contains(&limit)),
			"limit must be 1..10"
		);
		ensure!(
			self.commodity
				.as_ref()
				.is_none_or(|name| !name.trim().is_empty() && name.len() <= 128),
			"invalid commodity"
		);
		validate_public_options(true, self.radius_ly, self.min_pad, self.max_arrival_ls)?;
		validate_depot_selector(self.market_id.as_ref(), self.station_name.as_ref())
	}
}

impl ConstructionHaulQuery {
	/// Checks the cargo capacity, the limits and the depot of the query.
	///
	/// A depot is chosen correctly if [`market_id`](Self::market_id) and
	/// [`station_name`](Self::station_name) are not both given, the ID is a decimal
	/// number without leading zeros, and the name is neither empty nor longer than 512
	/// bytes. Whether such a depot exists is not checked.
	///
	/// # Errors
	///
	/// Returns an error if [`cargo_capacity`](Self::cargo_capacity) is not from 1 to
	/// 4096, if [`max_market_age_seconds`](Self::max_market_age_seconds) is not from 60
	/// to 604,800, if the radius is not from 1 to 250, if the distance from the star is
	/// not from 1 to 1,000,000, or if the depot is not chosen correctly. The radius, the
	/// pad and the distance are also refused if [`public_supply`](Self::public_supply) is
	/// not true.
	pub fn validate(&self) -> anyhow::Result<()> {
		use anyhow::ensure;
		ensure!(
			(1..=4096).contains(&self.cargo_capacity),
			"cargo_capacity must be 1..4096"
		);
		ensure!(
			self.max_market_age_seconds
				.is_none_or(|age| (60..=604_800).contains(&age)),
			"max_market_age_seconds must be 60..604800"
		);
		validate_public_options(
			self.public_supply == Some(true),
			self.radius_ly,
			self.min_pad,
			self.max_arrival_ls,
		)?;
		validate_depot_selector(self.market_id.as_ref(), self.station_name.as_ref())
	}
}

/// The names that Eddington uses for the services of stations, in alphabetical order.
///
/// They are exactly the names that [`station_service`] can return.
pub const STATION_SERVICES: &[&str] = &[
	"Apex Interstellar",
	"Auto Dock",
	"Bartender",
	"Black Market",
	"Commodities",
	"Contacts",
	"Crew Lounge",
	"Docking",
	"Engineering",
	"Fleet Carrier Fuel",
	"Fleet Carrier Management",
	"Fleet Carrier Vendor",
	"Flight Control",
	"Frontline Solutions",
	"Interstellar Factors",
	"Material Trader",
	"Mission Board",
	"Outfitting",
	"Pioneer Supplies",
	"Powerplay",
	"Redemption Office",
	"Refuel",
	"Repair",
	"Restock",
	"Search and Rescue",
	"Shipyard",
	"Social Space",
	"Squadron Bank",
	"Station Menu",
	"Station Operations",
	"Technology Broker",
	"Universal Cartographics",
	"Vista Genomics",
];

/// Finds the name of a station service from the way that a source writes it.
///
/// It knows the names of [`STATION_SERVICES`] and the words of the game's journal, for
/// example `exploration` for `Universal Cartographics`. Capitals, spaces, hyphens and
/// underscores do not matter. `None` means that the text is not known: it can be a
/// service that a game update added.
///
/// ```
/// use edd_domain::query::station_service;
///
/// assert_eq!(station_service("techBroker"), Some("Technology Broker"));
/// assert_eq!(station_service("black-market"), Some("Black Market"));
/// assert_eq!(station_service("something new"), None);
/// ```
#[must_use]
pub fn station_service(value: &str) -> Option<&'static str> {
	Some(match station_symbol(value).as_str() {
		"apexinterstellar" | "apexinterstellartransport" => "Apex Interstellar",
		"autodock" => "Auto Dock",
		"bartender" | "bar" => "Bartender",
		"blackmarket" => "Black Market",
		"carrierfuel" | "fleetcarrierfuel" => "Fleet Carrier Fuel",
		"carriermanagement" | "fleetcarriermanagement" => "Fleet Carrier Management",
		"carriervendor" | "fleetcarriervendor" => "Fleet Carrier Vendor",
		"commodities" | "commoditymarket" | "market" => "Commodities",
		"contacts" => "Contacts",
		"crewlounge" => "Crew Lounge",
		"dock" | "docking" => "Docking",
		"engineer" | "engineering" => "Engineering",
		"flightcontroller" | "flightcontrol" => "Flight Control",
		"frontline" | "frontlinesolutions" => "Frontline Solutions",
		"facilitator" | "interstellarfactors" | "interstellarfactorscontact" => {
			"Interstellar Factors"
		}
		"materialtrader" => "Material Trader",
		"missions" | "missionboard" => "Mission Board",
		"outfitting" => "Outfitting",
		"pioneersupplies" => "Pioneer Supplies",
		"powerplay" => "Powerplay",
		"refuel" | "refuelservice" => "Refuel",
		"repair" => "Repair",
		"rearm" | "restock" => "Restock",
		"redemptionoffice" | "voucherredemption" => "Redemption Office",
		"searchandrescue" | "searchrescue" => "Search and Rescue",
		"shipyard" => "Shipyard",
		"socialspace" => "Social Space",
		"stationmenu" => "Station Menu",
		"squadronbank" => "Squadron Bank",
		"stationoperations" => "Station Operations",
		"technologybroker" | "techbroker" => "Technology Broker",
		"exploration" | "universalcartographics" => "Universal Cartographics",
		"vistagenomics" => "Vista Genomics",
		_ => return None,
	})
}

/// Reduces a name to a form in which different spellings are the same.
///
/// It removes spaces, hyphens, underscores, and the `$` and `;` that the game puts around
/// its symbols, and turns capitals into small letters. The result is for comparing, not
/// for showing. [`station_service`] uses it.
#[must_use]
pub fn station_symbol(value: &str) -> String {
	value
		.trim()
		.trim_start_matches('$')
		.trim_end_matches(';')
		.chars()
		.filter(|c| !c.is_ascii_whitespace() && !matches!(c, '-' | '_'))
		.map(|c| c.to_ascii_lowercase())
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, from_value, json, to_value};

	#[test]
	fn canonical_station_services_match_the_source_mapping() {
		assert!(
			STATION_SERVICES.is_sorted_by(|a, b| a < b),
			"sorted and unique"
		);
		for &name in STATION_SERVICES {
			assert_eq!(station_service(name), Some(name), "{name}");
		}
		for alias in ["exploration", "techbroker", "$facilitator;", "rearm", "bar"] {
			assert!(STATION_SERVICES.contains(&station_service(alias).unwrap()));
		}
	}

	#[test]
	fn construction_wire_defaults_explicit_fields_and_decimal_ids() {
		let defaults = json!({
			"market_id": null, "station_name": null, "view": null, "commodity": null,
			"remaining_only": false, "changes_only": false, "before_sequence": null,
			"at_sequence": null, "at_time": null, "limit": null
		});
		for input in [
			json!({}),
			json!({
				"market_id": "18446744073709551615", "view": "history",
				"changes_only": true, "before_sequence": "42", "limit": 100
			}),
			json!({
				"station_name": "Synthetic Depot", "view": "latest", "commodity": "steel",
				"remaining_only": true, "at_sequence": "41"
			}),
			json!({"at_time": "2026-01-01T00:00:00Z"}),
		] {
			let mut expected = defaults.as_object().unwrap().clone();
			expected.extend(input.as_object().unwrap().clone());
			let query: ConstructionQuery = from_value(input).unwrap();
			assert_eq!(to_value(query).unwrap(), Value::Object(expected));
		}
		for invalid in [json!({"market_id": u64::MAX}), json!({"unexpected": true})] {
			from_value::<ConstructionQuery>(invalid).unwrap_err();
		}
	}

	#[test]
	fn unsold_earnings_window_is_opt_in_and_validated() {
		let query = |value: Value| from_value::<UnsoldDataQuery>(value).unwrap();
		assert_eq!(query(json!({})).earnings_window(), Ok(None));
		let window = query(json!({
			"earnings_from": "2026-12-01T00:00:00Z",
			"earnings_to": "2026-12-01T01:00:00+01:00"
		}))
		.earnings_window();
		assert_eq!(window, Err(InvalidEarningsWindow), "same instant");
		let window = query(json!({
			"earnings_from": "2026-12-01T00:00:00Z",
			"earnings_to": "2026-12-01T02:30:00+01:00"
		}))
		.earnings_window()
		.unwrap()
		.unwrap();
		assert_eq!(window.elapsed_milliseconds(), 5_400_000);
		assert!(window.contains(&window.from));
		assert!(!window.contains(&window.to));
		for invalid in [
			json!({"earnings_from": "2026-12-01T00:00:00Z"}),
			json!({"earnings_to": "2026-12-01T00:00:00Z"}),
			json!({"earnings_from": "2026-12-01", "earnings_to": "2026-12-02"}),
			json!({"earnings_from": "2026-12-02T00:00:00Z", "earnings_to": "2026-12-01T00:00:00Z"}),
			json!({"earnings_from": "2026-12-01T00:00:00Z", "earnings_to": "2026-12-01T00:00:00.999Z"}),
		] {
			assert_eq!(query(invalid).earnings_window(), Err(InvalidEarningsWindow));
		}
	}

	#[test]
	fn haul_requires_stated_capacity_and_valid_bounds_and_selectors() {
		for missing_or_invalid in [
			json!({}),
			json!({"cargo_capacity":1.5}),
			json!({"cargo_capacity":1,"unexpected":true}),
		] {
			from_value::<ConstructionHaulQuery>(missing_or_invalid).unwrap_err();
		}
		for invalid in [
			json!({"cargo_capacity":0}),
			json!({"cargo_capacity":4097}),
			json!({"cargo_capacity":1,"max_market_age_seconds":59}),
			json!({"cargo_capacity":1,"max_market_age_seconds":604_801}),
			json!({"cargo_capacity":1,"market_id":"01"}),
			json!({"cargo_capacity":1,"station_name":""}),
			json!({"cargo_capacity":1,"market_id":"1","station_name":"Depot"}),
			json!({"cargo_capacity":1,"min_pad":"large"}),
			json!({"cargo_capacity":1,"public_supply":false,"radius_ly":10.0}),
			json!({"cargo_capacity":1,"public_supply":true,"radius_ly":0.5}),
			json!({"cargo_capacity":1,"public_supply":true,"radius_ly":251.0}),
			json!({"cargo_capacity":1,"public_supply":true,"max_arrival_ls":0.0}),
		] {
			assert!(
				from_value::<ConstructionHaulQuery>(invalid)
					.unwrap()
					.validate()
					.is_err()
			);
		}
		for valid in [
			json!({"cargo_capacity":1}),
			json!({"cargo_capacity":4096,"max_market_age_seconds":604_800,"market_id":"18446744073709551615"}),
			json!({"cargo_capacity":1,"max_market_age_seconds":60,"station_name":"Depot"}),
			json!({"cargo_capacity":1,"public_supply":false}),
			json!({"cargo_capacity":1,"public_supply":true,"radius_ly":250.0,"min_pad":"medium","max_arrival_ls":5000.0}),
		] {
			from_value::<ConstructionHaulQuery>(valid)
				.unwrap()
				.validate()
				.unwrap();
		}
	}

	#[test]
	fn construction_sources_bounds_filters_and_selectors() {
		let parse = |value: Value| from_value::<ConstructionSourcesQuery>(value).unwrap();
		for valid in [
			json!({}),
			json!({"market_id":"7","commodity":"steel","limit":10,"radius_ly":1.0,"min_pad":"small"}),
			json!({"station_name":"Depot","max_market_age_seconds":60,"max_arrival_ls":1.0}),
		] {
			parse(valid).validate().unwrap();
		}
		for invalid in [
			json!({"limit":0}),
			json!({"limit":11}),
			json!({"commodity":" "}),
			json!({"radius_ly":300.0}),
			json!({"max_market_age_seconds":59}),
			json!({"market_id":"7","station_name":"Depot"}),
		] {
			assert!(parse(invalid).validate().is_err());
		}
		from_value::<ConstructionSourcesQuery>(json!({"min_pad":"huge"})).unwrap_err();
		from_value::<ConstructionSourcesQuery>(json!({"cargo_capacity":1})).unwrap_err();
	}
}
