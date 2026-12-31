//! Read-only, operator-owned consistency audit for an already locked raw archive.
use crate::{
	ApiAuthority, CommanderProfile, CommanderRoles, GenerationPolicy, GenerationState,
	RebindLimits,
	archive::{OfflineArchive, read_file},
	repository::sha,
	states::PayloadState,
};
use anyhow::{Context, Result, ensure};
use edd_commander_state::Checkpoint;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{
	fs::{self, File},
	path::Path,
	time::{Duration, Instant},
};
mod inventory;
mod mode;
mod receipts;
mod transition;
pub(crate) use mode::AuditMode;
const MIGRATIONS: [(i32, &str); 11] = [
	(
		23,
		include_str!("../../migrations/0023_commander_metadata.sql"),
	),
	(
		24,
		include_str!("../../migrations/0024_commander_service_profile.sql"),
	),
	(
		27,
		include_str!("../../migrations/0027_commander_receipt_authority.sql"),
	),
	(
		28,
		include_str!("../../migrations/0028_quarantined_commander_rebind.sql"),
	),
	(
		30,
		include_str!("../../migrations/0030_commander_checkpoint_lifecycle.sql"),
	),
	(
		31,
		include_str!("../../migrations/0031_commander_abandoned_builds.sql"),
	),
	(
		32,
		include_str!("../../migrations/0032_commander_parser_upgrade.sql"),
	),
	(
		35,
		include_str!("../../migrations/0035_commander_expanded_parser.sql"),
	),
	(
		55,
		include_str!("../../migrations/0055_commander_material_neutral_parser.sql"),
	),
	(
		86,
		include_str!("../../migrations/0086_commander_material_spend_parser.sql"),
	),
	(
		90,
		include_str!("../../migrations/0090_several_commanders.sql"),
	),
];
fn valid_migrations(migrations: &[BackupMigration]) -> bool {
	(3..=MIGRATIONS.len()).contains(&migrations.len())
		&& migrations
			.iter()
			.zip(&MIGRATIONS[..migrations.len()])
			.all(|(m, (v, s))| m.version == *v && m.sha256 == sha(s))
}

