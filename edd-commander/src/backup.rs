//! Read-only, operator-owned consistency audit for an already locked raw archive.
use crate::{
	ApiAuthority, CommanderProfile, CommanderRoles, GenerationPolicy, RebindLimits,
	archive::{OfflineArchive, read_file},
	repository::sha,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{
	fs::{self, File},
	path::Path,
	time::{Duration, Instant},
};
mod generations;
mod inventory;
mod migrations;
mod mode;
mod receipts;
mod session;
mod settings;
#[cfg(test)]
mod tests;
mod transition;
use migrations::Setup;
pub(crate) use mode::AuditMode;
use session::SessionSettings;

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
		let setup = Setup::of(&self.migrations);
		ensure!(
			self.generations_fit(setup)?
				&& self.transitions_fit(setup)
				&& self.version == setup.snapshot_version()
				&& self.authority_fits()
				&& migrations::are_valid(&self.migrations)
				&& self.totals_fit()
				&& self.is_caught_up()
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

	/// Whether the policy and the counts are there exactly if `setup` has them, and the
	/// counts are within the policy and add up.
	fn generations_fit(&self, setup: Setup) -> Result<bool> {
		let counts = (
			&self.generation_policy,
			self.resident_generation_count,
			self.pruned_checkpoint_count,
			self.aborted_generation_count,
		);
		let fit = match counts {
			(None, None, None, None) => {
				setup < Setup::GenerationLifecycle && (1..=4).contains(&self.generation_count)
			}
			(Some(policy), Some(resident), Some(pruned), aborted) => {
				policy.validate()?;
				setup >= Setup::GenerationLifecycle
					&& aborted.is_some() == (setup >= Setup::GenerationAbort)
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
		Ok(fit)
	}

	/// Whether the history of authorities is there exactly if `setup` has one. Each
	/// transition needs a generation of its own, besides the first.
	fn transitions_fit(&self, setup: Setup) -> bool {
		match (
			self.authority_transition_count,
			&self.authority_transitions_sha256,
		) {
			(None, None) => setup < Setup::ParserUpgrade,
			(Some(count), Some(hash)) => {
				setup >= Setup::ParserUpgrade && count < self.generation_count && digest(hash)
			}
			_ => false,
		}
	}

	fn authority_fits(&self) -> bool {
		let filesystem = &self.authority.filesystem;
		self.authority.version == 1
			&& !self.authority.authority_id.is_nil()
			&& self.authority.profile_id == self.profile.profile_id
			&& !self.authority.generation_id.is_nil()
			&& filesystem.root_device == filesystem.lock_device
			&& filesystem.root_inode > 0
			&& filesystem.lock_inode > 0
	}

	/// Whether the numbers of records, files and bytes are within the profile and
	/// possible together.
	fn totals_fit(&self) -> bool {
		let within_profile = self.indexed_records <= u64::from(self.profile.max_history_records)
			&& self.raw_bytes <= self.profile.max_raw_bytes
			&& self.artifacts <= u64::from(self.profile.max_artifacts)
			&& self.archive_bytes <= self.profile.max_archive_bytes;
		let all_or_none_empty = (self.indexed_records == 0) == (self.raw_bytes == 0)
			&& (self.artifacts == 0) == (self.archive_bytes == 0)
			&& (self.indexed_records == 0) == (self.artifacts == 0);
		// `within_profile` comes first because larger numbers could overflow below.
		within_profile
			&& all_or_none_empty
			&& self.raw_bytes >= self.indexed_records
			&& self.archive_bytes >= self.raw_bytes
			&& self.indexed_records <= self.artifacts * 256
			&& self.raw_bytes <= self.indexed_records * 1_048_576
			&& self.archive_bytes <= self.artifacts * 8_388_608
	}

	/// Whether every record is received and hashed, and an empty archive has no hash.
	fn is_caught_up(&self) -> bool {
		self.receipt_through == self.indexed_records.to_string()
			&& self.receipt_through == self.highest_sequence
			&& self.receipt_through == self.hashed_through
			&& (self.indexed_records > 0 || self.prefix_sha256 == "0".repeat(64))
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
/// The only row of a table for the current commander, as JSON.
async fn row_value(db: &mut PgConnection, table: &str) -> Result<Value> {
	// `table` is selected only by this module's fixed call sites.
	Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t WHERE singleton"
	)))
	.fetch_one(db)
	.await?)
}
/// Whether the schema of this crate has `table`, which depends on the [`Setup`].
async fn table_exists(db: &mut PgConnection, table: &str) -> Result<bool> {
	// `table` is selected only by this module's fixed call sites.
	Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"SELECT pg_catalog.to_regclass('edda_commander.{table}') IS NOT NULL"
	)))
	.fetch_one(db)
	.await?)
}
/// Adds a value to a digest, as its own digest. That always has the same length, so no two
/// lists of values look alike.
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
	let prior = SessionSettings::read(&mut tx).await?;
	let result = async {
		session::prepare(&mut tx, limits, started).await?;
		session::ensure_operator(&mut tx).await?;
		crate::lock_commander_metadata(&mut tx).await?;
		ensure!(
			!crate::commanders::writer_lock_held(&mut tx, true).await?,
			"commander backup refuses another online writer session"
		);
		audit(&mut tx, &archive, held_lock, limits, started, mode).await
	}
	.await;
	let Ok(snapshot) = result else {
		tx.rollback().await?;
		// Deserializers and SQL diagnostics may embed the offending private
		// value. Never propagate those chains to operator CLI diagnostics.
		bail!("commander archive consistency audit failed; input retained");
	};
	prior.restore(&mut tx).await?;
	tx.commit().await?;
	Ok(snapshot)
}

