//! The values and messages that several Eddington programs share.
//!
//! Eddington is a server for players of Elite Dangerous. It keeps the journal of one or
//! more commanders, which is private, and a public database of the galaxy. This crate
//! defines the terms that its programs have in common, so that they understand each
//! other. It checks values, but it opens no file, connection or database.
//!
//! # What is here
//!
//! - **Requests.** The module [`query`] has the questions that a program with read access
//!   can ask about a commander or about the database, with the HTTP address of each. The
//!   MCP server passes the same questions on to the HTTP API.
//! - **Public observations.** A [`SystemObservation`] with its [`BodyObservation`]s is
//!   what one public source, such as Spansh or EDSM, reports about a system.
//!   [`validate_body_tree`] checks which body orbits which.
//! - **Where a commander is.** [`confirmed_location`] reads the position from an answer
//!   of the API. [`CoarseInterest`] is the little that the cache learns about it.
//! - **Work on the material catalog.** A [`HydrationSuggestion`] says which part of the
//!   galaxy would be worth more detail, a [`DetailTier`] how much detail, and a
//!   [`WorkState`] how far a job is.
//! - **Values with a unit or a format**, listed below.
//!
//! The *material catalog* is the smaller of Eddington's two stores of public facts, which the
//! documentation of the program `eddington` explains. It holds only some systems, with their
//! raw materials, and more can be imported from public sources. Bringing in more detail
//! about systems is called *hydration*. The *cache* is the
//! Eddington program that decides which systems get it: it queues a job for each part, and
//! other programs, the workers, carry the jobs out. Its code is in the crates `edd-cache`
//! and `edd-cache-controller`. The other store, the whole galaxy, has types of its own in
//! the crate `edd-galaxy-model`.
//!
//! # Values
//!
//! | Type | Meaning | In JSON |
//! | --- | --- | --- |
//! | [`SystemAddress`] | The game's number of a system | Text, in decimal |
//! | [`GameBodyId`] | The game's number of a body within its system | Number |
//! | [`SystemId`], [`BodyId`] | A row of the material catalog | Number above 0 |
//! | [`RadiusLy`] | A radius in light-years | Number from 0 |
//! | [`ArrivalDistanceLs`] | The distance from the arrival star in light-seconds | Number from 0 |
//! | [`TemperatureK`] | A temperature in kelvins | Number from 0 |
//! | [`MaterialPercent`] | A share of the surface in percent | Number from 0 to 100 |
//! | [`MaterialCount`] | How many units of a material a commander has | Whole number from 0 |
//! | [`MaterialKey`] | The name of a material in lowercase | Text |
//! | [`CommanderId`] | The ID of a commander on the server, not their name in the game | Text |
//! | [`CollectorId`] | A collector, the program that sends a commander's journal | Text |
//!
//! [`EventId`], [`SnapshotId`], [`ImportRunId`] and [`DemandId`] have the same format as
//! [`CommanderId`]. No other Eddington crate uses them: the programs pass such IDs as
//! plain text.
//!
//! The types whose values have limits check them, also when they are read from JSON.
//! [`PositionLy`], [`CoarseInterest`] and [`ObservationRef`] do not: call their `validate`
//! after reading one. A failed check gives an [`anyhow::Error`], which has only a text for
//! people. The requests in [`query`] and [`confirmed_location`] have some error types of
//! their own.
//!
//! In JSON, the variants of all enums are written in lowercase with underscores, for
//! example `body_materials`.
//!
//! ```
//! use edd_domain::{BodyObservation, SystemAddress, SystemObservation, validate_body_tree};
//!
//! let system: SystemObservation = serde_json::from_str(
//!     r#"{
//!         "system_address": "18446744073709551615",
//!         "name": "Synthetic",
//!         "position_ly": {"x": 3.0, "y": 0.0, "z": 4.0},
//!         "bodies": [
//!             {"game_body_id": 1, "name": "Synthetic A", "parents": [{"Null": 0}]},
//!             {"game_body_id": 2, "name": "Synthetic A 1", "parents": [{"Star": 1}, {"Null": 0}]}
//!         ],
//!         "provider": "synthetic"
//!     }"#,
//! )?;
//! assert_eq!(system.system_address, Some(SystemAddress::new(u64::MAX)));
//!
//! // The barycenter 0 has no record of its own, so it can't be found among the bodies.
//! let bodies: &[BodyObservation] = system.bodies.as_deref().unwrap_or_default();
//! let tree = validate_body_tree(bodies)?;
//! assert_eq!(tree.references.len(), 3);
//! assert_eq!(tree.unresolved_parents, 2);
//!
//! // Nobody said whether the planet is landable, which is not the same as "no".
//! assert_eq!(bodies[1].landable, None);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Feature
//!
//! `schemars` derives `JsonSchema` for the requests in [`query`]. The MCP server uses it
//! to tell its clients what they can ask, so the comments on those types are also
//! descriptions that a client reads.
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

