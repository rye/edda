//! What the server knows about a commander, worked out from their journal.
//!
//! Elite Dangerous writes what happens to a commander into *journal files*, one JSON
//! *event* per line. The server gets these lines as numbered records. This crate reads
//! the records in order and works out what they add up to: where the commander is, which
//! ships and missions they have, what they have not sold yet, and so on.
//!
//! It only computes. It opens no file, database or connection, and it never asks for the
//! current time. The caller brings the records, and stores or shows the results. In the
//! server that is mostly the crate `edd-ingest-api`.
//!
//! # Reading a journal
//!
//! 1. Create a [`Journal`].
//! 2. Give it the records one after the other with [`Journal::read`], from number 1 on.
//! 3. Look at [`Journal::commander`] at any time. The [`Commander`] has a method for each
//!    *part*, such as [`Commander::ranks`] or [`Commander::unsold_data`].
//!
//! `read` returns the event as JSON, and a [`Disposition`]: one word for logs that says
//! what the event did to the location and the materials.
//!
//! ```
//! use edd_commander_state::{Journal, MATERIAL_SPEND_PARSER_VERSION};
//! use edd_journal_archive::StoredRecord;
//! use serde_json::json;
//!
//! // The server takes its records from an archive. These are made up.
//! fn record(sequence: u64, line: &str) -> StoredRecord {
//!     serde_json::from_value(json!({
//!         "record": {
//!             "sequence": sequence,
//!             "file_id": "synthetic-file",
//!             "byte_offset": 0,
//!             "raw_line": line,
//!             "event_id": "synthetic-event",
//!         },
//!         "received_at_unix": 1_700_000_000,
//!     }))
//!     .unwrap()
//! }
//!
//! let mut journal = Journal::new(MATERIAL_SPEND_PARSER_VERSION);
//! let line = r#"{"timestamp":"3311-02-03T04:05:06Z","event":"Rank","Combat":3}"#;
//! journal.read(&record(1, line))?;
//!
//! let ranks = journal.commander().ranks();
//! let combat = ranks.ranks().next().unwrap();
//! assert_eq!((combat.kind.as_str(), combat.name), ("Combat", Some("Competent")));
//! assert!(!ranks.ranks_may_be_outdated());
//!
//! // A line that nobody can read is no error. It may have been a promotion, though.
//! let reading = journal.read(&record(2, "not JSON"))?;
//! assert_eq!(reading.event, None);
//! assert!(journal.commander().ranks().ranks_may_be_outdated());
//!
//! // Leaving out a record is an error, and changes nothing.
//! assert!(journal.read(&record(4, line)).is_err());
//! assert_eq!(journal.processed_through(), 2);
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! A `Journal` is only in memory. After a restart, read the whole journal again.
//!
//! Functions that can fail return an `anyhow::Error`. Its text is for a log: a caller
//! can't tell the reasons apart by a type.
//!
//! Most parts are also types that can be used alone, for example in a test. Start with
//! the `Default`, and give it every event with `apply`, in the order of the journal. Tell
//! it about each line that is not JSON with `unreadable_line`, because the methods
//! [below](crate#what-to-ask-before-trusting-a-part) need to know. [`construction`] and
//! [`route_journal`] have no such method, and [`construction`] needs the record beside the
//! event.
//!
//! # Records and their order
//!
//! A record is a [`StoredRecord`](edd_journal_archive::StoredRecord): one line of the
//! journal, its number, and the time when the server received it. The number is called
//! the *sequence*. It is 1 for the first line of a commander's journal, and goes on
//! without gaps from one file to the next.
//!
//! The sequence decides what comes first. "Later", "latest" and "since" mean a higher
//! sequence, unless the description says that a time is compared. The times that the game
//! writes can repeat, go backwards, or be missing.
//!
//! # Where a fact comes from
//!
//! Most facts name the record that they come from: an [`Evidence`] with its sequence and
//! the game's time, or a [`Source`] that has the kind of the event too. A fact is as old
//! as that record. For example, the game states the ranks when it starts, and the number
//! of credits is not updated between two starts.
//!
//! # What is missing
//!
//! The crate does not guess. `None` in a fact mostly means *not known*, and not zero or
//! "there is none". The field says so if it means something else.
//!
//! A part can miss a fact because it could not use a record. It counts these, mostly in a
//! type called `Omissions`:
//!
//! - An *unreadable line* is not JSON, or has no text in its field `event`. It may have
//!   been any event, so nearly every part counts it.
//! - An *invalid event* has a kind that the part reads, but lacks something that it
//!   needs. Some parts ignore such an event, and others use the rest of it. The field
//!   that counts them says which.
//!
//! # What to ask before trusting a part
//!
//! After a missed record, a fact may have changed. Most parts say whether that can be so.
//! The last column has what makes the answer good again. *Reset* means that the player
//! started a commander anew: see [When another commander
//! begins](crate#when-another-commander-begins).
//!
//! | Part | Ask | Settled by |
//! | --- | --- | --- |
//! | [`analyzed_organics`] | [`analyses_may_be_missing`](analyzed_organics::AnalyzedOrganics::analyses_may_be_missing) | reset |
//! | [`body_scans`]: the current system | [`position_may_be_outdated`](body_scans::BodyScans::position_may_be_outdated) | next arrival, reset |
//! | [`body_scans`]: its bodies | [`may_be_outdated`](body_scans::Survey::may_be_outdated) | `FSSAllBodiesFound`, reset |
//! | [`body_scans`]: its maps | [`mapped_may_be_outdated`](body_scans::Survey::mapped_may_be_outdated) | reset |
//! | [`body_scans`]: ever scanned | [`scans_truncated`](body_scans::BodyScans::scans_truncated), [`unscoped_scan_events`](body_scans::BodyScans::unscoped_scan_events). For unreadable lines, [`Progress::malformed_events`]. | nothing |
//! | [`body_scans`]: a trip | [`lost_records`](body_scans::Trip::lost_records), [`truncated`](body_scans::Trip::truncated), [`commander_reset`](body_scans::Trip::commander_reset) | nothing |
//! | [`commander_profile`]: the latest facts | [`name_may_be_outdated`](commander_profile::Profile::name_may_be_outdated), [`credits_may_be_outdated`](commander_profile::Profile::credits_may_be_outdated), [`statistics_may_be_outdated`](commander_profile::Profile::statistics_may_be_outdated) | next `LoadGame`; for the totals, next `Statistics` |
//! | [`commander_profile`]: game starts | [`may_miss_starts`](commander_profile::Profile::may_miss_starts) | reset |
//! | [`community_goals`] | [`may_be_outdated`](community_goals::CommunityGoals::may_be_outdated) | next `CommunityGoal` |
//! | [`construction`]: one site | [`invalid_report`](construction::Site::invalid_report), [`awaits_report`](construction::Site::awaits_report). For unreadable lines, [`Progress::malformed_events`]. | next report of the site |
//! | [`construction`]: all sites and old reports | [`invalid_reports`](construction::Construction::invalid_reports), [`truncated`](construction::Construction::truncated). For unreadable lines, the same. | nothing |
//! | [`crime_debts`] | [`standing`](crime_debts::Totals::standing), [`doubts`](crime_debts::Totals::doubts) | reset; a payment ends some doubts |
//! | [`engineers`] | [`may_be_outdated`](engineers::Engineers::may_be_outdated) | next `EngineerProgress` with the full list |
//! | [`faction_reputation`] | [`may_miss_reports`](faction_reputation::FactionReputation::may_miss_reports) | reset |
//! | [`Materials`] | [`is_complete`](Materials::is_complete) | next `Materials` |
//! | [`missions`] | [`may_be_outdated`](missions::Missions::may_be_outdated) | next `Missions` |
//! | [`owned_ships`] | [`ships_may_be_outdated`](owned_ships::OwnedShips::ships_may_be_outdated), [`modules_may_be_outdated`](owned_ships::OwnedShips::modules_may_be_outdated) | for the ships, mostly the next `StoredShips`, `Loadout` and arrival together; for the modules, next `StoredModules` |
//! | [`powerplay`] | [`pledge_may_be_outdated`](powerplay::Powerplay::pledge_may_be_outdated) and the same for rank, merits and time | next `Powerplay`, and some other events |
//! | [`ranks`] | [`ranks_may_be_outdated`](ranks::Ranks::ranks_may_be_outdated) and the same for progress and reputation | next `Rank`, `Progress` or `Reputation` |
//! | [`route_journal`] | [`truncated`](route_journal::RouteJournal::truncated). A missed signal does not show. | nothing |
//! | [`technology_brokers`] | [`reports_may_be_missing`](technology_brokers::TechnologyBrokers::reports_may_be_missing) | reset |
//! | [`trades`]: the ledger | [`doubts`](trades::Ledger::doubts), for the time range asked for | reset |
//! | [`trades`]: the cargo | [`doubts`](trades::CargoTotals::doubts) | `Cargo` that lists the whole hold or says that it is empty, loss of the ship, reset |
//! | [`unsold_data`]: something listed may be gone | [`may_overstate`](unsold_data::UnsoldData::may_overstate) | loss of the ship, reset |
//! | [`unsold_data`]: something may be missing | [`omissions`](unsold_data::UnsoldData::omissions) | reset |
//! | [`vouchers`] | [`doubts`](vouchers::Totals::doubts) | reset; for bounties, also loss of the ship |
//!
//! After a reset, the parts that wait for a statement of the game ask for one again. For
//! example, the ranks may be outdated until the next `Rank`.
//!
//! [`Situation::location`] has no such method. `position_may_be_outdated` of
//! [`body_scans`] is about the same arrivals, but two cases do not show there. After an
//! arrival without a usable position, the location is still the old one, and the record has
//! [`Disposition::InvalidLocation`]. After a reset, it is that of the commander before.
//!
//! All this is about the records that were read. The crate can't know that the server has
//! received later ones, or waits for one that is missing in the middle. The caller finds
//! out by comparing [`Journal::processed_through`] with what it has received. If there is
//! more, any fact may be outdated. Some methods of [`crime_debts`], [`trades`] and
//! [`vouchers`] have a parameter `pending` to be told so, because an empty list does not
//! mean "nothing" then.
//!
//! # When another commander begins
//!
//! A journal can go on with another commander, or with the same one from the beginning.
//! The game then writes the event `ClearSavedGame` or `NewCommander`. The documentation
//! calls that a *commander reset*. Most parts forget everything at it, also what they
//! counted as missing. These don't:
//!
//! - [`Situation`] keeps everything, although it is about the commander before. The
//!   counts of the materials are marked as [incomplete](Materials::is_complete) until the
//!   next `Materials`, and the location is old until the next arrival.
//! - [`route_journal`] and [`construction`] keep what they have.
//! - [`body_scans`] still knows every body that was [ever
//!   scanned](body_scans::BodyScans::scanned), and the trips from before. It starts anew
//!   with the surveys.
//! - [`Progress`] goes on counting.
//!
//! A caller that must react to a reset finds the kind of the event in [`Reading::event`].
//!
//! The events `Commander` and `LoadGame` name the commander. When the name differs from
//! the last one by more than its upper and lower case, [`commander_profile`],
//! [`crime_debts`], [`engineers`], [`faction_reputation`], [`trades`] and [`vouchers`]
//! forget what they know, too. The other parts do not look at the name, and would mix the
//! two commanders. So give each commander a journal of their own.
//!
//! # Limits
//!
//! Most parts keep only so much, so that a journal can't fill the memory. The numbers are
//! in a constant, such as [`unsold_data::LIMITS`], and what happens beyond them is
//! described there. Some parts can be created with other limits, for example for a test.
//!
//! # Types with the same name
//!
//! Several modules have their own `Limits`, `Omissions`, `Totals`, `Doubt` or
//! `DeathRule`. These are different types with different rules, so write them with the
//! name of the module.
//!
//! # Parser versions
//!
//! A *parser version* is a number for the rules by which events change the [`Situation`],
//! above all the materials. Choose the newest, [`MATERIAL_SPEND_PARSER_VERSION`], for
//! something new. It understands the most events. The older ones, from
//! [`LEGACY_PARSER_VERSION`] on, stay as they are, so that a journal gives the same result
//! as before. All other parts work the same with every version.
//!
//! There is one exception to that choice. If `edd-commander` keeps the state in a database,
//! the first commander there has to begin with [`LEGACY_PARSER_VERSION`], and can change to
//! the newest version right after that.
//!
//! # Checkpoints
//!
//! A [`Checkpoint`] holds the [`Progress`] and the [`Situation`], and nothing else of the
//! commander. The situation has the location, the materials, and what the crates
//! `edd-body-context` and `edd-exploration` remember about bodies. A checkpoint can be
//! saved as bytes and loaded, so these need not be worked out from the first record again.
//! The crate `edd-commander` keeps one in the database. A [`Journal`] can't start from a
//! checkpoint, because the other parts, such as the ranks and the ships, are not in it.
//!
//! # What this crate does not do
//!
//! It reads only the journal, and not the other files that the game writes, such as
//! `Cargo.json`. It does not look anything up in the public galaxy data. And it does not
//! decide who may see a result. The server does that, and whoever may see one of its
//! commanders there can see all.

