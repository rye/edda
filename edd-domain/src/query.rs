//! Wire requests shared by HTTP and MCP.
use serde::{Deserialize, Serialize};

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

/// The rows that one unsold-data page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum UnsoldDataView {
	#[default]
	Systems,
	Organisms,
	Sales,
	Losses,
	LostSystems,
	LostOrganisms,
}

impl UnsoldDataView {
	/// Sales list the systems sold, so a page of sales holds fewer rows.
	#[must_use]
	pub fn max_rows(self) -> usize {
		if self == Self::Sales { 10 } else { 50 }
	}
}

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
	/// Page size, 1..50 and default 20. The sales view allows and defaults to 10.
	pub limit: Option<usize>,
	/// Optional start of a realized-earnings window, inclusive: an RFC 3339 game
	/// time such as 2026-12-01T00:00:00Z. Requires `earnings_to`. With both,
	/// the response adds `realized_earnings`: the credits that every retained
	/// sale in the window reported, and credits per hour of the window's
	/// length, independent of the page.
	pub earnings_from: Option<String>,
	/// Optional end of the realized-earnings window, exclusive: an RFC 3339
	/// game time at least one second after `earnings_from`. Requires
	/// `earnings_from`.
	pub earnings_to: Option<String>,
}

impl UnsoldDataQuery {
	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let max = self.view.max_rows();
		let rows = self.limit.unwrap_or(max.min(20));
		(1..=max).contains(&rows).then_some(rows)
	}

	/// The requested realized-earnings window. `Ok(None)` when neither bound
	/// is given.
	///
	/// # Errors
	///
	/// When only one bound is given, a bound is not an RFC 3339 time, or the
	/// window is shorter than one second.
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

/// A realized-earnings window: from inclusive, to exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EarningsWindow {
	pub from: chrono::DateTime<chrono::FixedOffset>,
	pub to: chrono::DateTime<chrono::FixedOffset>,
}

impl EarningsWindow {
	/// The window's length; negative when it ends before it starts.
	#[must_use]
	pub fn elapsed_milliseconds(&self) -> i64 {
		(self.to - self.from).num_milliseconds()
	}

	/// Whether a game time falls inside the window.
	#[must_use]
	pub fn contains(&self, time: &chrono::DateTime<chrono::FixedOffset>) -> bool {
		self.from <= *time && *time < self.to
	}
}

/// The earnings bounds of an unsold-data query are incomplete or invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the earnings window needs two RFC 3339 times that are at least a second apart")]
pub struct InvalidEarningsWindow;

/// The rows that one owned-ships page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OwnedShipsView {
	#[default]
	Ships,
	Modules,
	StoredModules,
	FormerShips,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct OwnedShipsQuery {
	/// ships (default) lists owned ships, the active one first. modules lists
	/// what is fitted to one ship. `stored_modules` lists modules in storage.
	/// `former_ships` lists ships sold, lost or no longer listed, newest first.
	pub view: OwnedShipsView,
	/// Decimal ship ID for the modules view only; default the active ship.
	pub ship_id: Option<String>,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Page size, 1..50 and default 20.
	pub limit: Option<usize>,
}

impl OwnedShipsQuery {
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct FactionReputationQuery {
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Page size, 1..100 and default 50.
	pub limit: Option<usize>,
}

impl FactionReputationQuery {
	pub const MAX_ROWS: usize = 100;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(50);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct WealthQuery {
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Page size, 1..250 and default 100.
	pub limit: Option<usize>,
}

impl WealthQuery {
	pub const MAX_ROWS: usize = 250;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(100);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// The rows that one missions page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MissionsView {
	#[default]
	Open,
	Ended,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct MissionsQuery {
	/// open (default) lists open missions, the soonest expiry first and expired
	/// ones last. ended lists recently ended missions, newest first.
	pub view: MissionsView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Page size, 1..50 and default 20.
	pub limit: Option<usize>,
}

impl MissionsQuery {
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// The rows that one vouchers page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum VouchersView {
	#[default]
	Held,
	Lost,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct VouchersQuery {
	/// held (default) lists vouchers that are not redeemed, by type and faction,
	/// the largest amount first. lost lists what deaths took off that list, the
	/// latest death first.
	pub view: VouchersView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Page size, 1..50 and default 20.
	pub limit: Option<usize>,
}

impl VouchersQuery {
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// The rows that one crime debts page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CrimeDebtsView {
	#[default]
	Debts,
	Crimes,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct CrimeDebtsQuery {
	/// debts (default) lists what is owed to each faction or power, confirmed
	/// debts first. crimes lists the crimes behind them, the latest first.
	pub view: CrimeDebtsView,
	/// Rows to skip; default 0.
	pub offset: usize,
	/// Page size, 1..50 and default 20.
	pub limit: Option<usize>,
}

impl CrimeDebtsQuery {
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}
}

/// The rows that one trades page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TradesView {
	#[default]
	Trades,
	Cargo,
}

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
	/// Page size, 1..50 and default 20.
	pub limit: Option<usize>,
}

/// The time range of trades is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the time range needs RFC 3339 times, the first before the second")]
pub struct InvalidTradeRange;

type GameTime = chrono::DateTime<chrono::FixedOffset>;

impl TradesQuery {
	pub const MAX_ROWS: usize = 50;

	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let rows = self.limit.unwrap_or(20);
		(1..=Self::MAX_ROWS).contains(&rows).then_some(rows)
	}