/// A step by which the tables of this crate were created or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupMigration {
	/// The number of the step, as in the name of its SQL file.
	pub version: i32,
	/// The SHA-256 of its SQL text, in lowercase hexadecimal.
	pub sha256: String,
}
/// What an archive and its database contained when [`verify_backup_archive`] compared
/// them.
///
/// A backup stores it. After a restore, the same comparison must give an equal snapshot.
/// It has digests and counts, but no journal lines.
///
/// The options are `None` if the setup that they depend on was not done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupSnapshot {
	/// The version of this format. It depends on which setups were done: 1 for none, 2
	/// for [`setup_generation_lifecycle`](crate::setup_generation_lifecycle), 3 with
	/// [`setup_generation_abort`](crate::setup_generation_abort), and 4 with
	/// [`setup_parser_upgrade`](crate::setup_parser_upgrade). After
	/// [`setup_several_commanders`](crate::setup_several_commanders) it stays 4.
	pub version: u32,
	/// The authority of the archive and the database.
	pub authority: ApiAuthority,
	/// The profile of the commander.
	pub profile: CommanderProfile,
	/// The names of the commander's database roles.
	pub roles: CommanderRoles,
	/// The steps by which the tables were created, in the order of their numbers.
	pub migrations: Vec<BackupMigration>,
	/// How many records there are.
	pub indexed_records: u64,
	/// The size of all journal lines together, in bytes.
	pub raw_bytes: u64,
	/// How many archive files hold them.
	pub artifacts: u64,
	/// The size of these files together, in bytes.
	pub archive_bytes: u64,
	/// The last received record, as a decimal number. A snapshot is only made if
	/// everything is received without a gap and processed, so it equals
	/// `indexed_records`.
	pub receipt_through: String,
	/// The highest record in the index, as a decimal number. It equals `receipt_through`.
	pub highest_sequence: String,
	/// The last record in the chain of prefix hashes, as a decimal number. It equals
	/// `receipt_through`.
	pub hashed_through: String,
	/// The [prefix hash](crate::Locator::prefix_sha256) of that record, or 64 zeros if
	/// there is none.
	pub prefix_sha256: String,
	/// How many generations there are, of every state.
	pub generation_count: u32,
	/// The policy for generations. It depends on
	/// [`setup_generation_lifecycle`](crate::setup_generation_lifecycle), like the next
	/// two.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub generation_policy: Option<GenerationPolicy>,
	/// As
	/// [`GenerationUsage::resident_generations`](crate::GenerationUsage::resident_generations).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub resident_generation_count: Option<u32>,
	/// As
	/// [`GenerationUsage::pruned_checkpoints`](crate::GenerationUsage::pruned_checkpoints).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub pruned_checkpoint_count: Option<u32>,
	/// As
	/// [`GenerationUsage::aborted_generations`](crate::GenerationUsage::aborted_generations).
	/// It depends on [`setup_generation_abort`](crate::setup_generation_abort).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub aborted_generation_count: Option<u32>,
	/// How many rebinds and parser upgrades the database has on record. It depends on
	/// [`setup_parser_upgrade`](crate::setup_parser_upgrade).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub authority_transition_count: Option<u32>,
	/// A digest of these records, in lowercase hexadecimal.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub authority_transitions_sha256: Option<String>,
	/// A digest of the index and the settings in the database, in lowercase hexadecimal.
	pub metadata_sha256: String,
	/// A digest of which ranges of records were received, in lowercase hexadecimal.
	pub extent_sha256: String,
	/// A digest of all generations and their checkpoints, in lowercase hexadecimal.
	pub generations_sha256: String,
}
fn digest(text: &str) -> bool {
	text.len() == 64
		&& text
			.bytes()
			.all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
impl BackupSnapshot {
	/// Checks that the parts of the snapshot fit together. It does not look at the
	/// archive or the database.
	///
	/// # Errors
	///
	/// Returns an error if a part is invalid or contradicts another.
	pub fn validate(&self) -> Result<()> {
		self.profile.validate()?;
		self.roles.validate()?;
		let lifecycle = self.migrations.iter().any(|m| m.version == 30);
		let aborts = self.migrations.iter().any(|m| m.version == 31);
		let upgrades = self.migrations.iter().any(|m| m.version == 32);
		let generations_valid = match (
			&self.generation_policy,
			self.resident_generation_count,
			self.pruned_checkpoint_count,
			self.aborted_generation_count,
		) {
			(None, None, None, None) => {
				self.version == 1 && !lifecycle && (1..=4).contains(&self.generation_count)
			}
			(Some(policy), Some(resident), Some(pruned), aborted) => {
				policy.validate()?;
				((self.version == 2 && !aborts && aborted.is_none())
					|| (matches!(self.version, 3 | 4) && aborts && aborted.is_some()))
					&& lifecycle
					&& (1..=policy.metadata_limit).contains(&self.generation_count)
					&& (1..=policy.resident_limit).contains(&resident)
					&& pruned <= 127
					&& aborted.unwrap_or(0) <= 127
					&& resident
						.checked_add(pruned)
						.and_then(|n| n.checked_add(aborted.unwrap_or(0)))
						== Some(self.generation_count)
			}
			_ => false,
		};
		ensure!(
			generations_valid
				&& match (
					&self.authority_transition_count,
					&self.authority_transitions_sha256
				) {
					(None, None) => !upgrades && self.version != 4,
					(Some(n), Some(hash)) =>
						upgrades && self.version == 4 && *n < self.generation_count && digest(hash),
					_ => false,
				}
				&& self.authority.version == 1
				&& !self.authority.authority_id.is_nil()
				&& self.authority.profile_id == self.profile.profile_id
				&& !self.authority.generation_id.is_nil()
				&& self.authority.filesystem.root_device == self.authority.filesystem.lock_device
				&& self.authority.filesystem.root_inode > 0
				&& self.authority.filesystem.lock_inode > 0
				&& valid_migrations(&self.migrations)
				&& self.indexed_records <= u64::from(self.profile.max_history_records)
				&& self.raw_bytes <= self.profile.max_raw_bytes
				&& self.artifacts <= u64::from(self.profile.max_artifacts)
				&& self.archive_bytes <= self.profile.max_archive_bytes
				&& self.receipt_through == self.indexed_records.to_string()
				&& (self.indexed_records == 0) == (self.raw_bytes == 0)
				&& (self.artifacts == 0) == (self.archive_bytes == 0)
				&& (self.indexed_records == 0) == (self.artifacts == 0)
				&& self.raw_bytes >= self.indexed_records
				&& self.archive_bytes >= self.raw_bytes
				&& self.indexed_records <= self.artifacts * 256
				&& self.raw_bytes <= self.indexed_records * 1_048_576
				&& self.archive_bytes <= self.artifacts * 8_388_608
				&& (self.indexed_records > 0 || self.prefix_sha256 == "0".repeat(64))
				&& self.receipt_through == self.highest_sequence
				&& self.receipt_through == self.hashed_through
				&& [
					&self.prefix_sha256,
					&self.metadata_sha256,
					&self.extent_sha256,
					&self.generations_sha256
				]
				.iter()
				.all(|s| digest(s)),
			"invalid bounded commander backup snapshot"
		);
		Ok(())
	}
}
pub(crate) fn budget(start: Instant, seconds: u32) -> Result<()> {
	ensure!(
		start.elapsed() < Duration::from_secs(u64::from(seconds)),
		"commander archive audit time budget exhausted"
	);
	Ok(())
}
fn private_entry(path: &Path, directory: bool, max_bytes: u64) -> Result<fs::Metadata> {
	let m = fs::symlink_metadata(path)?;
	ensure!(
		if directory {
			m.file_type().is_dir()
		} else {
			m.file_type().is_file() && m.len() <= max_bytes
		},
		"unexpected or oversized commander archive entry"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::{MetadataExt, PermissionsExt};
		ensure!(
			m.permissions().mode().trailing_zeros() >= 6 && (directory || m.nlink() == 1),
			"commander backup requires private non-linked input"
		);
	}
	Ok(m)
}
fn number(value: &Value, key: &str) -> Result<u64> {
	value[key]
		.as_u64()
		.context("commander counter is not a bounded unsigned integer")
}
async fn row_value(db: &mut PgConnection, table: &str) -> Result<Value> {
	// `table` is selected only by this module's fixed call sites.
	Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t WHERE singleton"
	)))
	.fetch_one(db)
	.await?)
}
fn absorb(hash: &mut Sha256, value: &Value) -> Result<()> {
	hash.update(sha(serde_json::to_vec(value)?).as_bytes());
	Ok(())
}

