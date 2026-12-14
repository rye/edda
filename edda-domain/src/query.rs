//! Wire requests shared by HTTP and MCP.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ConstructionQuery {
	#[allow(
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
}

impl UnsoldDataQuery {
	/// The page size, or `None` when the requested one is out of range.
	#[must_use]
	pub fn rows(&self) -> Option<usize> {
		let max = self.view.max_rows();
		let rows = self.limit.unwrap_or(max.min(20));
		(1..=max).contains(&rows).then_some(rows)
	}
}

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
	#[allow(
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
		ensure!(
			self.market_id.is_none() || self.station_name.is_none(),
			"choose market_id or station_name"
		);
		ensure!(
			self.market_id
				.as_ref()
				.is_none_or(|id| id.parse::<u64>().is_ok_and(|v| v.to_string() == *id)),
			"market_id must be a canonical decimal string"
		);
		ensure!(
			self.station_name
				.as_ref()
				.is_none_or(|name| !name.is_empty() && name.len() <= 512),
			"invalid station name"
		);
		Ok(())
	}
}

/// Maximum supported observation age, in seconds (100 years of 365 days).
pub const MAX_COMMODITY_AGE_SECONDS: u64 = 100 * 365 * 24 * 60 * 60;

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

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CommodityQuery {
	/// Exact market commodity name or symbol. Engineering materials are not commodities.
	pub commodity: String,
	/// Explicit [x,y,z] light-year coordinates; omission uses last confirmed commander location.
	#[serde(default, alias = "center_ly", skip_serializing_if = "Option::is_none")]
	pub center: Option<[f64; 3]>,
	#[serde(default = "radius")]
	pub radius_ly: f64,
	#[serde(default = "limit")]
	pub limit: u32,
	/// Minimum observed stock in buy mode (default 1). Refused in sell mode unless 1.
	#[serde(default = "stock")]
	pub min_stock: u64,
	/// Trade direction: buy (default) finds the nearest stock; sell ranks demand by sell price, then distance.
	#[serde(default, skip_serializing_if = "CommoditySide::is_buy")]
	pub side: CommoditySide,
	/// Minimum observed demand in sell mode (default 1). Refused in buy mode unless 1.
	#[serde(
		default = "default_min_demand",
		skip_serializing_if = "is_default_min_demand"
	)]
	pub min_demand: u64,
	/// Sell-mode cargo quantity that sets `demand_covers` without filtering. Refused in buy mode.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub quantity: Option<u64>,
	#[serde(default)]
	pub max_age_seconds: Option<u64>,
	#[serde(default = "carriers")]
	pub include_carriers: bool,
	/// Minimum landing pad size. Requires observed pad counts unless inference is enabled.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_pad: Option<PadSize>,
	/// Allow station-type inference to satisfy the pad filter when observed counts are missing.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub allow_inferred_pads: bool,
	/// Maximum arrival distance in light seconds. Excludes unknown distances when set.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_arrival_ls: Option<f64>,
}
impl CommodityQuery {
	/// Checks the commodity request bounds shared by HTTP and MCP.
	#[must_use]
	pub fn is_valid(&self) -> bool {
		!self.commodity.trim().is_empty()
			&& self.commodity.len() <= 128
			&& !self.commodity.chars().any(char::is_control)
			&& self.commodity.bytes().any(|b| b.is_ascii_alphanumeric())
			&& valid_arrival_distance(self.max_arrival_ls)
			&& valid_nearby(self.center, self.radius_ly, self.limit)
			&& i64::try_from(self.min_stock).is_ok()
			&& i64::try_from(self.min_demand).is_ok()
			&& self.quantity.is_none_or(|n| i64::try_from(n).is_ok())
			&& side_options_match(self.side, self.min_stock, self.min_demand, self.quantity)
			&& self
				.max_age_seconds
				.is_none_or(|n| n <= MAX_COMMODITY_AGE_SECONDS)
	}
}

/// Whether stock, demand and quantity options all apply to the requested side,
/// so neither side silently ignores an option meant for the other.
#[must_use]
pub fn side_options_match(
	side: CommoditySide,
	min_stock: u64,
	min_demand: u64,
	quantity: Option<u64>,
) -> bool {
	match side {
		CommoditySide::Buy => is_default_min_demand(&min_demand) && quantity.is_none(),
		CommoditySide::Sell => min_stock == stock(),
	}
}

