//! Keeps an index of a commander's journal in PostgreSQL, and what Eddington concludes
//! from it.
//!
//! The Eddington server stores the journal lines that a collector sends in files, the
//! *archive*. The crate [`edd_journal_archive`] explains these files, and which crate
//! handles a line at which time. This crate adds a database to them: it knows which
//! record is in which file, how far the journal has arrived without a gap, and the state
//! of the commander after each step. It never copies the lines themselves into the
//! database.
//!
//! This is optional, and most installations do not need it. For a commander without it, the
//! server has only the archive. In both cases the server reads the whole archive at each
//! start, because the state in the database is only a part of all that it knows. That part
//! goes on where it stopped. The index is useful to check that nothing in the archive is
//! missing or damaged, for example before a backup.
//!
//! # Terms
//!
//! - *Record*: a journal line with its number in the stream, as
//!   [`edd_journal_protocol::JournalRecord`] defines it. The numbers begin at 1 and have
//!   no gaps.
//! - *Artifact*: a file of the archive. It holds one or more records.
//! - *Profile*: whose journal this is, and how large it may become. See
//!   [`CommanderProfile`].
//! - *Checkpoint*: a part of the commander's state after a certain record: the location,
//!   the materials, and what they know about bodies. See
//!   [`Checkpoint`](edd_commander_state::Checkpoint). To go on with this part, only the
//!   records after it are needed.
//! - *Parser* and *reducer*: the code that understands a journal line, and the code that
//!   changes the state accordingly. Both have a version number.
//! - *Generation*, in full *parser generation*: a checkpoint that moves through the journal
//!   with one version of the parser and the reducer. See [`GenerationState`].
//!   A new version needs a new generation, which starts from record 1 while the old one
//!   stays in use. At most one generation of a commander is *active*: the one that the
//!   server shows and continues.
//! - *Authority*: a small record with a random ID that is in the database, in the archive
//!   folder and in the settings of the server. The server writes only if all three are
//!   equal, so it can't use a database with the wrong archive. See [`ApiAuthority`].
//! - *Rebind*: giving a restored copy an authority of its own, so that nobody confuses it
//!   with the original. See [`perform_physical_rebind_with_hook`].
//! - *Receipt*: in names such as [`receipt_status`], that a record has arrived and is
//!   stored. It is not the message with which the server confirms records, the
//!   [`BatchReceipt`](edd_journal_protocol::BatchReceipt).
//! - *Operator*: a database user who may change everything here: a superuser, or a member
//!   of the role that owns the database. The server is not one. The role
//!   [`CommanderRoles::owner`] is something else, and owns only the tables.
//!
//! # How far the journal has come
//!
//! Three numbers matter. Each is the number of a record: every record from 1 up to it has
//! come this far. 0 means that none has.
//!
//! - *Received*: the records that are in the archive and the index.
//! - *Hashed*: the received records that a chain of digests covers. Each link of this
//!   chain, a *prefix hash*, is a digest of a record and the link before it. So one hash
//!   stands for a whole run.
//! - *Processed*: the hashed records that are part of the active checkpoint.
//!
//! A record that arrives after a gap is stored, but counts for none of them until the gap
//! is filled. [`receipt_status`] returns all three. The names are not the same
//! everywhere:
//!
//! | | [`ReceiptStatus`] | Others |
//! |---|---|---|
//! | Received | `receipt_through` | [`RuntimeContext::received_through`], [`BatchReceipt::received_through`] |
//! | Hashed | `hashed_through` | [`ReceiptProgress::received_through`] |
//! | Processed | `processed_through` | [`BatchReceipt::processed_through`] |
//!
//! [`BatchReceipt::received_through`]: edd_journal_protocol::BatchReceipt::received_through
//! [`BatchReceipt::processed_through`]: edd_journal_protocol::BatchReceipt::processed_through
//!
//! # Setting up a commander
//!
//! The operator does this once for each commander, while the server is stopped, with the
//! commands `eddington catalog runtime commander`. The crate `edd-runtime` has them.
//!
//! The archive folder must exist already, with its lock file and the name of the stream.
//! Only the server creates it. So let the collector send its first records while this
//! commander has no index yet. The database needs a name that begins with `edda` or `edd`
//! and then `_` or `-`. It does not need the tables of the material catalog.
//!
//! 1. [`migrate`] creates the tables, and [`configure_profile`] stores the profile.
//!    `edd-runtime` calls both together, and also creates the database roles and stores
//!    their names. The maintenance below needs these.
//! 2. [`bootstrap_archive`] indexes the files that the archive has already.
//! 3. [`new_generation`] begins a generation, and [`replay_generation`] moves it through
//!    the archive to the end. The first commander in a database has to begin with parser
//!    version 1,
//!    [`LEGACY_PARSER_VERSION`](edd_commander_state::LEGACY_PARSER_VERSION). The change to
//!    a newer parser, described below, can follow right after step 5.
//! 4. [`activate_runtime_generation`] makes it the active one.
//! 5. [`prepare_api`] creates the authority. From now on the server needs it to add
//!    records.
//!
//! # Receiving records
//!
//! The server uses one database connection for writing, and an [`OnlineArchive`]:
//!
//! 1. [`OnlineArchive::open`] locks the archive and checks the authority.
//! 2. [`OnlineArchive::recover`] finishes or undoes what a crash interrupted.
//! 3. [`lookup_receipts`] tells which records of a request are known already.
//! 4. [`OnlineArchive::append`] stores the new ones. When it returns, they are safe in
//!    the archive and in the index, and the server can confirm them to the collector.
//!    [`receipt_status`] has the two numbers for the answer.
//! 5. [`OnlineArchive::tick`] moves the active checkpoint forward by up to 256 records.
//!    Call it until it has nothing more to process.
//!
//! After an error in step 4, confirm none of these records and continue with step 2.
//! Until then they may exist only on the gaming PC. After an error in step 5, just try it
//! again.
//!
//! These steps, and those of the setup, use [`index_artifact`], [`advance_receipt`],
//! [`raw_page`], [`save_checkpoint`], [`save_runtime_checkpoint`] and
//! [`attach_writer_session`]. Normally you do not call them yourself.
//!
//! # Maintenance
//!
//! These operations are for the operator. The server must be stopped.
//!
//! - *Free space*: [`setup_generation_lifecycle`] once, then [`plan_generation_reclaim`]
//!   and [`reclaim_generation_checkpoints`] delete the checkpoints of retired
//!   generations.
//! - *Give up a generation that was not finished*: [`setup_generation_abort`] once, then
//!   [`plan_generation_abort`] and [`abort_building_generations`].
//! - *Change to a newer parser*: [`setup_parser_upgrade`] once for each new parser, then
//!   a new generation as above, then [`plan_parser_upgrade`] and
//!   [`perform_parser_upgrade`]. Install the new program before all this. It still
//!   supports the older parsers, so the server can run with the old generation between two
//!   steps. If it does, call [`replay_generation`] again before the plan, because the new
//!   generation must have processed everything.
//! - *Have several commanders in one database*: [`setup_several_commanders`] once, then
//!   the setup above for each new one, and [`use_commander`] on every connection.
//! - *Back up*: [`verify_backup_archive`] checks that the archive and the database belong
//!   together. After a restore, [`perform_physical_rebind_with_hook`] gives the copy an
//!   authority of its own.
//!
//! The four setups build on each other. Run them in this order, as far as you need them:
//!
//! 1. [`setup_generation_lifecycle`]
//! 2. [`setup_generation_abort`]
//! 3. [`setup_parser_upgrade`]
//! 4. [`setup_several_commanders`]
//!
//! The operations with a plan work in two steps: a function returns the plan for a person
//! to look at, and the second does exactly that or refuses. If it is repeated with the same
//! plan, it finishes what was interrupted, or reports that everything is done.
//!
//! # Audited operations
//!
//! A function that takes [`RebindLimits`] compares the whole archive with the database
//! first, as [`verify_backup_archive`] describes, and refuses if anything does not fit.
//! It needs
//!
//! - a commander with an authority, as [`prepare_api`] creates it,
//! - a journal that was received without a gap and processed to its end,
//! - a database connection of an operator, on which no transaction is open,
//! - an archive that no program uses, and no other connection that writes for this
//!   commander.
//!
//! [`verify_backup_archive`] itself differs a little: there the caller locks the archive,
//! and may have a transaction open.
//!
//! # Results as JSON
//!
//! Several functions return a report as [`serde_json::Value`]. It is meant to be printed
//! for the operator. Numbers of records are often text in it, since they can be too large
//! for a JSON number.
//!
//! # Example
//!
//! The index describes a record by its place and its digests, without its content:
//!
//! ```
//! use edd_commander::record_metadata;
//! use edd_journal_archive::StoredRecord;
//! use edd_journal_protocol::{JournalRecord, event_id};
//!
//! let line = "{\"timestamp\":\"3311-02-03T04:05:06Z\",\"event\":\"Music\"}\r\n";
//! let record = JournalRecord {
//!     sequence: 1,
//!     file_id: "synthetic-file".into(),
//!     byte_offset: 0,
//!     raw_line: line.into(),
//!     event_id: event_id("synthetic-file", 0, line),
//! };
//! let stored = StoredRecord { record, received_at_unix: 1_770_091_446 };
//!
//! // It is the first record of its archive file.
//! let metadata = record_metadata(&stored, 0)?;
//! assert_eq!(metadata.sequence, "1");
//! assert_eq!(metadata.raw_bytes as usize, line.len());
//! # Ok::<(), anyhow::Error>(())
//! ```
mod archive;
mod authority_history;
mod backup;
mod commanders;
pub use backup::{BackupMigration, BackupSnapshot, verify_backup_archive};
pub use commanders::{
	EnrolledCommander, choose_commander, enrolled_commanders, ensure_enrollable,
	lock_commander_metadata, setup_several_commanders, several_commanders, use_commander,
};
mod generation;
mod generation_abort;
mod generation_lifecycle;
mod identity;
pub use archive::{bootstrap_archive, replay_generation, replay_generation_with};
pub use generation::activate_runtime_generation;
pub use generation::{RuntimeContext, read_runtime_context, save_runtime_checkpoint};
pub use generation_abort::{
	GenerationAbortCandidate, GenerationAbortCheckpoint, GenerationAbortPlan,
	abort_building_generations, plan_generation_abort, setup_generation_abort,
};
pub use generation_lifecycle::{
	GenerationFence, GenerationLifecycleStatus, GenerationPolicy, GenerationPolicyFence,
	GenerationPolicyRequest, GenerationReclaimCandidate, GenerationReclaimPlan, GenerationUsage,
	configure_generation_policy, generation_lifecycle_status, generation_policy, generation_usage,
	plan_generation_reclaim, reclaim_generation_checkpoints, setup_generation_lifecycle,
};
pub use identity::restore_marker;
mod online;
mod parser_upgrade;
pub use parser_upgrade::{
	ParserUpgradeOutcome, ParserUpgradePlan, ParserUpgradeStage, perform_parser_upgrade,
	perform_parser_upgrade_with_hook, plan_parser_upgrade, setup_parser_upgrade,
};
mod profile;
mod rebind;
mod receipt_status;
mod repository;
mod states;
pub use generation::{
	GenerationCheckpoint, activate_generation, new_generation, read_generation, save_checkpoint,
};
pub use online::{
	ApiAuthority, ArchiveIdentity, OnlineArchive, ReceiptIntent, ReceiptStage, TickOutput,
	attach_writer_session, lookup_receipts, prepare_api,
};
pub use profile::{CommanderProfile, CommanderRoles};
pub use rebind::{RebindLimits, RebindOutcome, RebindStage, perform_physical_rebind_with_hook};
pub use receipt_status::{ReceiptStatus, receipt_status};
pub use repository::{
	ArtifactDescriptor, IndexedArtifact, Locator, ReceiptProgress, RecordMetadata, advance_receipt,
	configure_profile, index_artifact, migrate, raw_page, read_profile, record_metadata,
};
pub use states::GenerationState;
