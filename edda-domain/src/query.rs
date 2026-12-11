//! Wire requests shared by HTTP and MCP.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ConstructionQuery {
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
	#[serde(default = "stock")]
	pub min_stock: u64,
	#[serde(default)]
	pub max_age_seconds: Option<u64>,
	#[serde(default = "carriers")]
	pub include_carriers: bool,
}
fn radius() -> f64 {
	100.0
}
fn limit() -> u32 {
	20
}
fn stock() -> u64 {
	1
}
fn carriers() -> bool {
	true
}