/// Canonical station service names accepted by `find_station`. Every name the
/// source mapping in [`station_service`] produces appears here exactly once.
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

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct StationQuery {
	/// Exact canonical service names; a station must offer every one.
	#[cfg_attr(
		feature = "schemars",
		schemars(
			length(min = 1),
			extend("items" = {"type": "string", "enum": STATION_SERVICES})
		)
	)]
	pub services: Vec<String>,
	/// Minimum landing pad size.
	pub min_pad: Option<PadSize>,
	/// Allow a pad size inferred from station type to satisfy `min_pad` when the
	/// station has no observed pad counts.
	#[serde(default)]
	pub allow_inferred_pads: bool,
	/// Maximum distance in light seconds from the arrival star. Stations without
	/// an observed arrival distance are excluded when this is set.
	pub max_arrival_ls: Option<f64>,
	/// Include known fleet and squadron carriers (excluded by default).
	#[serde(default)]
	pub include_carriers: bool,
	/// Explicit [x,y,z] light-year coordinates; omission uses last confirmed commander location.
	#[serde(default, alias = "center_ly", skip_serializing_if = "Option::is_none")]
	pub center: Option<[f64; 3]>,
	/// Search radius in light years, 0 to 100000 (default 100).
	#[serde(default = "radius")]
	pub radius_ly: f64,
	/// Maximum rows, 1 to 100 (default 20).
	#[serde(default = "limit")]
	pub limit: u32,
}

impl StationQuery {
	/// Checks service names and search bounds shared by HTTP and MCP.
	#[must_use]
	pub fn is_valid(&self) -> bool {
		!self.services.is_empty()
			&& self
				.services
				.iter()
				.all(|s| STATION_SERVICES.contains(&s.as_str()))
			&& valid_arrival_distance(self.max_arrival_ls)
			&& valid_nearby(self.center, self.radius_ly, self.limit)
	}
}

/// Star class families accepted by `find_system`: the source class without its
/// subtype digit, so `M` covers `M0` through `M9`. White dwarf, Wolf-Rayet and
/// carbon star families are listed separately.
#[rustfmt::skip]
pub const STAR_CLASSES: &[&str] = &[
	"O", "B", "A", "F", "G", "K", "M", "L", "T", "Y", "TTS", "AeBe",
	"W", "WN", "WNC", "WC", "WO", "CS", "C", "CN", "CJ", "CH", "CHd", "MS", "S",
	"D", "DA", "DAB", "DAO", "DAZ", "DAV", "DB", "DBZ", "DBV", "DO", "DOV", "DQ",
	"DC", "DCV", "DX", "N", "H",
];

/// Cutoffs for the nearest known systems. A system whose value is unknown never
/// satisfies a cutoff on that value.
#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SystemQuery {
	/// Case-insensitive literal start of the system name.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name_prefix: Option<String>,
	/// Main star classes without the subtype digit, for example K or N. Any
	/// listed class matches; an empty list applies no cutoff.
	#[cfg_attr(
		feature = "schemars",
		schemars(extend("items" = {"type": "string", "enum": STAR_CLASSES}))
	)]
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub star_classes: Vec<String>,
	/// Minimum observed population.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_population: Option<u64>,
	/// Maximum observed population. 0 matches only systems observed to be
	/// unpopulated, never an unknown population.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_population: Option<u64>,
	/// Superpower allegiances, for example Federation or Independent, ignoring
	/// case. Any listed allegiance matches; an empty list applies no cutoff.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub allegiances: Vec<String>,
	/// Minimum observed body count.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_bodies: Option<u32>,
	/// Maximum observed body count.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_bodies: Option<u32>,
	/// Only systems seen within this many seconds, at most 3153600000.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_age_seconds: Option<u64>,
	/// Only systems not seen for at least this many seconds, at most 3153600000.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_age_seconds: Option<u64>,
	/// Explicit [x,y,z] light-year coordinates; omission uses last confirmed commander location.
	#[serde(default, alias = "center_ly", skip_serializing_if = "Option::is_none")]
	pub center: Option<[f64; 3]>,
	/// Search radius in light years, 0 to 100000. The default is 100, or no
	/// bound when `name_prefix` is set.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub radius_ly: Option<f64>,
	/// Maximum rows, 1 to 100 (default 20).
	#[serde(default = "limit")]
	pub limit: u32,
}