	/// The start and the end of the time range, as far as they are given.
	///
	/// # Errors
	///
	/// When a bound is not an RFC 3339 time, or the range holds no time.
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

/// A check that can open a query performance finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PerformanceRule {
	TopTotalTime,
	SlowStatement,
	IncompleteStatement,
	Regression,
	TempSpill,
	LongTransaction,
	LockWait,
	IoStall,
	SequentialScan,
	UnusedIndex,
	RedundantIndex,
	DeadTuples,
	StaleStatistics,
}

impl PerformanceRule {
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

	/// The name stored with a finding and used on the wire.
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

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct QueryPerformanceQuery {
	/// Hours of five-minute windows behind the totals, 1..336 and default 24.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 336)))]
	pub hours: Option<i32>,
	/// Most findings and most statements to list, 1..50 and default 30.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 50)))]
	pub limit: Option<i64>,
	/// List and count only findings of this rule. Statements are not filtered.
	pub rule: Option<PerformanceRule>,
	/// A statement's decimal `query_id`, which can be negative. Lists only that
	/// statement and the findings that name it.
	pub query_id: Option<String>,
}

impl QueryPerformanceQuery {
	/// Hours, row limit and statement id, or `None` when one is out of range.
	#[must_use]
	pub fn bounds(&self) -> Option<(i32, i64, Option<i64>)> {
		let hours = self.hours.unwrap_or(24);
		let limit = self.limit.unwrap_or(30);
		let query_id = match &self.query_id {
			Some(id) => Some(id.parse().ok()?),
			None => None,
		};
		((1..=336).contains(&hours) && (1..=50).contains(&limit))
			.then_some((hours, limit, query_id))
	}
}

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
	Small,
	Medium,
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

/// Where each remaining construction requirement can be bought, from the
/// commander's own market snapshots and public market reports near the depot.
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
	/// Exact station label. With neither selector, use only the explicitly docked depot.
	pub station_name: Option<String>,
	/// Only this requirement, by canonical commodity name or display name.
	pub commodity: Option<String>,
	/// Maximum age of a market observation in seconds, 60..604800; default 3600.
	#[cfg_attr(feature = "schemars", schemars(range(min = 60, max = 604_800)))]
	pub max_market_age_seconds: Option<u64>,
	/// Search radius around the depot in light-years, 1..250; default 50.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 250)))]
	pub radius_ly: Option<f64>,
	/// Smallest landing pad the ship needs.
	pub min_pad: Option<LandingPad>,
	/// Farthest station distance from the arrival star in light-seconds.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 1_000_000)))]
	pub max_arrival_ls: Option<f64>,
	/// Most candidates of each source for each requirement, 1..10; default 5.
	#[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 10)))]
	pub limit: Option<u64>,
}

impl ConstructionSourcesQuery {
	/// # Errors
	/// Returns an error if a bound, filter or depot selector is invalid.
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
	/// # Errors
	/// Returns an error if the cargo capacity, freshness bound, or depot selector is invalid.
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

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CommoditySide {
	#[default]
	Buy,
	Sell,
}

impl CommoditySide {
	#[must_use]
	pub const fn is_buy(&self) -> bool {
		matches!(self, Self::Buy)
	}
}

/// Canonical station service names. Every name that the source mapping in
/// [`station_service`] produces appears here exactly once.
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

/// Resolve a known station service spelling or source alias.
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

/// Normalize a station capability label for comparison.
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

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PadSize {
	Small,
	Medium,
	Large,
}

impl PadSize {
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Small => "small",
			Self::Medium => "medium",
			Self::Large => "large",
		}
	}
}

#[must_use]
pub const fn default_min_demand() -> u64 {
	1
}

#[must_use]
pub const fn is_default_min_demand(value: &u64) -> bool {
	*value == default_min_demand()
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
