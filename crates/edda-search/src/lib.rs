//! Typed retained-catalog queries and PostgreSQL read adapter.
mod center;
mod postgres;
mod query;
mod result;
pub use center::{
    MAX_CENTER_ALTERNATIVES, PublicCenterAlternative, PublicCenterLookup, PublicCenterResolution,
    PublicCenterSelector, resolve_center_evidence, resolve_public_center,
};
pub use postgres::{
    MATERIAL_SEARCH_SQL, search_material, search_material_page, search_material_query,
};
pub use query::{MAX_CURSOR_BYTES, MaterialFilters, MaterialQuery};
pub use result::{MaterialCoverage, MaterialPage, QueryError};
use serde::{Deserialize, Serialize};
#[derive(Debug, Serialize, Deserialize)]
pub struct MaterialBody {
    pub system_address: String,
    pub system_name: String,
    pub game_body_id: i64,
    pub body_name: String,
    pub distance_ly: f64,
    pub material_percent: f64,
    pub landable: Option<bool>,
    pub arrival_distance_ls: Option<f64>,
    pub temperature_k: Option<f64>,
    pub observed_at: Option<String>,
    pub provider: String,
    pub source_sha256: String,
}