impl SystemQuery {
	/// The radius to search, or none for a name search that gave no radius.
	#[must_use]
	pub fn radius(&self) -> Option<f64> {
		self.radius_ly
			.or_else(|| self.name_prefix.is_none().then(radius))
	}

	/// Checks cutoffs and search bounds shared by HTTP and MCP. Ranges that no
	/// system can satisfy are refused.
	#[must_use]
	pub fn is_valid(&self) -> bool {
		let label = |text: &str, bytes: usize| {
			!text.trim().is_empty() && text.len() <= bytes && !text.contains('\0')
		};
		self.name_prefix.as_deref().is_none_or(|p| label(p, 256))
			&& self
				.star_classes
				.iter()
				.all(|c| STAR_CLASSES.contains(&c.as_str()))
			&& self.allegiances.iter().all(|a| label(a, 64))
			&& valid_range(self.min_population, self.max_population, i64::MAX as u64)
			&& valid_range(self.min_bodies, self.max_bodies, u32::MAX)
			&& valid_range(
				self.min_age_seconds,
				self.max_age_seconds,
				MAX_COMMODITY_AGE_SECONDS,
			)
			&& valid_nearby(self.center, self.radius_ly.unwrap_or_default(), self.limit)
	}
}

/// Biological genera accepted by `find_exploration_target`, as the localized
/// name and the codex symbol that sources report.
#[rustfmt::skip]
pub const GENERA: &[(&str, &str)] = &[
	("Aleoida", "$Codex_Ent_Aleoids_Genus_Name;"),
	("Amphora Plant", "$Codex_Ent_Vents_Name;"),
	("Anemone", "$Codex_Ent_Sphere_Name;"),
	("Bacterium", "$Codex_Ent_Bacterial_Genus_Name;"),
	("Bark Mounds", "$Codex_Ent_Cone_Name;"),
	("Brain Trees", "$Codex_Ent_Brancae_Name;"),
	("Cactoida", "$Codex_Ent_Cactoid_Genus_Name;"),
	("Clypeus", "$Codex_Ent_Clypeus_Genus_Name;"),
	("Concha", "$Codex_Ent_Conchas_Genus_Name;"),
	("Crystalline Shards", "$Codex_Ent_Ground_Struct_Ice_Name;"),
	("Electricae", "$Codex_Ent_Electricae_Genus_Name;"),
	("Fonticulua", "$Codex_Ent_Fonticulus_Genus_Name;"),
	("Frutexa", "$Codex_Ent_Shrubs_Genus_Name;"),
	("Fumerola", "$Codex_Ent_Fumerolas_Genus_Name;"),
	("Fungoida", "$Codex_Ent_Fungoids_Genus_Name;"),
	("Osseus", "$Codex_Ent_Osseus_Genus_Name;"),
	("Radicoida", "$Codex_Ent_Ingensradices_Genus_Name;"),
	("Recepta", "$Codex_Ent_Recepta_Genus_Name;"),
	("Sinuous Tubers", "$Codex_Ent_Tube_Name;"),
	("Stratum", "$Codex_Ent_Stratum_Genus_Name;"),
	("Tubus", "$Codex_Ent_Tubus_Genus_Name;"),
	("Tussock", "$Codex_Ent_Tussocks_Genus_Name;"),
];

/// Resolve a localized genus name, ignoring case, or an exact codex symbol. Any
/// other spelling is unknown.
#[must_use]
pub fn genus_symbol(value: &str) -> Option<&'static str> {
	let value = value.trim();
	GENERA
		.iter()
		.find(|(name, symbol)| name.eq_ignore_ascii_case(value) || *symbol == value)
		.map(|(_, symbol)| *symbol)
}

/// The localized name of a known codex genus symbol.
#[must_use]
pub fn genus_name(symbol: &str) -> Option<&'static str> {
	GENERA
		.iter()
		.find(|(_, known)| *known == symbol)
		.map(|(name, _)| *name)
}

/// Atmospheres of landable bodies accepted by `find_exploration_target`.
pub const ATMOSPHERES: &[&str] = &[
	"hot thin carbon dioxide",
	"hot thin silicate vapour",
	"hot thin sulphur dioxide",
	"thin ammonia",
	"thin argon",
	"thin argon-rich",
	"thin carbon dioxide",
	"thin carbon dioxide-rich",
	"thin helium",
	"thin methane",
	"thin methane-rich",
	"thin neon",
	"thin neon-rich",
	"thin nitrogen",
	"thin oxygen",
	"thin sulphur dioxide",
	"thin water",
	"thin water-rich",
];

