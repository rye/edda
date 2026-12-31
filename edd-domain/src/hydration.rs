//! Shared detail tiers and a bounded, unauthenticated suggestion; this grants no work.
use crate::PositionLy;
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// How much the material catalog knows, or should know, about a system.
///
/// The tiers go from the least to the most detail. An import for one tier also brings the
/// tiers before it, as far as the source has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailTier {
	/// The names and positions of systems, without their bodies.
	SystemCoordinates,
	/// The bodies too, for example with their class and whether a ship can land.
	BodyDetails,
	/// The raw materials on the surface of the bodies too.
	BodyMaterials,
}
impl DetailTier {
	/// The name of the tier, as in JSON and in the database.
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::SystemCoordinates => "system_coordinates",
			Self::BodyDetails => "body_details",
			Self::BodyMaterials => "body_materials",
		}
	}
	/// Reads a tier from its name.
	///
	/// # Errors
	///
	/// Returns an error if no tier has exactly this name. The names are those of
	/// [`as_str`](Self::as_str).
	pub fn parse(s: &str) -> Result<Self> {
		match s {
			"system_coordinates" => Ok(Self::SystemCoordinates),
			"body_details" => Ok(Self::BodyDetails),
			"body_materials" => Ok(Self::BodyMaterials),
			_ => anyhow::bail!("unsupported detail tier"),
		}
	}
}

/// A part of the galaxy that would be worth more detail in the material catalog.
///
/// A search for materials returns one with every page. It is only a hint: it says nothing
/// about whether the detail is missing, and nothing happens until somebody asks the cache
/// for the work. `edd-cache-client` turns a suggestion into such a request. The numbers
/// are not checked here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HydrationSuggestion {
	/// The middle of the area. A search suggests its own center.
	pub center: PositionLy,
	/// The radius of the area in light-years. A search suggests its own radius.
	pub radius_ly: f64,
	/// How much detail is wanted. A search suggests [`DetailTier::BodyMaterials`].
	pub tier: DetailTier,
	/// Identifies the search that made the suggestion: a SHA-256 digest in 64 hex digits.
	///
	/// All pages of one search have the same, so that the cache can see that they ask for
	/// the same thing.
	pub query_fingerprint: String,
}
