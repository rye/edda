//! Private commander reduction and bounded replay metadata. Raw content stays
//! in the immutable filesystem archive; no public-catalog promotion occurs here.
pub use edd_commander_state::{
	CORRECTED_PARSER_VERSION, Checkpoint, CheckpointBounds, Commander, Disposition,
	EXPANDED_PARSER_VERSION, Journal, LEGACY_PARSER_VERSION, Location,
	MATERIAL_NEUTRAL_PARSER_VERSION, MATERIAL_SPEND_PARSER_VERSION, MaterialCategory,
	MaterialEventKind, MaterialEvidence, Materials, Progress, REDUCER_VERSION, Reading,
	ReconciliationStatus, Situation, require_supported_versions,
};
pub use edd_journal_archive::{ArtifactKind, StoredRecord};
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
pub use edd_pg_session::ensure_idle_connection as ensure_idle_rebind_connection;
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

pub use edd_commander_state::{
	analyzed_organics, body_scans, commander_profile, community_goals, construction, crime_debts,
	engineers, event_support, faction_reputation, missions, owned_ships, powerplay, ranks,
	route_journal, technology_brokers, trades, unsold_data, vouchers,
};
