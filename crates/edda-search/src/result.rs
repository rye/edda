//! Typed query outcomes. Dynamic source manifests remain bounded provenance data.
use crate::{MaterialBody, MaterialFilters};
use edda_domain::{HydrationSuggestion, PositionLy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Debug, Serialize, Deserialize)]
pub struct MaterialPage {
    pub center_ly: PositionLy,
    pub radius_ly: f64,
    pub material: String,
    pub filters: MaterialFilters,
    pub catalog_generation: i64,
    pub results: Vec<MaterialBody>,
    pub limit: u32,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub sort: Vec<String>,
    pub hydration_suggestion: HydrationSuggestion,
    pub coverage: MaterialCoverage,
    pub interpretation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query_plan: Option<Value>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct MaterialCoverage {
    pub status: String,
    pub catalog_systems_with_source_data: i64,
    pub catalog_source_artifacts: i64,
    pub source_tier_statuses: Vec<Value>,
    pub nearby_retained_systems: i64,
    pub nearby_systems_with_body_observations: i64,
    pub source_artifacts: Vec<Value>,
    pub source_artifacts_truncated: bool,
    pub empty_result_reason: Option<String>,
    pub reason: String,
}
/// Safe continuation errors may cross the transport boundary; SQL errors may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryError {
    CursorQueryMismatch,
    CursorStale,
    CenterResolutionStale,
}
impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
 Self::CursorQueryMismatch=>"cursor_query_mismatch: normalized filters, center and page size must match",
 Self::CursorStale=>"cursor_stale: catalog generation changed; restart the search",
 Self::CenterResolutionStale=>"center_resolution_stale: public catalog changed after center resolution; retry the search",
 })
    }
}
impl std::error::Error for QueryError {}
