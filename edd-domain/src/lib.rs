//! Canonical, infrastructure-independent values for the sample importer.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod query;

mod values;
pub use values::{
	ArrivalDistanceLs, BodyId, CollectorId, CommanderId, DemandId, EventId, GameBodyId,
	ImportRunId, MaterialCount, MaterialKey, MaterialPercent, ObservationRef, Presence,
	ProviderKey, RAW_MATERIAL_REGISTRY_VERSION, RAW_MATERIALS, RadiusLy, SnapshotId, SystemAddress,
	SystemId, TemperatureK,
};
mod body_tree;
pub use body_tree::{BodyTreeValidation, ParentReference, validate_body_tree};
pub mod confirmed_location;
mod interest;
pub use interest::CoarseInterest;
mod hydration;
pub use hydration::{DetailTier, HydrationSuggestion};
mod work;
pub use work::WorkState;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PositionLy {
	pub x: f64,
	pub y: f64,
	pub z: f64,
}
impl PositionLy {
	/// Returns the position if its coordinates are finite.
	///
	/// # Errors
	///
	/// Returns an error if any position coordinate is non-finite.
	pub fn validate(self) -> Result<Self> {
		ensure!(
			[self.x, self.y, self.z].iter().all(|v| v.is_finite()),
			"non-finite coordinates"
		);
		Ok(self)
	}
	#[must_use]
	pub fn distance_ly(self, other: Self) -> f64 {
		(self.x - other.x)
			.hypot(self.y - other.y)
			.hypot(self.z - other.z)
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BodyObservation {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub provider_id: Option<String>,
	pub game_body_id: Option<GameBodyId>,
	pub body_address: Option<SystemAddress>,
	pub name: String,
	pub body_type: Option<String>,
	pub sub_type: Option<String>,
	pub landable: Option<bool>,
	pub arrival_distance_ls: Option<ArrivalDistanceLs>,
	pub surface_temperature_k: Option<TemperatureK>,
	/// Source parent chain, not a resolved database parent FK.
	pub parents: Option<Vec<BTreeMap<String, u64>>>,
	/// None means not supplied, not zero material composition.
	pub material_percent: Option<BTreeMap<String, MaterialPercent>>,
	pub observed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemObservation {
	pub system_address: Option<SystemAddress>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub provider_id: Option<String>,
	pub name: String,
	pub position_ly: Option<PositionLy>,
	/// None means body data not supplied; Some([]) is a supplied empty list.
	pub bodies: Option<Vec<BodyObservation>>,
	pub observed_at: Option<String>,
	pub provider: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RegionalSystem {
	pub distance_ly: f64,
	pub system: SystemObservation,
}
