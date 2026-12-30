//! Eddington's own model of the galaxy, and how the data of other programs becomes part
//! of it.
//!
//! Players' programs report what the game shows them. *EDDN* is a network that passes
//! such reports on as they happen, one message at a time. *Spansh* is a website that
//! collects them and publishes dumps: large files with a record for each system. Both
//! write JSON, but with other names, units and spellings, and the messages of EDDN come
//! in many forms.
//!
//! This crate turns both into one type, [`SystemReport`](report::SystemReport): what one
//! message or record says about one system. It doesn't download, store or merge anything.
//!
//! # From a source to a store
//!
//! 1. Give a message to [`eddn::read`], or a record of a dump to [`spansh::read`]. The
//!    result uses this crate's units and names, whatever the source.
//! 2. Look at what a message is about. Some messages have nothing for this model. Others
//!    are about a station and give at most the name of its system, so the caller has to
//!    find the system: [`eddn::Message`] shows how.
//! 3. Give a code to each value that this model doesn't know yet, with
//!    [`SystemReport::visit_codes`](report::SystemReport::visit_codes).
//! 4. Merge the report into what is already known. [`report`] says which facts belong
//!    together and which ones win.
//!
//! `edd-galaxy-store` does steps 2 to 4 for the database schema `galaxy`.
//!
//! ```
//! use edd_galaxy_model::{
//!     report::{BodyKind, BodyName},
//!     spansh,
//!     vocabulary::{BODY_CLASS, Code},
//! };
//!
//! let record = br#"{
//!     "id64": 2557351138058,
//!     "name": "Col 359 Sector IL-V c3-9",
//!     "coords": {"x": -251.25, "y": 130.75, "z": 294.6875},
//!     "date": "2026-01-02T03:04:05Z",
//!     "bodies": [{
//!         "id64": 2557351138058,
//!         "bodyId": 0,
//!         "name": "Col 359 Sector IL-V c3-9",
//!         "type": "Star",
//!         "subType": "K (Yellow-Orange) Star",
//!         "mainStar": true,
//!         "solarMasses": 0.7,
//!         "distanceToArrival": 0,
//!         "albedo": 0.3
//!     }]
//! }"#;
//! let report = spansh::read(record)?;
//! assert_eq!(report.address.get(), 2_557_351_138_058);
//! assert_eq!(report.position, Some([-251.25, 130.75, 294.6875]));
//! // This record doesn't say how many bodies the system has.
//! assert_eq!(report.body_count, None);
//!
//! let star = &report.bodies[&0];
//! assert_eq!(star.kind, Some(BodyKind::Star));
//! // The star has the name of the system, and nothing follows it.
//! assert_eq!(star.name, Some(BodyName::Designation("".into())));
//! let scan = star.scan.as_ref().expect("Spansh gives facts of the body");
//! assert!(scan.complete);
//! let class = scan.class.as_ref().and_then(Code::known).expect("a known class");
//! assert_eq!(BODY_CLASS.name_of(class), Some("K"));
//!
//! // The model has no place for this, but it isn't lost.
//! assert_eq!(&*report.unmapped[0].path, "albedo");
//! # Ok::<_, anyhow::Error>(())
//! ```
//!
//! # Modules
//!
//! Start with [`report`], which has the facts and says what they mean. Most of its values
//! that are words, such as economies, are codes of a [`vocabulary`]. [`address`] and
//! [`names`] show what the number of a system tells: where it is, and mostly its name.
//!
//! # Terms
//!
//! - A system's *address* is the number that the game gives it. Spansh calls it `id64`.
//! - A *body* is a star, planet, moon or barycenter. A *barycenter* is the point that two
//!   or more bodies orbit together. Rings and belts are not bodies here, although the
//!   game numbers them together with the bodies.
//! - A body's *ID* is its number within the system.
//! - The *arrival star* is the one at which ships arrive when they jump to the system.
//! - The *journal* is the log file that the game writes on a player's computer. Many EDDN
//!   messages are an entry of it, called an *event*.
//! - A *carrier* is a large ship on which others can dock and that can move to other
//!   systems. A player or a squadron of players owns it.
pub mod address;
pub mod catalog;
pub mod eddn;
pub mod names;
pub mod report;
mod source;
pub mod spansh;
pub mod survey;
pub mod units;
pub mod vocabulary;
