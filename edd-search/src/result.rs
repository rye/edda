//! What a search returns, and the errors that a client may see.
use crate::{MaterialBody, MaterialFilters};
use edd_domain::{HydrationSuggestion, PositionLy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
/// One page of a search, with what a reader needs to judge it.
///
/// The whole page is read from one state of the catalog.
#[derive(Debug, Serialize, Deserialize)]
pub struct MaterialPage {
	/// The center that was searched, in the game's galactic coordinates.
	pub center_ly: PositionLy,
	/// The radius that was searched, in light-years.
	pub radius_ly: f64,
	/// The material that was searched, in lowercase.
	pub material: String,
	/// The filters that were applied.
	pub filters: MaterialFilters,
	/// The catalog generation that the page was read from.
	pub catalog_generation: i64,
	/// The bodies: the nearest first, and at the same distance the richest first.
	pub results: Vec<MaterialBody>,
	/// The page size that was asked for.
	pub limit: u32,
	/// Whether more bodies match after this page.
	pub has_more: bool,
	/// The cursor for the next page, or `None` if this is the last one.
	///
	/// Put it into [`MaterialQuery::cursor`](crate::MaterialQuery::cursor).
	pub next_cursor: Option<String>,
	/// The order of the results in words, one text for each key. It is the same for every
	/// page.
	pub sort: Vec<String>,
	/// What a client could ask the cache for to improve this search.
	///
	/// It is part of every page, also if nothing is missing. Nothing happens unless a
	/// client sends it: `edd_cache_client::request_for` makes a request of it, and
	/// `DemandClient::submit` sends that.
	pub hydration_suggestion: HydrationSuggestion,
	/// How much the catalog knows about the area that was searched.
	pub coverage: MaterialCoverage,
	/// A fixed sentence for clients that says what the results do not claim.
	pub interpretation: String,
	/// PostgreSQL's plan of the search with its timing, as JSON.
	///
	/// Only [`explain_material`](crate::explain_material) sets it.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub query_plan: Option<Value>,
}
/// What the material catalog has near the center of a search, and where it came from.
///
/// It helps to judge an empty or short page. It never says that an area is complete.
///
/// An *artifact* is one extract of a source's data that was imported.
#[derive(Debug, Serialize, Deserialize)]
pub struct MaterialCoverage {
	/// Always `partial`.
	pub status: String,
	/// How many systems the whole catalog has a source record of.
	pub catalog_systems_with_source_data: i64,
	/// How many artifacts the whole catalog has.
	pub catalog_source_artifacts: i64,
	/// What each source gave for the systems within the radius.
	///
	/// Each entry is an object with `provider`, `tier`, `status` and `source_systems`.
	/// The last one is the number of systems with that status. A system counts once for
	/// each artifact. The tiers are those of [`DetailTier`](edd_domain::DetailTier). The
	/// `edd-catalog` crate explains the statuses, such as `evicted`.
	pub source_tier_statuses: Vec<Value>,
	/// How many systems with a position the catalog has within the radius.
	pub nearby_retained_systems: i64,
	/// How many of [`nearby_retained_systems`](Self::nearby_retained_systems) have
	/// details of a body.
	pub nearby_systems_with_body_observations: i64,
	/// The newest artifacts of the whole catalog, at most 50.
	///
	/// Each entry is an object. Its keys are `artifact_key`, `provider`, `source_sha256`,
	/// `imported_at`, `coverage_status`, `source_scan_complete`, `systems_scanned`,
	/// `systems_selected`, `declared_coverage`, `regional_acquisition`,
	/// `earliest_body_observed_at` and `latest_body_observed_at`. A value is null if the
	/// artifact does not state it.
	pub source_artifacts: Vec<Value>,
	/// Whether the catalog has more artifacts than
	/// [`source_artifacts`](Self::source_artifacts) lists.
	pub source_artifacts_truncated: bool,
	/// Why the page is empty, or `None` if it has results. The first that applies counts.
	///
	/// - `no_more_retained_matches`: the pages before had all the matches.
	/// - `no_retained_systems_in_radius`: the catalog has no system there.
	/// - `no_retained_body_observations_in_radius`: it has systems there, but no details
	///   of a body. They were never imported, or were deleted, or the source had none.
	/// - `no_retained_match_with_evicted_material_detail`: nothing matches, but materials
	///   of some systems there were deleted to save space. A new import can bring them
	///   back.
	/// - `no_matching_retained_material_bodies`: nothing that the catalog has there
	///   matches.
	pub empty_result_reason: Option<String>,
	/// A fixed sentence for clients that says why the status is `partial`.
	pub reason: String,
}
/// An error that a client can correct by sending another query.
///
/// [`search_material`](crate::search_material) returns it inside an [`anyhow::Error`],
/// where [`downcast_ref`](anyhow::Error::downcast_ref) finds it. Its text may be shown to
/// a client. Other errors of a search can contain details of the database, so do not show
/// those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryError {
	/// The cursor belongs to a query with another center, radius, material, filter or
	/// page size.
	CursorQueryMismatch,
	/// The catalog changed after the page that the cursor came from.
	///
	/// Start the search again without a cursor.
	CursorStale,
	/// The catalog changed after the position of the center was looked up.
	///
	/// Look the center up again. See
	/// [`MaterialQuery::resolved_center_generation`](crate::MaterialQuery::resolved_center_generation).
	CenterResolutionStale,
}
impl std::fmt::Display for QueryError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(match self {
			Self::CursorQueryMismatch => {
				"cursor_query_mismatch: normalized filters, center and page size must match"
			}
			Self::CursorStale => "cursor_stale: catalog generation changed; restart the search",
			Self::CenterResolutionStale => {
				"center_resolution_stale: public catalog changed after center resolution; retry the search"
			}
		})
	}
}
impl std::error::Error for QueryError {}
