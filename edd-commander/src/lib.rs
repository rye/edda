//! Private commander reduction and bounded replay metadata. Raw content stays
//! in the immutable filesystem archive; no public-catalog promotion occurs here.
pub use edd_commander_state::{
	CORRECTED_PARSER_VERSION, CheckpointBounds, EXPANDED_PARSER_VERSION, Location,
	MATERIAL_NEUTRAL_PARSER_VERSION, MATERIAL_SPEND_PARSER_VERSION, PARSER_VERSION, Projection,
	REDUCER_VERSION, decode_checkpoint, encode_checkpoint, require_supported_versions,
};
pub use edd_journal_archive::StoredRecord;
mod archive;
mod authority_history;
mod backup;
pub use backup::{BackupMigration, BackupSnapshot, verify_backup_archive};
mod generation;
mod generation_abort;
mod generation_lifecycle;
mod identity;
pub use archive::{bootstrap_archive, replay_generation, replay_generation_with};
pub use generation::activate_runtime_generation;
pub use generation::{RuntimeContext, read_runtime_context, save_runtime_projection};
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
mod repository;
pub use edd_pg_session::ensure_idle_connection as ensure_idle_rebind_connection;
pub use generation::{
	GenerationCheckpoint, activate_generation, new_generation, read_generation, save_projection,
};
pub use online::{
	ApiAuthority, ArchiveIdentity, OnlineArchive, PROCESSED_READ_CONTRACT, ProcessedReadFence,
	ProcessedReadPage, ReceiptStage, TickOutput, attach_writer_session, lookup_receipts,
	prepare_api, receipt_status,
};
pub use online::{
	PROCESSED_READ_WORK_CONTRACT, ProcessedReadBudget, ProcessedReadLimit, ProcessedReadUsage,
};
pub use profile::{CommanderProfile, CommanderRoles};
pub use rebind::{
	RebindLimits, RebindOutcome, RebindStage, perform_physical_rebind,
	perform_physical_rebind_with_hook,
};
pub use repository::{
	ArtifactDescriptor, RecordMetadata, advance_receipt, configure_profile, index_artifact,
	migrate, raw_page, read_profile, record_metadata,
};

pub use edd_commander_state::{InventoryReconciliation, MaterialDifference, ReconciliationStatus};

pub use edd_commander_state::{
	body_scans, community_goals, event_support, missions, owned_ships, powerplay, ranks,
	route_journal, unsold_data,
};