/// Compares the archive in `path` with the database, for a backup or before a larger
/// change.
///
/// It reads every archive file, and checks each record, each checkpoint and all settings.
/// It changes nothing. A backup calls it before and after copying, to see that nothing
/// changed meanwhile.
///
/// `held_lock` is the open file `store.lock` of the archive, which the caller has locked.
/// With `expected_restore_marker`, the archive must be a restored copy whose file
/// `.restore-incomplete` has this content. Without it, there must be no such file. The
/// connection may be in a transaction that `SQLx` began.
///
/// # Errors
///
/// Returns an error if
///
/// - `limits` are invalid, or the archive exceeds them,
/// - something in the archive and the database does not fit together, or there is an
///   unexpected file,
/// - a record is missing or not processed, or a batch, a rebind or a parser upgrade is
///   not finished,
/// - another connection writes for this commander, or the database user is not an
///   operator.
///
/// Most of these give the same message, which does not say what is wrong. The details
/// could contain private data. First check that the server is stopped, that `limits` are
/// large enough, and that [`receipt_status`](crate::receipt_status) shows no gap and
/// nothing unfinished.
pub async fn verify_backup_archive(
	db: &mut PgConnection,
	path: &Path,
	held_lock: &File,
	limits: &RebindLimits,
	expected_restore_marker: Option<&[u8]>,
) -> Result<BackupSnapshot> {
	let mode = match expected_restore_marker {
		Some(marker) => AuditMode::Quarantined { marker },
		None => AuditMode::Current,
	};
	verify_archive(db, path, held_lock, limits, mode).await
}
/// [`verify_backup_archive`] for the rebind and parser upgrade protocols, which
/// can also inspect their own unfinished work.
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
pub(crate) async fn verify_archive(
	db: &mut PgConnection,
	path: &Path,
	held_lock: &File,
	limits: &RebindLimits,
	mode: AuditMode<'_>,
) -> Result<BackupSnapshot> {
	mode.validate()?;
	limits
		.validate()
		.context("invalid finite commander backup limits")?;
	edd_pg_session::ensure_typed_or_idle_connection(db)
		.await
		.context("commander audit requires an idle connection or SQLx-owned transaction")?;
	let started = Instant::now();
	private_entry(path, true, 0)?;
	let root = fs::canonicalize(path)?;
	// Re-locking the same open file description is idempotent. A separately
	// opened descriptor cannot bypass another process's exclusive lock.
	held_lock
		.try_lock()
		.context("commander backup raw lock is not exclusively held")?;
	crate::ArchiveIdentity::read(&root, held_lock)?;
	let archive = OfflineArchive {
		root,
		lock: held_lock.try_clone()?,
	};
	budget(started, limits.max_seconds)?;
	let mut tx = db.begin().await?;
	let prior = sqlx::query(
		"SELECT pg_catalog.current_setting('search_path') AS path,\
		pg_catalog.current_setting('statement_timeout') AS statement,\
		pg_catalog.current_setting('lock_timeout') AS lock,\
		pg_catalog.current_setting('TimeZone') AS zone,\
		pg_catalog.current_setting('bytea_output') AS bytea,\
		pg_catalog.current_setting('extra_float_digits') AS digits",
	)
	.fetch_one(&mut *tx)
	.await?;
	let result = async {
		sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL TimeZone='UTC'")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL bytea_output='hex'")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL extra_float_digits=3")
			.execute(&mut *tx)
			.await?;
		let remaining = Duration::from_secs(u64::from(limits.max_seconds))
			.saturating_sub(started.elapsed())
			.as_millis();
		ensure!(
			remaining > 0,
			"commander backup deadline exceeded before SQL audit"
		);
		sqlx::query(
			"SELECT pg_catalog.set_config('statement_timeout',$1,true),\
			pg_catalog.set_config('lock_timeout',$2,true)",
		)
		.bind(format!("{}ms", remaining.min(5000)))
		.bind(format!("{}ms", remaining.min(2000)))
		.execute(&mut *tx)
		.await?;
		let operator: bool = sqlx::query_scalar(
			"SELECT pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,\
			'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r \
			WHERE r.rolname IN(current_user,session_user)",
		)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			operator,
			"commander backup requires current and session operator authority"
		);
		crate::lock_commander_metadata(&mut tx).await?;
		ensure!(
			!crate::commanders::writer_lock_held(&mut tx, true).await?,
			"commander backup refuses another online writer session"
		);
		audit(&mut tx, &archive, held_lock, limits, started, mode).await
	}
	.await;
	if let Ok(snapshot) = result {
		sqlx::query(
			"SELECT pg_catalog.set_config('search_path',$1,true),\
			pg_catalog.set_config('statement_timeout',$2,true),\
			pg_catalog.set_config('lock_timeout',$3,true),pg_catalog.set_config('TimeZone',\
			$4,true),pg_catalog.set_config('bytea_output',$5,true),\
			pg_catalog.set_config('extra_float_digits',$6,true)",
		)
		.bind(prior.get::<String, _>("path"))
		.bind(prior.get::<String, _>("statement"))
		.bind(prior.get::<String, _>("lock"))
		.bind(prior.get::<String, _>("zone"))
		.bind(prior.get::<String, _>("bytea"))
		.bind(prior.get::<String, _>("digits"))
		.execute(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok(snapshot)
	} else {
		tx.rollback().await?;
		// Deserializers and SQL diagnostics may embed the offending private
		// value. Never propagate those chains to operator CLI diagnostics.
		Err(anyhow::anyhow!(
			"commander archive consistency audit failed; input retained"
		))
	}
}