/// Compares everything in the archive with the database, inside a transaction that
/// [`verify_archive`] has prepared.
///
/// The order of the steps is part of the backup format, because most of them add what they
/// read to the metadata digest.
async fn audit(
	db: &mut PgConnection,
	archive: &OfflineArchive,
	held_lock: &File,
	limits: &RebindLimits,
	started: Instant,
	mode: AuditMode<'_>,
) -> Result<BackupSnapshot> {
	let mut metadata = Sha256::new();
	metadata.update(crate::identity::BACKUP_DOMAIN);

	let migrations = migrations::read(db).await?;
	let setup = Setup::of(&migrations);
	ensure!(
		crate::several_commanders(db).await? == (setup >= Setup::SeveralCommanders),
		"several-commanders schema/migration inventory differs"
	);
	let has_lifecycle = setup >= Setup::GenerationLifecycle;
	ensure!(
		table_exists(db, "generation_policy").await? == has_lifecycle,
		"commander lifecycle schema/migration inventory differs"
	);

	let generation_policy = if has_lifecycle {
		Some(settings::read_policy(db, &mut metadata).await?)
	} else {
		None
	};
	let profile = settings::read_profile(db, &mut metadata).await?;
	let roles = settings::read_roles(db, &profile, &mut metadata).await?;
	let authority = settings::read_authority(db, archive, &profile, &mut metadata).await?;
	check_place(archive, held_lock, &authority, mode)?;
	check_enrollment(archive, &profile)?;
	ensure_nothing_pending(db).await?;
	let progress = settings::read_progress(db, &profile, &authority, limits, &mut metadata).await?;

	let root = &archive.root;
	let before_rebind =
		transition::check_rebind(db, root, setup, mode, &authority, &mut metadata).await?;
	let before_upgrade =
		transition::check_parser_upgrade(db, root, setup, mode, &authority, &mut metadata).await?;
	let transitions = if setup >= Setup::ParserUpgrade {
		let before_unfinished = before_upgrade.or(before_rebind);
		let history = transition::check_history(
			db,
			&authority,
			before_unfinished.as_ref(),
			generation_policy.as_ref(),
			started,
			limits.max_seconds,
			&mut metadata,
		)
		.await?;
		Some(history)
	} else {
		None
	};

	let totals = &progress.totals;
	inventory::check_files(root, totals.artifacts, limits, started, mode)?;
	receipts::reconcile_artifacts(db, archive, &mut metadata, totals, limits, started).await?;
	// There is no gap, so the number of records is also the number of the last one.
	let through = totals.records;
	let prefix_sha256 =
		receipts::check_prefix(db, &mut metadata, through, started, limits.max_seconds).await?;
	ensure!(
		progress.prefix_sha256 == prefix_sha256,
		"commander progress differs from exact raw prefix"
	);
	let extent_sha256 = receipts::check_extents(db, through).await?;
	let expected = generations::Expected {
		setup,
		policy: generation_policy.as_ref(),
		bounds: &profile.checkpoint,
		active_generation: authority.generation_id,
		through,
		prefix_sha256: &prefix_sha256,
	};
	let (counts, generations_sha256) =
		generations::check(db, &expected, started, limits.max_seconds).await?;

	let snapshot = BackupSnapshot {
		version: setup.snapshot_version(),
		authority,
		profile,
		roles,
		migrations,
		indexed_records: totals.records,
		raw_bytes: totals.raw_bytes,
		artifacts: totals.artifacts,
		archive_bytes: totals.archive_bytes,
		receipt_through: through.to_string(),
		highest_sequence: through.to_string(),
		hashed_through: through.to_string(),
		prefix_sha256,
		generation_count: counts.total,
		generation_policy,
		resident_generation_count: has_lifecycle.then_some(counts.resident),
		pruned_checkpoint_count: has_lifecycle.then_some(counts.pruned),
		aborted_generation_count: (setup >= Setup::GenerationAbort).then_some(counts.aborted),
		authority_transition_count: transitions.as_ref().map(|(count, _)| *count),
		authority_transitions_sha256: transitions.map(|(_, sha256)| sha256),
		metadata_sha256: format!("{:x}", metadata.finalize()),
		extent_sha256,
		generations_sha256,
	};
	budget(started, limits.max_seconds)?;
	snapshot.validate()?;
	Ok(snapshot)
}

/// Checks that the archive is where `mode` expects it: a copy with the right restore
/// marker, or else the folder that its authority names.
fn check_place(
	archive: &OfflineArchive,
	held_lock: &File,
	authority: &ApiAuthority,
	mode: AuditMode<'_>,
) -> Result<()> {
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
	Ok(())
}

/// Checks that the archive was made for the collector and the stream of this profile.
fn check_enrollment(archive: &OfflineArchive, profile: &CommanderProfile) -> Result<()> {
	let file = read_file(&archive.root.join("enrollment.json"), 16384)?;
	let enrollment: Value = serde_json::from_slice(&file)?;
	ensure!(
		enrollment.as_object().is_some_and(|v| v.len() == 2)
			&& enrollment["collector_id"] == profile.collector_id.as_str()
			&& enrollment["stream_id"] == profile.stream_id,
		"commander archive enrollment differs"
	);
	Ok(())
}

/// Refuses a batch that a crash left half stored.
async fn ensure_nothing_pending(db: &mut PgConnection) -> Result<()> {
	let pending: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_commander.pending_receipt)")
			.fetch_one(db)
			.await?;
	ensure!(!pending, "commander backup refuses pending receipts");
	Ok(())
}