/// Resolve an atmosphere name, ignoring case. Sources spell sulphur two ways.
#[must_use]
pub fn atmosphere_type(value: &str) -> Option<&'static str> {
	let value = value.trim().to_lowercase().replace("sulfur", "sulphur");
	ATMOSPHERES.iter().find(|name| **name == value).copied()
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExplorationKind {
	/// Bodies by estimated mapped value.
	Value,
	/// Bodies by biological signals.
	Biology,
	/// Landable bodies with no footfall reported.
	FirstFootfall,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExplorationSort {
	/// Nearest first.
	#[default]
	Distance,
	/// Highest estimated mapped value in the radius first. Only for `value`.
	Value,
}

#[cfg(feature = "schemars")]
fn optional_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<Option<&'a str>> {
	names.map(Some).chain([None]).collect()
}

/// Cutoffs for the nearest worthwhile bodies. A body whose value is unknown
/// never satisfies a cutoff on that value.
#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExplorationQuery {
	/// What makes a body worthwhile. Each kind refuses the cutoffs of the others.
	pub kind: ExplorationKind,
	/// Order of the results.
	#[serde(default)]
	pub sort: ExplorationSort,
	/// Only bodies known to be landable. Always so for `first_footfall`.
	#[serde(default)]
	pub landable_only: bool,
	/// Maximum distance in light seconds from the arrival star.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_arrival_ls: Option<f64>,
	/// Only bodies observed within this many seconds, at most 3153600000.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_age_seconds: Option<u64>,
	/// Only for `value`: minimum estimated mapped value in credits.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_value: Option<u64>,
	/// Only for `biology`: a genus that a surface scan reported, for example
	/// Stratum. Ignores case; the codex symbol is also accepted.
	#[cfg_attr(
		feature = "schemars",
		schemars(extend("enum" = optional_names(GENERA.iter().map(|(name, _)| *name))))
	)]
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub genus: Option<String>,
	/// Only for `biology`: minimum number of biological signals, from 1.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_bio_count: Option<u32>,
	/// Only for `biology`: maximum surface gravity in g.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_gravity_g: Option<f64>,
	/// Only for `biology`: atmosphere, for example thin ammonia. A body without
	/// an atmosphere has no known one, so it never matches.
	#[cfg_attr(
		feature = "schemars",
		schemars(extend("enum" = optional_names(ATMOSPHERES.iter().copied())))
	)]
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub atmosphere: Option<String>,
	/// Only for `biology`: let a genus search also return bodies that have
	/// biological signals but no reported genera.
	#[serde(default)]
	pub include_unconfirmed: bool,
	/// Explicit [x,y,z] light-year coordinates; omission uses last confirmed commander location.
	#[serde(default, alias = "center_ly", skip_serializing_if = "Option::is_none")]
	pub center: Option<[f64; 3]>,
	/// Search radius in light years, 0 to 100000 (default 100).
	#[serde(default = "radius")]
	pub radius_ly: f64,
	/// Maximum rows, 1 to 100 (default 20).
	#[serde(default = "limit")]
	pub limit: u32,
}

impl ExplorationQuery {
	/// Checks names, cutoffs and search bounds shared by HTTP and MCP, and that
	/// no cutoff belongs to another kind.
	#[must_use]
	pub fn is_valid(&self) -> bool {
		let nonnegative = |n: Option<f64>| n.is_none_or(|n| n.is_finite() && n >= 0.0);
		let value = self.min_value.is_some() || self.sort != ExplorationSort::Distance;
		let biology = self.genus.is_some()
			|| self.min_bio_count.is_some()
			|| self.max_gravity_g.is_some()
			|| self.atmosphere.is_some()
			|| self.include_unconfirmed;
		(!value || self.kind == ExplorationKind::Value)
			&& (!biology || self.kind == ExplorationKind::Biology)
			&& self.min_value.is_none_or(|n| i64::try_from(n).is_ok())
			&& self
				.genus
				.as_deref()
				.is_none_or(|g| genus_symbol(g).is_some())
			&& self.min_bio_count != Some(0)
			&& nonnegative(self.max_gravity_g)
			&& self
				.atmosphere
				.as_deref()
				.is_none_or(|a| atmosphere_type(a).is_some())
			&& valid_arrival_distance(self.max_arrival_ls)
			&& self
				.max_age_seconds
				.is_none_or(|n| n <= MAX_COMMODITY_AGE_SECONDS)
			&& valid_nearby(self.center, self.radius_ly, self.limit)
	}
}

