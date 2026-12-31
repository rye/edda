//! The search for bodies with a raw material, in the material catalog.
//!
//! [`search_material`] answers one question: which bodies near a point have a raw
//! material such as polonium on their surface? The answer comes from the *material
//! catalog*, the PostgreSQL schema `edda_catalog`. It has only chosen systems from public
//! sources, so it knows only a part of the galaxy. The crate `edd-catalog` creates it, and
//! its page says how systems get into it.
//!
//! # Which search to use
//!
//! **New code should use `edd-galaxy-search`.** Its `search_materials` answers the same
//! question from the much larger schema `galaxy`, and the crate has searches for systems,
//! stations, markets and routes too. Neither search sees the data of the other.
//!
//! | Crate | What it searches | Used by |
//! |---|---|---|
//! | `edd-galaxy-search` | The schema `galaxy`, everything about the galaxy | The HTTP API with the dashboard, and the galaxy tools of the MCP server |
//! | `edd-search` (this crate) | The schema `edda_catalog`, materials only | The MCP tool `search_bodies`, and `eddington catalog search` |
//!
//! Use this crate where the answer has to come from the material catalog. Its pages name
//! the source of each result, and say what the catalog has near the center and what a
//! client could ask the cache for to improve the answer.
//!
//! # Search
//!
//! 1. Make a [`MaterialQuery`] with a center, a radius, a material and a page size.
//!    [`MaterialFilters`] narrows it.
//! 2. Call [`search_material`]. It checks the query and returns a [`MaterialPage`] with a
//!    [`MaterialBody`] for each result, the nearest first.
//! 3. For the next page, put [`MaterialPage::next_cursor`] into [`MaterialQuery::cursor`]
//!    and change nothing else.
//!
//! ```
//! use edd_domain::PositionLy;
//! use edd_search::{MaterialBody, MaterialQuery, QueryError, search_material};
//!
//! /// All landable bodies with at least 1% polonium within 100 light-years of a point.
//! async fn rich_bodies(
//!     db: &mut sqlx::PgConnection,
//!     center: PositionLy,
//! ) -> anyhow::Result<Vec<MaterialBody>> {
//!     let mut query = MaterialQuery::new(center, 100.0, "polonium", 50);
//!     query.filters.min_material_percent = Some(1.0);
//!     let mut bodies = Vec::new();
//!     loop {
//!         match search_material(db, &query).await {
//!             Ok(page) => {
//!                 bodies.extend(page.results);
//!                 query.cursor = page.next_cursor;
//!                 if query.cursor.is_none() {
//!                     return Ok(bodies);
//!                 }
//!             }
//!             // The catalog changed between two pages, so start again.
//!             Err(error) if error.downcast_ref() == Some(&QueryError::CursorStale) => {
//!                 bodies.clear();
//!                 query.cursor = None;
//!             }
//!             Err(error) => return Err(error),
//!         }
//!     }
//! }
//! ```
//!
//! # Use a system as the center
//!
//! A query needs coordinates. If a client names a system instead, look the system up with
//! `edd_catalog::read::resolve_system`, and copy the result into a [`PublicCenterLookup`].
//! [`resolve_public_center`] turns that into either a position or an answer that tells the
//! client why there is none. This crate does not do the lookup itself.
//!
//! ```
//! use edd_catalog::read::{LookupOutcome, SystemLookup, SystemMatch};
//! use edd_search::{PublicCenterAlternative, PublicCenterLookup, PublicCenterMatch};
//!
//! fn alternative(system: SystemMatch) -> PublicCenterAlternative {
//!     PublicCenterAlternative {
//!         system_address: system.system_address,
//!         name: system.name,
//!         position_ly: system.position_ly,
//!     }
//! }
//!
//! /// The lookup should have the limit `MAX_CENTER_ALTERNATIVES`.
//! fn center_lookup(lookup: SystemLookup) -> PublicCenterLookup {
//!     PublicCenterLookup {
//!         catalog_generation: lookup.catalog_generation,
//!         found: match lookup.outcome {
//!             LookupOutcome::Resolved(system) => {
//!                 PublicCenterMatch::Resolved(alternative(system))
//!             }
//!             LookupOutcome::Ambiguous { alternatives, has_more } => {
//!                 PublicCenterMatch::Ambiguous {
//!                     alternatives: alternatives.into_iter().map(alternative).collect(),
//!                     has_more,
//!                 }
//!             }
//!             LookupOutcome::NotFound => PublicCenterMatch::NotFound,
//!             LookupOutcome::Unresolved { .. } => PublicCenterMatch::Unresolved,
//!         },
//!     }
//! }
//! ```
//!
//! Put the generation of the resolution into
//! [`MaterialQuery::resolved_center_generation`], so that the search fails if the catalog
//! has changed in between.
//!
//! # What a result means
//!
//! - The percentage is the share of the material in the surface of the body. It says
//!   nothing about how much a player finds at a place there.
//! - An empty page does not mean that there are no such bodies.
//!   [`MaterialCoverage::empty_result_reason`] says what the catalog lacks.
//! - The *catalog generation* is a number that grows with changes of the catalog. A
//!   cursor is valid for one generation only. See [`QueryError::CursorStale`].
mod center;
mod postgres;
mod query;
mod result;
pub use center::{
	MAX_CENTER_ALTERNATIVES, PublicCenterAlternative, PublicCenterLookup, PublicCenterMatch,
	PublicCenterResolution, PublicCenterSelector, resolve_public_center,
};
pub use postgres::{MATERIAL_SEARCH_SQL, explain_material, search_material};
pub use query::{MAX_CURSOR_BYTES, MaterialFilters, MaterialQuery};
pub use result::{MaterialCoverage, MaterialPage, QueryError};
use serde::{Deserialize, Serialize};
/// A body that has the material of a search.
///
/// The attributes come from one observation, the one that the catalog prefers for this
/// body. They are not mixed from several sources.
#[derive(Debug, Serialize, Deserialize)]
pub struct MaterialBody {
	/// The game's number of the system, as decimal text.
	pub system_address: String,
	/// The name of the system in the catalog.
	pub system_name: String,
	/// The game's number of the body, unique only within its system.
	pub game_body_id: i64,
	/// The name of the body, as the source wrote it.
	pub body_name: String,
	/// Light-years from the center of the search to the system.
	pub distance_ly: f64,
	/// The share of the material in the surface of the body, in percent.
	pub material_percent: f64,
	/// Whether a ship can land there, or `None` if the source does not say.
	pub landable: Option<bool>,
	/// Light-seconds from the star at which ships arrive, or `None` if not known.
	pub arrival_distance_ls: Option<f64>,
	/// The surface temperature in kelvins, or `None` if not known.
	pub temperature_k: Option<f64>,
	/// When the source last updated its record of the body, or `None` if it does not say.
	///
	/// The time is in UTC and in PostgreSQL's text form, such as `2026-01-31
	/// 12:00:00+00`.
	pub observed_at: Option<String>,
	/// The public source of the observation, for example `spansh` or `edsm`.
	pub provider: String,
	/// The SHA-256 digest of the source file, in 64 hex digits.
	///
	/// It tells which version of the source's data this came from.
	pub source_sha256: String,
}
