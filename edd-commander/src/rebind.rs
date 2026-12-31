//! Owning offline physical-authority transition. The runtime entry point adds
//! the immutable-role/ACL audit before invoking this data-only operator port.
use crate::GenerationPolicyFence;
use crate::archive::read_file;
use crate::backup::AuditMode;
use crate::commanders::WriterLock;
use crate::online::{bounded_json, publish};
use crate::repository::{lock, sha};
use crate::states::ChangeState;
use crate::{ApiAuthority, ArchiveIdentity, BackupSnapshot};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
	fs::{self, File, OpenOptions},
	io::Write,
	path::{Path, PathBuf},
	time::Instant,
};
use uuid::Uuid;
const MIGRATION: &str = include_str!("../../migrations/0028_quarantined_commander_rebind.sql");
const INTENT: &str = ".commander-rebind-intent";
const MARKER: &str = ".commander-authority";
const QUARANTINE: &str = ".restore-incomplete";
const AUTHORITY_SCRATCH: &str = ".commander-rebind-authority.pending";
/// How much an [audited operation](crate#audited-operations) may read, and for how long.
///
/// They keep an operation from running much longer than the operator expects. An archive
/// beyond them is refused, and there are no defaults. In spite of the name, they are not
/// only for a rebind.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebindLimits {
	/// The most files in the archive, including the small ones beside the artifacts: 1 to
	/// 32,768. Companion files do not count.
	pub max_files: u32,
	/// The most records in the archive: 1 to 1,000,000.
	pub max_records: u32,
	/// The most bytes of all these files together: 1 byte to 128 GiB.
	pub max_archive_bytes: u64,
	/// How long the comparison may take, in seconds: 1 to 60. For a rebind or a parser
	/// upgrade, this covers the whole operation. It is checked between the steps, so a
	/// slow disk can make it take longer.
	pub max_seconds: u32,
}
impl RebindLimits {
	/// Checks that every limit is in its range.
	///
	/// # Errors
	///
	/// Returns an error if one is not.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			(1..=32768).contains(&self.max_files)
				&& (1..=1_000_000).contains(&self.max_records)
				&& (1..=137_438_953_472).contains(&self.max_archive_bytes)
				&& (1..=60).contains(&self.max_seconds),
			"invalid finite physical rebind limits"
		);
		Ok(())
	}
}
/// What [`perform_physical_rebind_with_hook`] has done so far, in this order.
///
/// It can be interrupted after any of these. Calling it again with the same arguments
/// goes on from there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebindStage {
	/// What will be done is written to a file in the archive.
	IntentSynced,
	/// It is also in the database. The old authority still applies.
	Prepared,
	/// The database has the new authority and the new generation.
	Applied,
	/// The archive has the new authority too.
	AuthoritySynced,
	/// The archive and the database were compared once more, and fit together.
	Verified,
	/// The file from the first stage is deleted.
	IntentCleared,
	/// The file `.restore-incomplete` is deleted, so that the archive can be used.
	QuarantineCleared,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RebindIntent {
	pub version: u32,
	pub operation_id: Uuid,
	pub previous: ApiAuthority,
	pub next: ApiAuthority,
	pub restore_marker_sha256: String,
	pub prefix_sha256: String,
	pub through: String,
	pub state_sha256: String,
	pub indexed_records: u64,
	pub raw_bytes: u64,
	pub artifacts: u64,
	pub archive_bytes: u64,
	pub profile_sha256: String,
	pub roles_sha256: String,
	pub generation_count: u32,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub policy_fence: Option<GenerationPolicyFence>,
}
/// What a finished rebind changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebindOutcome {
	/// A random ID of this rebind. It stays the same if the rebind had to be continued.
	pub operation_id: Uuid,
	/// The new authority. The server needs it in its settings.
	pub authority: ApiAuthority,
	/// The name of the new generation for programs that only read the state: a digest of
	/// the profile ID and the generation ID, in lowercase hexadecimal. The database's
	/// views for them have the same value in `source_generation`.
	pub source_generation: String,
	/// The last record in the new generation's checkpoint, as a decimal number.
	pub processed_through: String,
	/// Whether the archive can be used. Always `true`, since otherwise there is an error.
	pub quarantine_cleared: bool,
	/// Whether a server was started. Always `false`: that is up to the operator.
	pub services_activated: bool,
}
fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl RebindIntent {
	fn validate(&self) -> Result<()> {
		ensure!(
			self.version == 1
				&& !self.operation_id.is_nil()
				&& self.previous.version == 1
				&& self.next.version == 1
				&& self.previous.profile_id == self.next.profile_id
				&& !self.next.authority_id.is_nil()
				&& !self.next.generation_id.is_nil()
				&& self.previous.authority_id != self.next.authority_id
				&& self.previous.generation_id != self.next.generation_id
				&& self.through.parse::<u64>()? == self.indexed_records
				&& self.through == self.indexed_records.to_string()
				&& (1..=127).contains(&self.generation_count)
				&& (self.policy_fence.is_some() || self.generation_count <= 3)
				&& [
					&self.restore_marker_sha256,
					&self.prefix_sha256,
					&self.state_sha256,
					&self.profile_sha256,
					&self.roles_sha256
				]
				.iter()
				.all(|v| digest(v)),
			"invalid bounded frozen physical rebind intent"
		);
		if let Some(fence) = &self.policy_fence {
			ensure!(
				i64::try_from(fence.revision).is_ok() && digest(&fence.sha256),
				"invalid rebind generation policy fence"
			);
		}
		bounded_json(self, 16384)?;
		Ok(())
	}
	fn matches_snapshot(&self, snapshot: &BackupSnapshot, applied: bool) -> Result<()> {
		ensure!(
			snapshot.authority
				== if applied {
					self.next.clone()
				} else {
					self.previous.clone()
				}
				&& snapshot.prefix_sha256 == self.prefix_sha256
				&& snapshot.receipt_through == self.through
				&& snapshot.indexed_records == self.indexed_records
				&& snapshot.raw_bytes == self.raw_bytes
				&& snapshot.artifacts == self.artifacts
				&& snapshot.archive_bytes == self.archive_bytes
				&& snapshot.generation_count == self.generation_count + u32::from(applied),
			"physical rebind full archive proof changed"
		);
		Ok(())
	}
	fn outcome(&self) -> RebindOutcome {
		RebindOutcome {
			operation_id: self.operation_id,
			authority: self.next.clone(),
			source_generation: crate::identity::source_generation(
				self.next.profile_id,
				self.next.generation_id,
			),
			processed_through: self.through.clone(),
			quarantine_cleared: true,
			services_activated: false,
		}
	}
}
fn absent(path: &Path) -> Result<bool> {
	Ok(edd_files::entry_absent(path)?)
}
fn optional<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Result<Option<T>> {
	if absent(path)? {
		Ok(None)
	} else {
		Ok(Some(serde_json::from_slice(&read_file(path, max)?)?))
	}
}
fn sync(root: &Path) -> Result<()> {
	File::open(root)?.sync_all()?;
	Ok(())
}
pub(crate) fn root_lock(path: &Path) -> Result<(PathBuf, File)> {
	let metadata = fs::symlink_metadata(path)?;
	ensure!(
		metadata.file_type().is_dir(),
		"quarantined rebind requires a regular archive root"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		ensure!(
			metadata.permissions().mode().trailing_zeros() >= 6,
			"quarantined archive root must be private"
		);
	}
	let root = fs::canonicalize(path)?;
	let lock_path = root.join("store.lock");
	let metadata = fs::symlink_metadata(&lock_path)?;
	ensure!(
		metadata.file_type().is_file() && metadata.len() == 0,
		"existing regular empty raw store lock required"
	);
	let mut options = OpenOptions::new();
	options.read(true).write(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW);
	}
	let held = options.open(lock_path)?;
	held.try_lock()
		.context("physical rebind refuses an active raw store")?;
	ArchiveIdentity::read(&root, &held)?;
	Ok((root, held))
}
fn quarantine(expected: &[u8]) -> Result<()> {
	let text = std::str::from_utf8(expected)?;
	let id = text
		.strip_prefix(crate::identity::RESTORE_MARKER_PREFIX)
		.and_then(|s| s.strip_suffix('\n'))
		.context("exact restore-v1 quarantine marker required")?;
	let uuid = Uuid::parse_str(id)?;
	ensure!(
		!uuid.is_nil() && id == uuid.to_string() && expected.len() <= 128,
		"invalid exact restore quarantine marker"
	);
	Ok(())
}
fn budget(started: Instant, limits: &RebindLimits) -> Result<u32> {
	let left = u64::from(limits.max_seconds)
		.checked_sub(started.elapsed().as_secs())
		.context("physical rebind time budget exhausted")?;
	ensure!(left > 0, "physical rebind time budget exhausted");
	Ok(u32::try_from(left)?)
}
pub(crate) async fn operator(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	let result = async {
		lock(&mut tx).await?;
		let allowed: bool = sqlx::query_scalar(
			"SELECT pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,\
			'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r \
			WHERE r.rolname IN(current_user,session_user)",
		)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			allowed,
			"physical rebind requires current and session operator authority"
		);
		let writable: bool =
			sqlx::query_scalar("SELECT pg_catalog.current_setting('transaction_read_only')='off'")
				.fetch_one(&mut *tx)
				.await?;
		ensure!(
			writable,
			"physical rebind requires a writable operator connection"
		);
		sqlx::query("SET LOCAL synchronous_commit=on")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SELECT edda_commander.require_durable_write()")
			.execute(&mut *tx)
			.await?;
		Ok::<_, anyhow::Error>(())
	}
	.await;
	match result {
		Ok(()) => {
			tx.commit().await?;
			Ok(())
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
async fn installed(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.physical_rebind') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}
pub(crate) async fn install_rebind_migration(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	sqlx::query("SET LOCAL synchronous_commit=on")
		.execute(&mut *tx)
		.await?;
	let result = async {
		let prior: Option<String> = sqlx::query_scalar(
			"SELECT sha256 FROM edda_commander.schema_migration WHERE version=28",
		)
		.fetch_optional(&mut *tx)
		.await?;
		let hash = sha(MIGRATION);
		if let Some(prior) = prior {
			ensure!(prior == hash, "physical rebind migration checksum differs");
		} else {
			sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
			sqlx::query("INSERT INTO edda_commander.schema_migration VALUES(28,$1)")
				.bind(hash)
				.execute(&mut *tx)
				.await?;
		}
		Ok::<_, anyhow::Error>(())
	}
	.await;
	match result {
		Ok(()) => {
			tx.commit().await?;
			Ok(())
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
async fn sql_intent(db: &mut PgConnection) -> Result<Option<(RebindIntent, ChangeState)>> {
	let mut tx = db.begin().await?;
	let result = async {
		lock(&mut tx).await?;
		if !installed(&mut tx).await? {
			return Ok(None);
		}
		let row =
			sqlx::query("SELECT intent,state FROM edda_commander.physical_rebind WHERE singleton")
				.fetch_optional(&mut *tx)
				.await?;
		row.map(|r| {
			Ok((
				serde_json::from_value(r.get::<Value, _>("intent"))?,
				r.try_get("state")?,
			))
		})
		.transpose()
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
async fn sql_port(db: &mut PgConnection, sql: &'static str, arg: Value) -> Result<Value> {
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	sqlx::query("SET LOCAL synchronous_commit=on")
		.execute(&mut *tx)
		.await?;
	let result = sqlx::query_scalar(sql).bind(arg).fetch_one(&mut *tx).await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error.into())
		}
	}
}
async fn proof_fields(db: &mut PgConnection) -> Result<(String, String, String)> {
	let mut tx = db.begin().await?;
	let result = async {
		lock(&mut tx).await?;
		let row = sqlx::query(
			"SELECT (SELECT \
			pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(configuration::pg_catalog.text,\
			'UTF8')),'hex') FROM edda_commander.profile WHERE singleton) AS profile,(SELECT \
			pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(roles::pg_catalog.text,\
			'UTF8')),'hex') FROM edda_commander.role_binding WHERE singleton) AS roles,\
			(SELECT c.state_sha256 FROM edda_commander.checkpoint c JOIN \
			edda_commander.progress s ON s.active_generation=c.generation_id WHERE \
			s.singleton) AS state",
		)
		.fetch_one(&mut *tx)
		.await?;
		Ok::<_, anyhow::Error>((row.get("profile"), row.get("roles"), row.get("state")))
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
async fn completed_binding(db: &mut PgConnection, expected: &ApiAuthority) -> Result<()> {
	let mut tx = db.begin().await?;
	let result = async {
		lock(&mut tx).await?;
		let bound: Value = sqlx::query_scalar("SELECT edda_commander.rebind_authority()")
			.fetch_one(&mut *tx)
			.await?;
		ensure!(
			bound == serde_json::to_value(expected)?,
			"completed SQL physical authority differs"
		);
		let checksum: Option<String> = sqlx::query_scalar(
			"SELECT sha256 FROM edda_commander.schema_migration WHERE version=28",
		)
		.fetch_optional(&mut *tx)
		.await?;
		ensure!(
			checksum.as_deref() == Some(sha(MIGRATION).as_str()),
			"completed physical rebind migration differs"
		);
		Ok::<_, anyhow::Error>(())
	}
	.await;
	match result {
		Ok(()) => {
			tx.commit().await?;
			Ok(())
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
fn replace_authority(root: &Path, intent: &RebindIntent) -> Result<()> {
	replace_authority_pair(root, &intent.previous, &intent.next, AUTHORITY_SCRATCH)
}
pub(crate) fn replace_authority_pair(
	root: &Path,
	previous: &ApiAuthority,
	next: &ApiAuthority,
	scratch_name: &str,
) -> Result<()> {
	ensure!(
		matches!(
			scratch_name,
			AUTHORITY_SCRATCH | ".commander-upgrade-authority.pending"
		),
		"unsupported reserved authority scratch"
	);
	let path = root.join(MARKER);
	let current: ApiAuthority = serde_json::from_slice(&read_file(&path, 4096)?)?;
	ensure!(
		current == *previous || current == *next,
		"authority metadata changed outside physical rebind"
	);
	let scratch = root.join(scratch_name);
	if current == *next {
		ensure!(
			absent(&scratch)?,
			"unexpected authority publication scratch retained"
		);
		return Ok(());
	}
	let bytes = bounded_json(next, 4096)?;
	if absent(&scratch)? {
		let mut options = OpenOptions::new();
		options.create_new(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
		}
		let mut file = options.open(&scratch)?;
		file.write_all(&bytes)?;
		file.sync_all()?;
	} else {
		let partial = read_file(&scratch, 4096)?;
		ensure!(
			bytes.starts_with(&partial),
			"unfinished authority metadata differs from frozen rebind"
		);
		// This is reserved metadata scratch, never a raw artifact. A process
		// interrupted during its write may leave only the known byte prefix.
		// Repair only that prefix of the already frozen prospective authority.
		let before = fs::symlink_metadata(&scratch)?;
		let mut options = OpenOptions::new();
		options.read(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.custom_flags(libc::O_NOFOLLOW);
		}
		let mut file = options.open(&scratch)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			let actual = file.metadata()?;
			ensure!(
				actual.dev() == before.dev() && actual.ino() == before.ino() && actual.nlink() == 1,
				"authority metadata scratch changed before repair"
			);
		}
		#[cfg(not(unix))]
		{
			let _ = before;
		}
		file.set_len(0)?;
		file.write_all(&bytes)?;
		file.sync_all()?;
	}
	let current: ApiAuthority = serde_json::from_slice(&read_file(&path, 4096)?)?;
	ensure!(
		current == *previous,
		"old authority marker CAS changed during publication"
	);
	fs::rename(&scratch, &path)?;
	sync(root)?;
	Ok(())
}
async fn audit(
	db: &mut PgConnection,
	root: &Path,
	held: &File,
	limits: &RebindLimits,
	started: Instant,
	q: &[u8],
	intent: Option<&[u8]>,
) -> Result<BackupSnapshot> {
	let limits = RebindLimits {
		max_seconds: budget(started, limits)?,
		..limits.clone()
	};
	let mode = match intent {
		Some(intent) => AuditMode::Rebinding { marker: q, intent },
		None => AuditMode::Quarantined { marker: q },
	};
	crate::backup::verify_archive(db, root, held, &limits, mode).await
}
/// Gives a restored copy of an archive and its database an authority of their own.
///
/// A backup contains the authority of the original. Without this step, the server refuses
/// the copy. The function compares the archive in `path` with the database, then creates a
/// new authority, and a new generation with a copy of the active checkpoint. The journal is
/// not processed again, and the archive files do not change.
///
/// This is also the way to move an archive to another disk: back it up, restore it there,
/// and rebind the copy. A folder that was only moved to another disk is refused, also by
/// the next backup.
///
/// - `expected` is the authority from the backup.
/// - `q` is the content of the file `.restore-incomplete`:
///   [`restore_marker`](crate::restore_marker) of the backup's ID.
/// - `hook` is only for tests of a crash, and is called after each [`RebindStage`].
///   Otherwise pass `|_| Ok(())`.
///
/// If it is interrupted or fails, call it again with the same arguments, and it goes on.
/// After it is finished, the same call returns the same outcome again.
///
/// It is an [audited operation](crate#audited-operations). The
/// [policy](crate::GenerationPolicy) must have room for one more generation.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - a requirement of an audited operation is not met,
/// - `expected` or `q` differs from what the archive has, or another rebind is not
///   finished,
/// - there are too many generations,
/// - `hook` returns an error.
pub async fn perform_physical_rebind_with_hook<F>(
	db: &mut PgConnection,
	path: &Path,
	expected: &ApiAuthority,
	q: &[u8],
	limits: &RebindLimits,
	mut hook: F,
) -> Result<RebindOutcome>
where
	F: FnMut(RebindStage) -> Result<()>,
{
	edd_pg_session::ensure_idle_connection(db).await?;
	limits.validate()?;
	quarantine(q)?;
	operator(db).await?;
	let started = Instant::now();
	let (root, held) = root_lock(path)?;
	// Claim exactly one session-lock level and release exactly that level,
	// preserving any caller-owned exclusion on the same dedicated backend.
	let lock = WriterLock::try_acquire(db)
		.await?
		.context("another database writer session prevents physical rebind")?;
	let result = perform(db, &root, &held, expected, q, limits, started, &mut hook).await;
	lock.release(db, result).await
}
#[expect(
	clippy::too_many_arguments,
	clippy::too_many_lines,
	reason = "The ordered rebind must preserve the authority and on-disk recovery fences at each stage"
)]
async fn perform<F>(
	db: &mut PgConnection,
	root: &Path,
	held: &File,
	expected: &ApiAuthority,
	q: &[u8],
	limits: &RebindLimits,
	started: Instant,
	hook: &mut F,
) -> Result<RebindOutcome>
where
	F: FnMut(RebindStage) -> Result<()>,
{
	let disk: Option<RebindIntent> = optional(&root.join(INTENT), 16384)?;
	let saved = sql_intent(db).await?;
	let matching = saved.as_ref().filter(|(intent, _)| {
		intent.previous == *expected && intent.restore_marker_sha256 == sha(q)
	});
	if absent(&root.join(QUARANTINE))? {
		let (intent, state) =
			matching.context("restore quarantine marker missing for physical rebind")?;
		intent.validate()?;
		ensure!(
			*state == ChangeState::Verified && disk.is_none(),
			"physical rebind is not durably verified"
		);
		let current: ApiAuthority = serde_json::from_slice(&read_file(&root.join(MARKER), 4096)?)?;
		ensure!(
			current == intent.next,
			"completed physical authority marker differs"
		);
		completed_binding(db, &intent.next).await?;
		intent.next.verify_archive(root, held)?;
		sync(root)?;
		return Ok(intent.outcome());
	}
	ensure!(
		read_file(&root.join(QUARANTINE), 128)? == q,
		"restore quarantine marker differs"
	);
	let intent = if let Some(disk) = disk {
		disk.validate()?;
		if let Some((saved, state)) = &saved
			&& *state != ChangeState::Verified
		{
			ensure!(saved == &disk, "SQL/filesystem rebind intents conflict");
		}
		disk
	} else if let Some((saved, _)) = matching {
		saved.clone()
	} else {
		ensure!(
			saved
				.as_ref()
				.is_none_or(|(_, state)| *state == ChangeState::Verified),
			"another physical rebind is pending"
		);
		let before = audit(db, root, held, limits, started, q, None).await?;
		ensure!(
			before.authority == *expected,
			"old physical authority CAS differs"
		);
		let policy = crate::generation_policy(db).await?;
		let usage = crate::generation_usage(db).await?;
		ensure!(
			usage.total_metadata == before.generation_count
				&& usage.total_metadata < policy.metadata_limit
				&& usage.resident_generations < policy.resident_limit,
			"physical rebind generation resident/metadata capacity is full; no mutation performed"
		);
		let policy_fence = crate::generation_lifecycle::installed(db)
			.await?
			.then(|| policy.fence());
		let (profile_sha256, roles_sha256, state_sha256) = proof_fields(db).await?;
		RebindIntent {
			version: 1,
			operation_id: Uuid::new_v4(),
			previous: expected.clone(),
			next: ApiAuthority {
				version: 1,
				profile_id: expected.profile_id,
				authority_id: Uuid::new_v4(),
				generation_id: Uuid::new_v4(),
				filesystem: ArchiveIdentity::read(root, held)?,
			},
			restore_marker_sha256: sha(q),
			prefix_sha256: before.prefix_sha256,
			through: before.receipt_through,
			state_sha256,
			indexed_records: before.indexed_records,
			raw_bytes: before.raw_bytes,
			artifacts: before.artifacts,
			archive_bytes: before.archive_bytes,
			profile_sha256,
			roles_sha256,
			generation_count: before.generation_count,
			policy_fence,
		}
	};
	intent.validate()?;
	ensure!(
		intent.previous == *expected && intent.restore_marker_sha256 == sha(q),
		"frozen physical rebind expectation differs"
	);
	intent.next.verify_archive(root, held)?;
	let bytes = bounded_json(&intent, 16384)?;
	if absent(&root.join(INTENT))? {
		publish(&root.join(INTENT), &bytes)?;
	} else {
		ensure!(
			serde_json::from_slice::<RebindIntent>(&read_file(&root.join(INTENT), 16384)?)?
				== intent,
			"filesystem rebind intent changed"
		);
	}
	hook(RebindStage::IntentSynced)?;
	budget(started, limits)?;
	install_rebind_migration(db).await?;
	let state = sql_intent(db).await?;
	let applied = state
		.as_ref()
		.is_some_and(|(saved, state)| saved == &intent && *state != ChangeState::Prepared);
	if !applied {
		let proof = audit(
			db,
			root,
			held,
			limits,
			started,
			q,
			Some(&read_file(&root.join(INTENT), 16384)?),
		)
		.await?;
		intent.matches_snapshot(&proof, false)?;
	}
	sql_port(
		db,
		"SELECT edda_commander.rebind_prepare($1)",
		serde_json::to_value(&intent)?,
	)
	.await?;
	hook(RebindStage::Prepared)?;
	budget(started, limits)?;
	sql_port(
		db,
		"SELECT edda_commander.rebind_apply(($1->>'operation_id')::pg_catalog.uuid)",
		json!({"operation_id":intent.operation_id}),
	)
	.await?;
	hook(RebindStage::Applied)?;
	budget(started, limits)?;
	replace_authority(root, &intent)?;
	hook(RebindStage::AuthoritySynced)?;
	intent.next.verify_archive(root, held)?;
	let after = audit(
		db,
		root,
		held,
		limits,
		started,
		q,
		Some(&read_file(&root.join(INTENT), 16384)?),
	)
	.await?;
	intent.matches_snapshot(&after, true)?;
	let (profile, roles, state) = proof_fields(db).await?;
	ensure!(
		(profile, roles, state)
			== (
				intent.profile_sha256.clone(),
				intent.roles_sha256.clone(),
				intent.state_sha256.clone()
			),
		"physical rebind checkpoint/profile changed"
	);
	sql_port(
		db,
		"SELECT edda_commander.rebind_verify(($1->>'operation_id')::pg_catalog.uuid)",
		json!({"operation_id":intent.operation_id}),
	)
	.await?;
	hook(RebindStage::Verified)?;
	ensure!(
		serde_json::from_slice::<RebindIntent>(&read_file(&root.join(INTENT), 16384)?)? == intent,
		"rebind intent changed before durable clear"
	);
	fs::remove_file(root.join(INTENT))?;
	sync(root)?;
	hook(RebindStage::IntentCleared)?;
	budget(started, limits)?;
	ensure!(
		read_file(&root.join(QUARANTINE), 128)? == q,
		"restore quarantine changed before final clear"
	);
	fs::remove_file(root.join(QUARANTINE))?;
	sync(root)?;
	hook(RebindStage::QuarantineCleared)?;
	Ok(intent.outcome())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn quarantine_accepts_only_the_original_restore_marker() {
		let id = Uuid::from_u128(0x1111_1111_1111_4111_8111_1111_1111_1111);
		quarantine(crate::restore_marker(id).as_bytes()).unwrap();
		quarantine(b"edda-restore-v1:11111111-1111-4111-8111-111111111111\n").unwrap();
		assert!(quarantine(b"edd-restore-v1:11111111-1111-4111-8111-111111111111\n").is_err());
	}
}