fn valid_range<T: PartialOrd + Copy>(min: Option<T>, max: Option<T>, bound: T) -> bool {
	min.is_none_or(|min| min <= max.unwrap_or(bound)) && max.is_none_or(|max| max <= bound)
}

/// Whether an optional maximum arrival distance is finite and nonnegative.
#[must_use]
pub fn valid_arrival_distance(max_arrival_ls: Option<f64>) -> bool {
	max_arrival_ls.is_none_or(|n| n.is_finite() && n >= 0.0)
}

fn valid_nearby(center: Option<[f64; 3]>, radius_ly: f64, limit: u32) -> bool {
	(0.0..=100_000.0).contains(&radius_ly)
		&& (1..=100).contains(&limit)
		&& center.is_none_or(|p| p.iter().all(|n| n.abs() <= 1e7))
}

fn radius() -> f64 {
	100.0
}
fn limit() -> u32 {
	20
}
#[must_use]
pub const fn default_min_demand() -> u64 {
	1
}

#[must_use]
pub const fn is_default_min_demand(value: &u64) -> bool {
	*value == default_min_demand()
}

fn stock() -> u64 {
	1
}
fn carriers() -> bool {
	true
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
		let query = |services: Value| {
			from_value::<StationQuery>(json!({"services": services}))
				.unwrap()
				.is_valid()
		};
		assert!(query(json!(["Vista Genomics", "Repair"])));
		assert!(!query(json!(["vistagenomics"])));
		assert!(!query(json!(["Future Service"])));
		assert!(!query(json!([])));
	}

	#[test]
	fn system_wire_defaults_ranges_and_classes() {
		let query: SystemQuery = from_value(json!({})).unwrap();
		assert!(query.is_valid());
		assert_eq!(query.radius(), Some(100.0));
		assert_eq!(to_value(query).unwrap(), json!({"limit": 20}));
		for (input, radius) in [
			(json!({"name_prefix": "Sol"}), None),
			(json!({"name_prefix": "Sol", "radius_ly": 5}), Some(5.0)),
		] {
			assert_eq!(from_value::<SystemQuery>(input).unwrap().radius(), radius);
		}
		let expected = json!({
			"name_prefix": "Col 285", "star_classes": ["K", "DA", "AeBe"], "min_population": 0,
			"max_population": i64::MAX, "allegiances": ["Independent"], "min_bodies": 5,
			"max_bodies": 5, "max_age_seconds": MAX_COMMODITY_AGE_SECONDS, "min_age_seconds": 0,
			"center": [1e7, -1e7, 0.0], "radius_ly": 100_000.0, "limit": 100
		});
		let query: SystemQuery = from_value(expected.clone()).unwrap();
		assert!(query.is_valid());
		assert_eq!(to_value(query).unwrap(), expected);
		for invalid in [
			json!({"name_prefix": ""}),
			json!({"name_prefix": "\0"}),
			json!({"name_prefix": "x".repeat(257)}),
			json!({"star_classes": ["K5"]}),
			json!({"star_classes": ["K", ""]}),
			json!({"allegiances": [" "]}),
			json!({"min_population": 1, "max_population": 0}),
			json!({"min_population": u64::MAX}),
			json!({"max_population": u64::MAX}),
			json!({"min_bodies": 2, "max_bodies": 1}),
			json!({"min_age_seconds": 2, "max_age_seconds": 1}),
			json!({"min_age_seconds": MAX_COMMODITY_AGE_SECONDS + 1}),
			json!({"radius_ly": -1}),
			json!({"radius_ly": 100_001}),
			json!({"limit": 0}),
			json!({"center": [1e7 + 1.0, 0, 0]}),
		] {
			let query: SystemQuery = from_value(invalid.clone()).unwrap();
			assert!(!query.is_valid(), "{invalid}");
		}
		for malformed in [
			json!({"unknown": 1}),
			json!({"min_bodies": -1}),
			json!({"star_classes": "K"}),
		] {
			assert!(from_value::<SystemQuery>(malformed).is_err());
		}
	}

	#[test]
	fn exploration_names_resolve_only_known_spellings() {
		assert!(GENERA.is_sorted(), "sorted and unique");
		assert!(ATMOSPHERES.is_sorted(), "sorted and unique");
		for &(name, symbol) in GENERA {
			for spelling in [name, &name.to_uppercase(), &format!(" {name} "), symbol] {
				assert_eq!(genus_symbol(spelling), Some(symbol), "{spelling}");
			}
			assert_eq!(genus_name(symbol), Some(name));
		}
		for unknown in ["", "Strat", "Stratums", "$codex_ent_stratum_genus_name;"] {
			assert_eq!(genus_symbol(unknown), None, "{unknown}");
		}
		assert_eq!(genus_name("$Codex_Ent_Future_Genus_Name;"), None);
		for &name in ATMOSPHERES {
			assert_eq!(atmosphere_type(&name.to_uppercase()), Some(name));
		}
		assert_eq!(
			atmosphere_type("Thin Sulfur Dioxide"),
			Some("thin sulphur dioxide")
		);
		for unknown in ["", "ammonia", "none"] {
			assert_eq!(atmosphere_type(unknown), None, "{unknown}");
		}
	}

	#[test]
	fn exploration_wire_defaults_bounds_and_kinds() {
		let query: ExplorationQuery = from_value(json!({"kind": "first_footfall"})).unwrap();
		assert!(query.is_valid());
		assert_eq!(
			to_value(query).unwrap(),
			json!({"kind": "first_footfall", "sort": "distance", "landable_only": false,
				"include_unconfirmed": false, "radius_ly": 100.0, "limit": 20})
		);
		for full in [
			json!({"kind": "value", "sort": "value", "min_value": i64::MAX, "landable_only": true,
				"include_unconfirmed": false, "max_arrival_ls": 0.0, "max_age_seconds": 0,
				"center": [1e7, 0.0, -1e7], "radius_ly": 0.0, "limit": 1}),
			json!({"kind": "biology", "sort": "distance", "genus": "stratum", "min_bio_count": 1,
				"max_gravity_g": 0.5, "atmosphere": "Thin Ammonia", "include_unconfirmed": true,
				"landable_only": true, "radius_ly": 100_000.0, "limit": 100}),
		] {
			let query: ExplorationQuery = from_value(full.clone()).unwrap();
			assert!(query.is_valid(), "{full}");
			assert_eq!(to_value(query).unwrap(), full);
		}
		for invalid in [
			json!({"kind": "value", "min_value": u64::MAX}),
			json!({"kind": "value", "genus": "Stratum"}),
			json!({"kind": "value", "include_unconfirmed": true}),
			json!({"kind": "biology", "sort": "value"}),
			json!({"kind": "biology", "min_value": 1}),
			json!({"kind": "biology", "genus": "Strattum"}),
			json!({"kind": "biology", "min_bio_count": 0}),
			json!({"kind": "biology", "max_gravity_g": -0.1}),
			json!({"kind": "biology", "atmosphere": "ammonia"}),
			json!({"kind": "first_footfall", "min_bio_count": 1}),
			json!({"kind": "first_footfall", "max_gravity_g": 1}),
			json!({"kind": "first_footfall", "max_arrival_ls": -1}),
			json!({"kind": "first_footfall", "max_age_seconds": MAX_COMMODITY_AGE_SECONDS + 1}),
			json!({"kind": "first_footfall", "radius_ly": 100_001}),
			json!({"kind": "first_footfall", "limit": 101}),
			json!({"kind": "first_footfall", "center": [0, 1e7 + 1.0, 0]}),
		] {
			let query: ExplorationQuery = from_value(invalid.clone()).unwrap();
			assert!(!query.is_valid(), "{invalid}");
		}
		for malformed in [
			json!({}),
			json!({"kind": "footfall"}),
			json!({"kind": "value", "unknown": 1}),
			json!({"kind": "value", "sort": "age"}),
			json!({"kind": "biology", "min_bio_count": -1}),
		] {
			assert!(from_value::<ExplorationQuery>(malformed).is_err());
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
			assert!(from_value::<ConstructionQuery>(invalid).is_err());
		}
	}

	#[test]
	fn haul_requires_stated_capacity_and_valid_bounds_and_selectors() {
		for missing_or_invalid in [
			json!({}),
			json!({"cargo_capacity":1.5}),
			json!({"cargo_capacity":1,"unexpected":true}),
		] {
			assert!(serde_json::from_value::<ConstructionHaulQuery>(missing_or_invalid).is_err());
		}
		for invalid in [
			json!({"cargo_capacity":0}),
			json!({"cargo_capacity":4097}),
			json!({"cargo_capacity":1,"max_market_age_seconds":59}),
			json!({"cargo_capacity":1,"max_market_age_seconds":604_801}),
			json!({"cargo_capacity":1,"market_id":"01"}),
			json!({"cargo_capacity":1,"station_name":""}),
			json!({"cargo_capacity":1,"market_id":"1","station_name":"Depot"}),
		] {
			assert!(
				serde_json::from_value::<ConstructionHaulQuery>(invalid)
					.unwrap()
					.validate()
					.is_err()
			);
		}
		for valid in [
			json!({"cargo_capacity":1}),
			json!({"cargo_capacity":4096,"max_market_age_seconds":604_800,"market_id":"18446744073709551615"}),
			json!({"cargo_capacity":1,"max_market_age_seconds":60,"station_name":"Depot"}),
		] {
			assert!(
				serde_json::from_value::<ConstructionHaulQuery>(valid)
					.unwrap()
					.validate()
					.is_ok()
			);
		}
	}

	#[test]
	fn commodity_wire_defaults_explicit_fields_and_center_alias() {
		let query: CommodityQuery = from_value(json!({"commodity": "gold"})).unwrap();
		assert_eq!(
			to_value(query).unwrap(),
			json!({
				"commodity": "gold", "radius_ly": 100.0, "limit": 20, "min_stock": 1,
				"max_age_seconds": null, "include_carriers": true
			})
		);
		let expected = json!({
			"commodity": "gold", "center": [1.0, -2.0, 3.0], "radius_ly": 50.0,
			"limit": 100, "min_stock": 5, "max_age_seconds": 3600, "include_carriers": false
		});
		let mut alias = expected.as_object().unwrap().clone();
		let center = alias.remove("center").unwrap();
		alias.insert("center_ly".into(), center);
		for input in [expected.clone(), Value::Object(alias)] {
			let query: CommodityQuery = from_value(input).unwrap();
			assert_eq!(to_value(query).unwrap(), expected);
		}
		for invalid in [
			json!({}),
			json!({"commodity": "gold", "unexpected": true}),
			json!({"commodity": "gold", "center": [0, 0, 0], "center_ly": [1, 1, 1]}),
		] {
			assert!(from_value::<CommodityQuery>(invalid).is_err());
		}
	}

	#[test]
	fn commodity_validation_retains_query_limits() {
		let limits = [
			(json!({"radius_ly": 0, "limit": 1, "min_stock": 0}), true),
			(
				json!({
					"radius_ly": 100_000, "limit": 100, "min_stock": i64::MAX,
					"max_age_seconds": MAX_COMMODITY_AGE_SECONDS, "center": [1e7, -1e7, 0]
				}),
				true,
			),
			(json!({"radius_ly": -1}), false),
			(json!({"radius_ly": 100_001}), false),
			(json!({"limit": 0}), false),
			(json!({"limit": 101}), false),
			(json!({"min_stock": u64::MAX}), false),
			(
				json!({"max_age_seconds": MAX_COMMODITY_AGE_SECONDS + 1}),
				false,
			),
			(json!({"max_age_seconds": u64::MAX}), false),
			(json!({"center": [1e7 + 1.0, 0, 0]}), false),
			(
				json!({"side": "sell", "min_stock": 1, "min_demand": i64::MAX, "quantity": 0}),
				true,
			),
			(json!({"side": "buy", "min_demand": 1}), true),
			(json!({"side": "sell", "min_demand": u64::MAX}), false),
			(json!({"side": "sell", "quantity": u64::MAX}), false),
			(json!({"side": "sell", "min_stock": 5}), false),
			(json!({"min_demand": 5}), false),
			(json!({"quantity": 300}), false),
		];
		for (input, valid) in limits {
			let mut input = input;
			input["commodity"] = json!("gold");
			let args: CommodityQuery = from_value(input.clone()).unwrap();
			assert_eq!(args.is_valid(), valid, "{input}");
		}
	}
}