/// A place in the galaxy, in light-years.
///
/// Sol is at 0, 0, 0. In JSON it is an object with the three fields. A value can hold
/// infinite or undefined coordinates until [`validate`](Self::validate) has looked at it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PositionLy {
	/// How far right of Sol, seen from above with the center of the galaxy at the top.
	/// Left is negative.
	pub x: f64,
	/// How far above Sol. Below is negative.
	pub y: f64,
	/// How far from Sol toward the center of the galaxy, which is at about 25,900.
	pub z: f64,
}
impl PositionLy {
	/// Returns the position if its coordinates are finite.
	///
	/// It does not check whether the place is inside the galaxy.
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
	/// The distance to another place in a straight line, in light-years.
	///
	/// The result is only meaningful if both positions are finite.
	#[must_use]
	pub fn distance_ly(self, other: Self) -> f64 {
		(self.x - other.x)
			.hypot(self.y - other.y)
			.hypot(self.z - other.z)
	}
}

/// One body, such as a star or planet, as one source reported it.
///
/// A source is a public service such as Spansh or EDSM. An `Option` that is `None` means
/// that the fact is not known, and never that the answer is no or zero. Mostly the source
/// did not say. Some facts are left out because their meaning is not certain, and their
/// fields say so.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BodyObservation {
	/// The number that the source itself gave the body, in decimal.
	///
	/// It means nothing outside of that source.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub provider_id: Option<String>,
	/// The number of the body within its system.
	///
	/// Without it, [`validate_body_tree`] refuses the body.
	pub game_body_id: Option<GameBodyId>,
	/// The game's 64-bit ID of the body, which is unique in the galaxy.
	///
	/// It combines the address of the system with the body's number. In spite of its type
	/// it is not the address of a system.
	pub body_address: Option<SystemAddress>,
	/// The name as the source writes it, usually with the name of the system before it.
	pub name: String,
	/// The kind of body as the source calls it, for example `Star` or `Planet`.
	pub body_type: Option<String>,
	/// The class of the body in the words of the source, for example `Rocky body`.
	///
	/// Sources and the game's journal write some classes differently.
	pub sub_type: Option<String>,
	/// Whether a ship can land on the body.
	pub landable: Option<bool>,
	/// How far the body is from the star where ships arrive.
	///
	/// It is missing for data from Spansh, because the unit there is not certain.
	pub arrival_distance_ls: Option<ArrivalDistanceLs>,
	/// The surface temperature that the source gives.
	pub surface_temperature_k: Option<TemperatureK>,
	/// The bodies that this one orbits, the nearest first.
	///
	/// Each entry has one pair: the kind of the parent, for example `Planet`, `Star` or
	/// `Null`, and its number in the system. `Null` is a barycenter, the common center of
	/// bodies that orbit each other. `None` means that the source gave no list, and an
	/// empty list that the body orbits nothing. The list is what the source said:
	/// [`validate_body_tree`] checks it.
	pub parents: Option<Vec<BTreeMap<String, u64>>>,
	/// How much of each raw material the surface has, by the material's name in
	/// lowercase.
	///
	/// The names are those of the source. They can include some that [`RAW_MATERIALS`]
	/// does not have.
	///
	/// `None` means that the source did not say. An empty map is an answer: the source
	/// listed no material.
	pub material_percent: Option<BTreeMap<String, MaterialPercent>>,
	/// When the source says that the body was last updated, in the source's own notation.
	pub observed_at: Option<String>,
}

/// One system with its bodies, as one source reported it.
///
/// The crate `edd-sources` makes it from the records of a source. As in
/// [`BodyObservation`], `None` means that the fact is not known.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemObservation {
	/// The game's address of the system.
	///
	/// If it is missing, the system can only be told apart by
	/// [`provider_id`](Self::provider_id). A name is not enough, because systems can
	/// share one.
	pub system_address: Option<SystemAddress>,
	/// The number that the source itself gave the system, in decimal.
	///
	/// It means nothing outside of that source.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub provider_id: Option<String>,
	/// The name of the system as the source writes it.
	pub name: String,
	/// Where the system is.
	pub position_ly: Option<PositionLy>,
	/// The bodies that the source lists.
	///
	/// `None` means that the source gave no list. An empty list is an answer: the source
	/// listed no body. Even a long list can lack bodies that nobody has reported.
	pub bodies: Option<Vec<BodyObservation>>,
	/// When the source says that the record was made, in the source's own notation.
	///
	/// It is missing for data from EDSM, because the meaning of the time there is not
	/// certain.
	pub observed_at: Option<String>,
	/// The source: `spansh` or `edsm` for records made by `edd-sources`.
	pub provider: String,
}

/// A system in an extract: the systems of a source that are near one place.
///
/// An extract is a directory of files that the crate `edd-importer` writes before the
/// import into the catalog. It has one of these on each line of its `systems.jsonl`.
#[derive(Debug, Serialize, Deserialize)]
pub struct RegionalSystem {
	/// The distance to the center of the extract, in light-years.
	pub distance_ly: f64,
	/// The system as the source reported it.
	pub system: SystemObservation,
}