#[expect(
	clippy::too_many_lines,
	reason = "The ordered backup audit reconciles SQL metadata with immutable archive evidence in one snapshot"
)]
async fn audit(
	db: &mut PgConnection,
	archive: &OfflineArchive,
	held_lock: &File,
	limits: &RebindLimits,
	started: Instant,
	mode: AuditMode<'_>,
) -> Result<BackupSnapshot> {
	let RebindLimits {
		max_files,
		max_records,
		max_archive_bytes,
		max_seconds,
	} = *limits;
	let mut metadata = Sha256::new();
	metadata.update(crate::identity::BACKUP_DOMAIN);
	let migrations: Vec<BackupMigration> = sqlx::query(
		"SELECT version,sha256 FROM edda_commander.schema_migration \
		ORDER BY version LIMIT $1",
	)
	.bind(i64::try_from(MIGRATIONS.len() + 1)?)
	.fetch_all(&mut *db)
	.await?
	.into_iter()
	.map(|r| BackupMigration {
		version: r.get("version"),
		sha256: r.get("sha256"),
	})
	.collect();
	ensure!(
		valid_migrations(&migrations),
		"unsupported commander backup migration inventory/checksum"
	);
	let lifecycle = migrations.iter().any(|m| m.version == 30);
	let aborts = migrations.iter().any(|m| m.version == 31);
	let upgrades = migrations.iter().any(|m| m.version == 32);
	ensure!(
		crate::several_commanders(&mut *db).await? == migrations.iter().any(|m| m.version == 90),
		"several-commanders schema/migration inventory differs"
	);
	let policy_present: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.generation_policy') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		policy_present == lifecycle,
		"commander lifecycle schema/migration inventory differs"
	);
	let generation_policy = if lifecycle {
		let row = row_value(db, "generation_policy").await?;
		let report: Value = sqlx::query_scalar("SELECT edda_commander.generation_policy()")
			.fetch_one(&mut *db)
			.await?;
		let policy: GenerationPolicy = serde_json::from_value(report.clone())?;
		policy.validate()?;
		for key in [
			"version",
			"revision",
			"configured",
			"resident_limit",
			"metadata_limit",
		] {
			ensure!(
				row[key] == report[key],
				"commander generation policy report differs from metadata"
			);
		}
		let hash: String = sqlx::query_scalar(
			"SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(\
			(pg_catalog.to_jsonb(p)-'singleton'-'updated_at')::pg_catalog.text,\
			'UTF8')),'hex') FROM edda_commander.generation_policy p WHERE singleton",
		)
		.fetch_one(&mut *db)
		.await?;
		ensure!(
			policy.sha256 == hash,
			"commander generation policy hash differs"
		);
		absorb(&mut metadata, &row)?;
		Some(policy)
	} else {
		None
	};
	let p = row_value(db, "profile").await?;
	let profile: CommanderProfile = serde_json::from_value(p["configuration"].clone())?;
	profile.validate()?;
	ensure!(
		p["id"] == profile.profile_id.to_string()
			&& p["commander_id"] == profile.commander_id.as_str()
			&& p["collector_id"] == profile.collector_id.as_str()
			&& p["stream_id"] == profile.stream_id
			&& number(&p, "max_history_records")? == u64::from(profile.max_history_records)
			&& number(&p, "max_raw_bytes")? == profile.max_raw_bytes
			&& number(&p, "max_archive_bytes")? == profile.max_archive_bytes
			&& number(&p, "max_artifacts")? == u64::from(profile.max_artifacts)
			&& p["checkpoint_bounds"] == serde_json::to_value(&profile.checkpoint)?
			&& number(&p, "max_checkpoint_bytes")? == u64::from(profile.checkpoint.max_bytes),
		"commander profile columns/configuration differ"
	);
	let roles_row = row_value(db, "role_binding").await?;
	let roles: CommanderRoles = serde_json::from_value(roles_row["roles"].clone())?;
	roles.validate()?;
	ensure!(
		roles_row["version"] == 1 && roles_row["profile_id"] == profile.profile_id.to_string(),
		"commander role binding differs from profile"
	);
	let authority: ApiAuthority = serde_json::from_slice(&read_file(
		&archive.root.join(".commander-authority"),
		4096,
	)?)?;
	let a = row_value(db, "api_authority").await?;
	ensure!(
		authority.version == 1
			&& authority.profile_id == profile.profile_id
			&& a["authority_id"] == authority.authority_id.to_string()
			&& a["profile_id"] == authority.profile_id.to_string()
			&& a["generation_id"] == authority.generation_id.to_string()
			&& a["filesystem"] == serde_json::to_value(&authority.filesystem)?,
		"commander SQL/marker authority differs"
	);
	let marker = archive.root.join(".restore-incomplete");
	if let Some(expected) = mode.restore_marker() {
		ensure!(
			!expected.is_empty() && expected.len() <= 4096 && read_file(&marker, 4096)? == expected,
			"restore quarantine marker differs"
		);
	} else {
		ensure!(
			edd_files::entry_absent(&marker)?,
			"commander source is quarantined"
		);
		authority.verify_archive(&archive.root, held_lock)?;
	}
	let enrollment: Value =
		serde_json::from_slice(&read_file(&archive.root.join("enrollment.json"), 16384)?)?;
	ensure!(
		enrollment.as_object().is_some_and(|v| v.len() == 2)
			&& enrollment["collector_id"] == profile.collector_id.as_str()
			&& enrollment["stream_id"] == profile.stream_id,
		"commander archive enrollment differs"
	);
	let pending: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_commander.pending_receipt)")
			.fetch_one(&mut *db)
			.await?;
	ensure!(!pending, "commander backup refuses pending receipts");
	let progress = row_value(db, "progress").await?;
	ensure!(
		progress["profile_id"] == profile.profile_id.to_string()
			&& progress["active_generation"] == authority.generation_id.to_string()
			&& progress["bootstrap_complete"] == true,
		"commander backup requires complete prepared authority"
	);
	let indexed = number(&progress, "indexed_records")?;
	let raw_bytes = number(&progress, "indexed_raw_bytes")?;
	let artifacts = number(&progress, "artifacts")?;
	let archive_bytes = number(&progress, "artifact_bytes")?;
	let through = number(&progress, "receipt_through")?;
	ensure!(
		indexed <= u64::from(max_records)
			&& artifacts <= u64::from(max_files)
			&& archive_bytes <= max_archive_bytes
			&& indexed <= u64::from(profile.max_history_records)
			&& raw_bytes <= profile.max_raw_bytes
			&& artifacts <= u64::from(profile.max_artifacts)
			&& archive_bytes <= profile.max_archive_bytes
			&& through == indexed
			&& number(&progress, "received_through")? == through
			&& number(&progress, "highest_sequence")? == through,
		"commander backup requires bounded, caught-up contiguous receipt/hash history"
	);
	for value in [&p, &roles_row, &a, &progress] {
		absorb(&mut metadata, value)?;
	}
	let rebind_table: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.physical_rebind') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		rebind_table == migrations.iter().any(|migration| migration.version == 28),
		"commander rebind table/migration inventory differs"
	);
	transition::check_intent_file(
		&archive.root.join(".commander-rebind-intent"),
		mode.rebind_intent(),
		rebind_table,
	)?;
	let mut permitted_tip: Option<ApiAuthority> = None;
	if rebind_table {
		let rebind: Option<Value> = sqlx::query_scalar(
			"SELECT pg_catalog.to_jsonb(r) \
			FROM edda_commander.physical_rebind r WHERE singleton",
		)
		.fetch_optional(&mut *db)
		.await?;
		if let Some(row) = &rebind {
			permitted_tip = transition::unfinished(row, mode.rebind_intent(), &authority)?;
			// With parser upgrades installed, the authority history proves this.
			if permitted_tip.is_none() && !upgrades {
				let next: ApiAuthority = serde_json::from_value(row["intent"]["next"].clone())?;
				ensure!(
					next == authority,
					"completed rebind authority differs from current marker"
				);
			}
		}
		absorb(&mut metadata, &rebind.unwrap_or(Value::Null))?;
	}
	let upgrade_table: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.parser_upgrade') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		upgrade_table == upgrades,
		"parser upgrade schema/migration inventory differs"
	);
	transition::check_intent_file(
		&archive.root.join(".commander-upgrade-intent"),
		mode.upgrade_intent(),
		upgrades,
	)?;
	if let Some(expected) = mode.upgrade_intent() {
		let expected: Value = serde_json::from_slice(expected)?;
		let valid: bool = sqlx::query_scalar("SELECT edda_commander.valid_upgrade_intent($1)")
			.bind(&expected)
			.fetch_one(&mut *db)
			.await?;
		ensure!(valid, "invalid frozen parser upgrade audit intent");
	}
	if upgrades {
		let upgrade: Option<Value> = sqlx::query_scalar(
			"SELECT pg_catalog.to_jsonb(u) \
			FROM edda_commander.parser_upgrade u WHERE singleton",
		)
		.fetch_optional(&mut *db)
		.await?;
		if let Some(row) = &upgrade
			&& let Some(previous) = transition::unfinished(row, mode.upgrade_intent(), &authority)?
		{
			permitted_tip = Some(previous);
		}
		absorb(&mut metadata, &upgrade.unwrap_or(Value::Null))?;
	}
	let authority_history = if upgrades {
		Some(
			crate::authority_history::audit(
				db,
				&authority,
				generation_policy
					.as_ref()
					.context("parser upgrade requires lifecycle policy")?,
				permitted_tip.as_ref(),
				started,
				max_seconds,
			)
			.await?,
		)
	} else {
		None
	};
	if let Some((count, hash)) = &authority_history {
		absorb(
			&mut metadata,
			&json!({"authority_transition_count":count,"authority_transitions_sha256":hash}),
		)?;
	}
	inventory::check_files(&archive.root, artifacts, limits, started, mode)?;
	let totals = receipts::Totals {
		records: indexed,
		raw_bytes,
		artifacts,
		archive_bytes,
	};
	receipts::reconcile_artifacts(db, archive, &mut metadata, &totals, limits, started).await?;
	let prefix = receipts::check_prefix(db, &mut metadata, indexed, started, max_seconds).await?;
	ensure!(
		progress["prefix_sha256"] == prefix,
		"commander progress differs from exact raw prefix"
	);
	let extents = sqlx::query(
		"SELECT first_sequence::pg_catalog.text AS first,last_sequence::pg_catalog.text \
		AS last FROM edda_commander.receipt_extent \
		ORDER BY first_sequence LIMIT 2",
	)
	.fetch_all(&mut *db)
	.await?;
	ensure!(
		if through == 0 {
			extents.is_empty()
		} else {
			extents.len() == 1
				&& extents[0].get::<String, _>("first") == "1"
				&& extents[0].get::<String, _>("last") == through.to_string()
		},
		"commander exact receipt extents differ"
	);
	let extent_sha256 = sha(serde_json::to_vec(&if through == 0 {
		json!([])
	} else {
		json!([["1", through.to_string()]])
	})?);
	let (
		generation_count,
		resident_generation_count,
		pruned_checkpoint_count,
		aborted_generation_count,
		generations_sha256,
	) = generations(
		db,
		&profile,
		&authority,
		through,
		&prefix,
		started,
		max_seconds,
		generation_policy.as_ref(),
		aborts,
		upgrades,
	)
	.await?;
	let snapshot = BackupSnapshot {
		version: if upgrades {
			4
		} else if aborts {
			3
		} else if lifecycle {
			2
		} else {
			1
		},
		authority,
		profile,
		roles,
		migrations,
		indexed_records: indexed,
		raw_bytes,
		artifacts,
		archive_bytes,
		receipt_through: through.to_string(),
		highest_sequence: through.to_string(),
		hashed_through: through.to_string(),
		prefix_sha256: prefix,
		generation_count,
		generation_policy,
		resident_generation_count: lifecycle.then_some(resident_generation_count),
		pruned_checkpoint_count: lifecycle.then_some(pruned_checkpoint_count),
		aborted_generation_count: aborts.then_some(aborted_generation_count),
		authority_transition_count: authority_history.as_ref().map(|(n, _)| *n),
		authority_transitions_sha256: authority_history.map(|(_, hash)| hash),
		metadata_sha256: format!("{:x}", metadata.finalize()),
		extent_sha256,
		generations_sha256,
	};
	budget(started, max_seconds)?;
	snapshot.validate()?;
	Ok(snapshot)
}

