//! Shared detail tiers and a bounded, unauthenticated suggestion; this grants no work.
use crate::PositionLy;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailTier {
    SystemCoordinates,
    BodyDetails,
    BodyMaterials,
}
impl DetailTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SystemCoordinates => "system_coordinates",
            Self::BodyDetails => "body_details",
            Self::BodyMaterials => "body_materials",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "system_coordinates" => Ok(Self::SystemCoordinates),
            "body_details" => Ok(Self::BodyDetails),
            "body_materials" => Ok(Self::BodyMaterials),
            _ => anyhow::bail!("unsupported detail tier"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HydrationSuggestion {
    pub center: PositionLy,
    pub radius_ly: f64,
    pub tier: DetailTier,
    pub query_fingerprint: String,
}
