//! HTTP bridge arguments; no database or source-provider access.
use rmcp::schemars;
use serde::{Deserialize, Serialize};
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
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
impl Args {
	pub fn validate(&self) -> anyhow::Result<()> {
		anyhow::ensure!(
			!self.commodity.trim().is_empty()
				&& self.commodity.len() <= 128
				&& !self.commodity.chars().any(char::is_control)
				&& self.commodity.bytes().any(|b| b.is_ascii_alphanumeric())
				&& self.radius_ly.is_finite()
				&& (0.0..=100_000.0).contains(&self.radius_ly)
				&& (1..=100).contains(&self.limit)
				&& self.min_stock <= i64::MAX as u64
				&& self.max_age_seconds.is_none_or(|n| n <= i64::MAX as u64)
				&& self
					.center
					.is_none_or(|p| p.iter().all(|n| n.is_finite() && n.abs() <= 1e7)),
			"invalid_commodity_query"
		);
		Ok(())
	}
}