/// The first [parser version](crate#parser-versions).
///
/// It counts materials from the events `Materials`, `MaterialCollected`,
/// `MaterialDiscarded` and `MaterialTrade`. It can take over a malformed time as it is,
/// and it ignores a malformed category in `Materials` instead of doubting the old counts.
pub const LEGACY_PARSER_VERSION: u32 = 1;
/// Like version 1, but careful with malformed input.
///
/// A time that is not a valid RFC 3339 time becomes unknown. A malformed category in
/// `Materials` marks the counts of that category as incomplete.
pub const CORRECTED_PARSER_VERSION: u32 = 2;
/// Like version 2, and also counts what engineering, synthesis and missions change.
///
/// It reads `EngineerCraft`, `Synthesis` and the materials in `MissionCompleted`. It also
/// knows many more kinds of events that leave the materials alone, so fewer events make
/// the counts incomplete.
pub const EXPANDED_PARSER_VERSION: u32 = 3;
/// Like version 3, and knows more kinds of events that leave the materials alone.
pub const MATERIAL_NEUTRAL_PARSER_VERSION: u32 = 4;
/// Like version 4, and also counts materials given to engineers, research and technology
/// brokers. This is the newest version.
///
/// It reads `EngineerContribution`, `ScientificResearch` and `TechnologyBroker`. It also
/// knows that `CrimeBountyPayoff` leaves the materials alone, and `BuyMicroResources` if
/// everything bought is for use on foot.
pub const MATERIAL_SPEND_PARSER_VERSION: u32 = 5;
/// The version of how a [`Checkpoint`] is worked out, apart from the parser version.
/// There is only this one.
///
/// It is not in the bytes of a checkpoint. Whoever saves one keeps this number beside it,
/// and checks both with [`require_supported_versions`] before using it.
pub const REDUCER_VERSION: u32 = 1;
/// Checks that this program can read a journal with these versions.
///
/// `parser` is one of the [parser versions](crate#parser-versions), and `reducer` is
/// [`REDUCER_VERSION`]. Call it before you create a [`Journal`] or [`Checkpoint`] with a
/// version from outside. They don't check it.
///
/// # Errors
///
/// Returns an error if one of the two is not supported.
pub fn require_supported_versions(parser: u32, reducer: u32) -> anyhow::Result<()> {
	anyhow::ensure!(
		matches!(
			parser,
			LEGACY_PARSER_VERSION
				| CORRECTED_PARSER_VERSION
				| EXPANDED_PARSER_VERSION
				| MATERIAL_NEUTRAL_PARSER_VERSION
				| MATERIAL_SPEND_PARSER_VERSION
		) && reducer == REDUCER_VERSION,
		"unsupported commander parser/reducer version; explicit compatible rebuild required"
	);
	Ok(())
}
pub mod analyzed_organics;
pub mod body_scans;
mod checkpoint;
mod commander;
pub mod commander_profile;
pub mod community_goals;
pub mod construction;
pub mod crime_debts;
mod disposition;
pub mod engineers;
mod event;
pub mod event_support;
pub mod faction_reputation;
mod fields;
mod journal;
mod location;
mod materials;
pub mod missions;
pub mod owned_ships;
pub mod powerplay;
mod progress;
pub mod ranks;
mod reputation;
pub mod route_journal;
mod situation;
mod source;
pub mod technology_brokers;
pub mod trades;
pub mod unsold_data;
mod vehicle;
pub mod vouchers;
pub use checkpoint::{Checkpoint, CheckpointBounds};
pub use commander::Commander;
pub use disposition::Disposition;
pub use journal::{Journal, Reading};
pub use location::Location;
pub use materials::{
	MaterialCategory, MaterialDifference, MaterialEventKind, MaterialEvidence,
	MaterialReconciliation, Materials, ReconciliationStatus,
};
pub use progress::Progress;
pub use situation::Situation;
pub use source::{Evidence, Source};
pub use vehicle::Vehicle;