#[expect(
	clippy::too_many_arguments,
	clippy::too_many_lines,
	reason = "The ordered backup audit reconciles SQL metadata with immutable archive evidence in one snapshot"
)]
async fn generations(
	db: &mut PgConnection,
	profile: &CommanderProfile,
	authority: &ApiAuthority,
	through: u64,
	prefix: &str,
	started: Instant,
	max_seconds: u32,
	policy: Option<&GenerationPolicy>,
	aborts: bool,
	upgrades: bool,
) -> Result<(u32, u32, u32, u32, String)> {
	// Only these fixed internal expressions vary with the compiled schema.
	let payload = if policy.is_some() {
		"c.payload_state"
	} else {
		"CASE WHEN c.generation_id IS NOT NULL THEN 'resident'::pg_catalog.text END"
	};
	let metadata_limit = policy.map_or(4, |p| p.metadata_limit);
	let resident_limit = policy.map_or(4, |p| p.resident_limit);
	let declared_length = if policy.is_some() {
		"c.state_bytes_length"
	} else {
		"pg_catalog.octet_length(c.state_bytes)"
	};
	// Validate cardinality and byte lengths before fetching any state payload or
	// serializing a checkpoint row. Empty building generations reserve a slot.
	let states = if aborts {
		"'active','building','retired','aborted'"
	} else {
		"'active','building','retired'"
	};
	let payloads = if aborts {
		"'resident','pruned','aborted'"
	} else {
		"'resident','pruned'"
	};
	let empty_states = if aborts {
		"'building','aborted'"
	} else {
		"'building'"
	};
	let summary = sqlx::query(sqlx::AssertSqlSafe(format!(
		"SELECT pg_catalog.count(*) AS total,pg_catalog.count(*) FILTER(WHERE g.state \
		IN('active','building') OR ({payload})='resident') AS resident,\
		pg_catalog.count(*) FILTER(WHERE ({payload})='pruned') AS pruned,\
		pg_catalog.count(*) FILTER(WHERE g.state='aborted') AS aborted,\
		pg_catalog.count(*) FILTER(WHERE c.state_bytes IS NOT NULL) AS blobs,\
		pg_catalog.count(*) FILTER(WHERE g.state NOT IN({states}) OR (c.generation_id IS \
		NULL AND g.state NOT IN({empty_states})) OR (c.generation_id IS NOT NULL AND \
		(({payload}) IS NULL OR ({payload}) NOT IN({payloads}) OR ({declared_length}) IS \
		NULL OR ({declared_length}) NOT BETWEEN 2 AND $1 OR (({payload})='resident' AND \
		(g.state='aborted' OR c.state_bytes IS NULL OR \
		pg_catalog.octet_length(c.state_bytes) IS DISTINCT FROM ({declared_length}))) OR \
		(({payload})='pruned' AND (g.state<>'retired' OR c.state_bytes IS NOT NULL)) OR \
		(({payload})='aborted' AND (g.state<>'aborted' OR c.state_bytes IS NOT NULL)) OR \
		(g.state='aborted' AND ({payload})<>'aborted')))) AS invalid \
		FROM edda_commander.generation g \
		LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id"
	)))
	.bind(i32::try_from(profile.checkpoint.max_bytes)?)
	.fetch_one(&mut *db)
	.await?;
	let total = u32::try_from(summary.get::<i64, _>("total"))?;
	let resident = u32::try_from(summary.get::<i64, _>("resident"))?;
	let pruned = u32::try_from(summary.get::<i64, _>("pruned"))?;
	let aborted = u32::try_from(summary.get::<i64, _>("aborted"))?;
	ensure!(
		(1..=metadata_limit).contains(&total)
			&& (1..=resident_limit).contains(&resident)
			&& resident
				.checked_add(pruned)
				.and_then(|n| n.checked_add(aborted))
				== Some(total)
			&& (aborts || aborted == 0)
			&& summary.get::<i64, _>("blobs") <= 4
			&& summary.get::<i64, _>("invalid") == 0,
		"commander generation/payload inventory exceeds bounded policy"
	);
	let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
		"SELECT g.id::pg_catalog.text,g.parser_version,g.reducer_version,g.state,\
		pg_catalog.to_jsonb(g) AS generation,c.generation_id IS NOT NULL \
		AS checkpoint_present,({payload}) AS payload_state,c.state_sha256,\
		c.processed_through::pg_catalog.text,c.prefix_sha256,c.confirmed_position,\
		c.observed_at,c.received_at_unix::pg_catalog.text,CASE WHEN c.generation_id IS \
		NOT NULL \
		AND (c.state_bytes IS NULL OR pg_catalog.octet_length(c.state_bytes)<=$1) THEN \
		pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(pg_catalog.to_jsonb(c)::pg_catalog.text,\
		'UTF8')),'hex') END AS checkpoint_hash \
		FROM edda_commander.generation g \
		LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id \
		ORDER BY g.id LIMIT 129"
	)))
	.bind(i32::try_from(profile.checkpoint.max_bytes)?)
	.fetch_all(&mut *db)
	.await?;
	ensure!(
		rows.len() == total as usize && rows.len() <= metadata_limit as usize,
		"commander generation history differs from bounded inventory"
	);
	let mut hash = Sha256::new();
	hash.update(if aborts {
		crate::identity::GENERATIONS_V3_DOMAIN
	} else if policy.is_some() {
		crate::identity::GENERATIONS_V2_DOMAIN
	} else {
		crate::identity::GENERATIONS_V1_DOMAIN
	});
	let mut active = 0u32;
	let mut checkpoints = 0u32;
	let mut payloads = 0u32;
	for row in &rows {
		budget(started, max_seconds)?;
		absorb(&mut hash, &row.get::<Value, _>("generation"))?;
		let state: GenerationState = row.try_get("state")?;
		if state == GenerationState::Aborted {
			let referenced: bool = sqlx::query_scalar(
				"SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind r WHERE \
				r.intent->'previous'->>'generation_id'=$1 OR \
				r.intent->'next'->>'generation_id'=$1) \
				OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE \
				active_generation=$1::pg_catalog.uuid) \
				OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE \
				generation_id=$1::pg_catalog.uuid)",
			)
			.bind(row.get::<String, _>("id"))
			.fetch_one(&mut *db)
			.await?;
			ensure!(
				aborts && !referenced,
				"aborted generation is unsupported or protected"
			);
		}
		if !row.get::<bool, _>("checkpoint_present") {
			ensure!(
				state == GenerationState::Building || (aborts && state == GenerationState::Aborted),
				"commander generation lacks a checkpoint"
			);
			continue;
		}
		let n: u64 = row.get::<String, _>("processed_through").parse()?;
		let state_hash: String = row.get("state_sha256");
		ensure!(
			n <= through && digest(&state_hash),
			"invalid generation checkpoint prefix/hash"
		);
		let expected = if n == 0 {
			"0".repeat(64)
		} else {
			sqlx::query_scalar(
				"SELECT prefix_sha256 FROM edda_commander.raw_index \
				WHERE source_sequence=$1::pg_catalog.text::pg_catalog.numeric",
			)
			.bind(n.to_string())
			.fetch_one(&mut *db)
			.await?
		};
		ensure!(
			row.get::<String, _>("prefix_sha256") == expected,
			"generation raw prefix differs"
		);
		let checkpoint_hash: String = row.get("checkpoint_hash");
		ensure!(
			digest(&checkpoint_hash),
			"invalid bounded checkpoint metadata hash"
		);
		hash.update(checkpoint_hash.as_bytes());
		checkpoints += 1;
		let position: Option<Vec<f64>> = row.get("confirmed_position");
		let observed: Option<String> = row.get("observed_at");
		let received: Option<String> = row.get("received_at_unix");
		ensure!(
			position
				.as_ref()
				.is_none_or(|p| p.len() == 3 && p.iter().all(|v| v.is_finite() && v.abs() <= 1e9))
				&& observed
					.as_ref()
					.is_none_or(|s| s.len() <= 64 && !s.chars().any(char::is_control))
				&& received
					.as_ref()
					.is_none_or(|s| s.parse::<u64>().is_ok_and(|n| s == &n.to_string()))
				&& position.is_some() == received.is_some()
				&& (position.is_some() || observed.is_none()),
			"invalid generation checkpoint typed metadata"
		);
		let payload: PayloadState = row.try_get("payload_state")?;
		if payload == PayloadState::Aborted {
			ensure!(
				aborts && state == GenerationState::Aborted,
				"aborted checkpoint differs from terminal generation"
			);
			continue;
		}
		if payload == PayloadState::Pruned {
			ensure!(
				policy.is_some() && state == GenerationState::Retired,
				"only retired derived payloads may be pruned"
			);
			let referenced: bool = sqlx::query_scalar(if upgrades {
				"SELECT \
				edda_commander.generation_operational_reference($1::pg_catalog.text::pg_catalog.uuid)"
			} else {
				"SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind r WHERE \
				r.intent->'previous'->>'generation_id'=$1 OR \
				r.intent->'next'->>'generation_id'=$1)"
			})
			.bind(row.get::<String, _>("id"))
			.fetch_one(&mut *db)
			.await?;
			ensure!(
				!referenced,
				"physical rebind proof references a pruned checkpoint"
			);
			continue;
		}
		payloads += 1;
		ensure!(payloads <= 4, "too many resident checkpoint payloads");
		let id: String = row.get("id");
		let bytes: Option<Vec<u8>> = sqlx::query_scalar(
			"SELECT CASE WHEN pg_catalog.octet_length(state_bytes) BETWEEN 2 AND $2 THEN \
			state_bytes END FROM edda_commander.checkpoint \
			WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid",
		)
		.bind(&id)
		.bind(i32::try_from(profile.checkpoint.max_bytes)?)
		.fetch_one(&mut *db)
		.await?;
		let checkpoint = Checkpoint::decode(
			&bytes.context("resident checkpoint exceeds finite byte limit")?,
			&state_hash,
			&profile.checkpoint,
		)?;
		ensure!(
			checkpoint.processed_through() == n
				&& checkpoint.parser_version()
					== u32::try_from(row.get::<i32, _>("parser_version"))?,
			"commander checkpoint/parser prefix differs"
		);
		let location = checkpoint.situation().location();
		ensure!(
			position == location.map(|l| l.star_pos_ly.to_vec())
				&& observed == location.and_then(|l| l.observed_at.clone())
				&& received == location.map(|l| l.received_at_unix.to_string()),
			"checkpoint typed interest differs from normalized state"
		);
		if state == GenerationState::Active {
			active += 1;
			edd_commander_state::require_supported_versions(
				u32::try_from(row.get::<i32, _>("parser_version"))?,
				u32::try_from(row.get::<i32, _>("reducer_version"))?,
			)?;
			ensure!(
				id == authority.generation_id.to_string() && n == through && expected == prefix,
				"active commander checkpoint is not caught up"
			);
		}
	}
	let count: i64 =
		sqlx::query_scalar("SELECT pg_catalog.count(*) FROM edda_commander.checkpoint")
			.fetch_one(db)
			.await?;
	ensure!(
		active == 1 && count == i64::from(checkpoints),
		"commander checkpoint/generation inventory differs"
	);
	Ok((
		total,
		resident,
		pruned,
		aborted,
		format!("{:x}", hash.finalize()),
	))
}
#[cfg(test)]
mod tests;
