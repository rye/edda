//! The tables that have one row for the commander: its policy, profile, roles, authority
//! and progress.
//!
//! Each function reads one of them, compares it with what it has to agree with, and adds
//! the row to the snapshot's metadata digest. So the order in which they are called is
//! part of the backup format.
use super::{absorb, receipts::Totals, row_value};
use crate::{
	ApiAuthority, CommanderProfile, CommanderRoles, GenerationPolicy, RebindLimits,
	archive::{OfflineArchive, read_file},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::Sha256;
use sqlx::PgConnection;

/// How far the journal of the commander has come.
pub(super) struct Progress {
	/// What was received and indexed. As there is no gap, the number of records is also
	/// the number of the last one.
	pub totals: Totals,
	/// The prefix hash of the last record, as the row has it.
	pub prefix_sha256: Value,
}

fn number(row: &Value, column: &str) -> Result<u64> {
	row[column]
		.as_u64()
		.context("commander counter is not a bounded unsigned integer")
}

/// Compares the policy as the other functions of the crate see it with its row.
pub(super) async fn read_policy(
	db: &mut PgConnection,
	metadata: &mut Sha256,
) -> Result<GenerationPolicy> {
	let row = row_value(db, "generation_policy").await?;
	let report: Value = sqlx::query_scalar("SELECT edda_commander.generation_policy()")
		.fetch_one(&mut *db)
		.await?;
	let policy: GenerationPolicy = serde_json::from_value(report.clone())?;
	policy.validate()?;
	for column in [
		"version",
		"revision",
		"configured",
		"resident_limit",
		"metadata_limit",
	] {
		ensure!(
			row[column] == report[column],
			"commander generation policy report differs from metadata"
		);
	}
	let hash: String = sqlx::query_scalar(
		"SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(\
		(pg_catalog.to_jsonb(p)-'singleton'-'updated_at')::pg_catalog.text,\
		'UTF8')),'hex') FROM edda_commander.generation_policy p WHERE singleton",
	)
	.fetch_one(db)
	.await?;
	ensure!(
		policy.sha256 == hash,
		"commander generation policy hash differs"
	);
	absorb(metadata, &row)?;
	Ok(policy)
}

/// The table has the whole profile as JSON, and most of its fields as columns too. Both
/// must be equal.
pub(super) async fn read_profile(
	db: &mut PgConnection,
	metadata: &mut Sha256,
) -> Result<CommanderProfile> {
	let row = row_value(db, "profile").await?;
	let profile: CommanderProfile = serde_json::from_value(row["configuration"].clone())?;
	profile.validate()?;
	ensure!(
		row["id"] == profile.profile_id.to_string()
			&& row["commander_id"] == profile.commander_id.as_str()
			&& row["collector_id"] == profile.collector_id.as_str()
			&& row["stream_id"] == profile.stream_id
			&& number(&row, "max_history_records")? == u64::from(profile.max_history_records)
			&& number(&row, "max_raw_bytes")? == profile.max_raw_bytes
			&& number(&row, "max_archive_bytes")? == profile.max_archive_bytes
			&& number(&row, "max_artifacts")? == u64::from(profile.max_artifacts)
			&& row["checkpoint_bounds"] == serde_json::to_value(&profile.checkpoint)?
			&& number(&row, "max_checkpoint_bytes")? == u64::from(profile.checkpoint.max_bytes),
		"commander profile columns/configuration differ"
	);
	absorb(metadata, &row)?;
	Ok(profile)
}

pub(super) async fn read_roles(
	db: &mut PgConnection,
	profile: &CommanderProfile,
	metadata: &mut Sha256,
) -> Result<CommanderRoles> {
	let row = row_value(db, "role_binding").await?;
	let roles: CommanderRoles = serde_json::from_value(row["roles"].clone())?;
	roles.validate()?;
	ensure!(
		row["version"] == 1 && row["profile_id"] == profile.profile_id.to_string(),
		"commander role binding differs from profile"
	);
	absorb(metadata, &row)?;
	Ok(roles)
}

/// Compares the authority in the archive folder with that in the database.
pub(super) async fn read_authority(
	db: &mut PgConnection,
	archive: &OfflineArchive,
	profile: &CommanderProfile,
	metadata: &mut Sha256,
) -> Result<ApiAuthority> {
	let file = read_file(&archive.root.join(".commander-authority"), 4096)?;
	let authority: ApiAuthority = serde_json::from_slice(&file)?;
	let row = row_value(db, "api_authority").await?;
	ensure!(
		authority.version == 1
			&& authority.profile_id == profile.profile_id
			&& row["authority_id"] == authority.authority_id.to_string()
			&& row["profile_id"] == authority.profile_id.to_string()
			&& row["generation_id"] == authority.generation_id.to_string()
			&& row["filesystem"] == serde_json::to_value(&authority.filesystem)?,
		"commander SQL/marker authority differs"
	);
	absorb(metadata, &row)?;
	Ok(authority)
}

/// Refuses a journal that is not received without a gap, and one that exceeds the limits
/// of the profile or the audit.
pub(super) async fn read_progress(
	db: &mut PgConnection,
	profile: &CommanderProfile,
	authority: &ApiAuthority,
	limits: &RebindLimits,
	metadata: &mut Sha256,
) -> Result<Progress> {
	let row = row_value(db, "progress").await?;
	ensure!(
		row["profile_id"] == profile.profile_id.to_string()
			&& row["active_generation"] == authority.generation_id.to_string()
			&& row["bootstrap_complete"] == true,
		"commander backup requires complete prepared authority"
	);
	let totals = Totals {
		records: number(&row, "indexed_records")?,
		raw_bytes: number(&row, "indexed_raw_bytes")?,
		artifacts: number(&row, "artifacts")?,
		archive_bytes: number(&row, "artifact_bytes")?,
	};
	let through = number(&row, "receipt_through")?;
	ensure!(
		totals.records <= u64::from(limits.max_records)
			&& totals.artifacts <= u64::from(limits.max_files)
			&& totals.archive_bytes <= limits.max_archive_bytes
			&& totals.records <= u64::from(profile.max_history_records)
			&& totals.raw_bytes <= profile.max_raw_bytes
			&& totals.artifacts <= u64::from(profile.max_artifacts)
			&& totals.archive_bytes <= profile.max_archive_bytes
			&& through == totals.records
			&& number(&row, "received_through")? == through
			&& number(&row, "highest_sequence")? == through,
		"commander backup requires bounded, caught-up contiguous receipt/hash history"
	);
	absorb(metadata, &row)?;
	Ok(Progress {
		totals,
		prefix_sha256: row["prefix_sha256"].clone(),
	})
}
