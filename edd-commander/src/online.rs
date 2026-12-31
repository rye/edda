//! Explicit opt-in receipt protocol. SQL has only locators/checksums and one
//! bounded intent; immutable filesystem artifacts remain the content authority.
use crate::{
	ArtifactDescriptor, CommanderProfile, RecordMetadata,
	archive::{OfflineArchive, bootstrap_locked, read_file},
	commanders::{WriterLock, lock_key, writer_lock_held},
	receipt_status,
	repository::{WRITER_LOCK, lock, sha},
};
use anyhow::{Context, Result, ensure};
use edd_journal_archive::{ArtifactKind, StoredRecord};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	fs::{self, File, OpenOptions},
	io::{self, Write},
	path::{Path, PathBuf},
	time::Instant,
};
use uuid::Uuid;
pub(crate) const AUTHORITY_MARKER: &str = ".commander-authority";
const INTENT: &str = ".commander-receipt-intent";
/// Ties a database, an archive folder and the active generation together.
///
/// It exists twice: in the database, and as the file `.commander-authority` in the
/// archive. The server also gets it in its settings. It writes only if all three are
/// equal and the folder is still the same one on the disk. So it cannot write to a copy
/// of the database or of the archive by mistake.
///
/// [`prepare_api`] creates it. A rebind or a parser upgrade replaces it, and the server
/// then needs the new one in its settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAuthority {
	/// The version of this format. Always 1.
	pub version: u32,
	/// The commander: [`CommanderProfile::profile_id`].
	pub profile_id: Uuid,
	/// A random ID. Every new authority gets another one.
	pub authority_id: Uuid,
	/// The active generation.
	pub generation_id: Uuid,
	/// Which folder the archive is.
	pub filesystem: ArchiveIdentity,
}
/// Tells an archive folder from every copy of it, by numbers of the file system.
///
/// On Unix, each file and folder has an *inode number* that is unique on its *device*,
/// which is usually a disk or a part of it. A copy gets other numbers. The path plays no
/// role, so renaming the folder on the same device changes nothing. Other systems are not
/// supported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveIdentity {
	/// The device number of the folder.
	pub root_device: u64,
	/// The inode number of the folder.
	pub root_inode: u64,
	/// The device number of the file `store.lock` in the folder.
	pub lock_device: u64,
	/// The inode number of the file `store.lock` in the folder.
	pub lock_inode: u64,
}
impl ArchiveIdentity {
	/// Reads the numbers of the archive in `root`. `lock` is its open file `store.lock`.
	///
	/// # Errors
	///
	/// Returns an error if `lock` is not the file `store.lock` of this archive, if one of
	/// them cannot be read or is not of the expected kind, or if the system is not Unix.
	pub fn read(root: &Path, lock: &File) -> Result<Self> {
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			let directory = fs::symlink_metadata(root)?;
			let path_lock = fs::symlink_metadata(root.join("store.lock"))?;
			let held = lock.metadata()?;
			ensure!(
				directory.file_type().is_dir()
					&& path_lock.file_type().is_file()
					&& held.file_type().is_file()
					&& held.nlink() == 1
					&& path_lock.dev() == held.dev()
					&& path_lock.ino() == held.ino()
					&& directory.dev() == held.dev(),
				"archive physical root/held lock differs or spans volumes"
			);
			Ok(Self {
				root_device: directory.dev(),
				root_inode: directory.ino(),
				lock_device: held.dev(),
				lock_inode: held.ino(),
			})
		}
		#[cfg(not(unix))]
		{
			let _ = (root, lock);
			anyhow::bail!("physical commander authority currently requires Unix")
		}
	}
}
impl ApiAuthority {
	/// Checks that the archive in `root` is the one that this authority was made for.
	/// `lock` is its open file `store.lock`.
	///
	/// # Errors
	///
	/// Returns an error if it is another folder, or for the same reasons as
	/// [`ArchiveIdentity::read`].
	pub fn verify_archive(&self, root: &Path, lock: &File) -> Result<()> {
		ensure!(
			self.filesystem == ArchiveIdentity::read(root, lock)?,
			"physical commander archive differs; explicit offline rebind required"
		);
		Ok(())
	}
}
/// A batch that [`OnlineArchive::append`] is about to store.
///
/// It is written to the database and beside the archive before the batch itself. So after
/// a crash [`OnlineArchive::recover`] can finish the work or undo it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptIntent {
	/// A random ID for this batch. It appears in the reports of `append` and `recover`.
	pub token: Uuid,
	/// The archive file that the batch will be.
	pub artifact: ArtifactDescriptor,
	/// The records in it, in the order of the file.
	pub records: Vec<RecordMetadata>,
}
impl ReceiptIntent {
	fn validate(&self) -> Result<()> {
		ensure!(
			!self.token.is_nil()
				&& self.artifact.kind == ArtifactKind::Batch
				&& ArtifactKind::Batch.is_valid_key(&self.artifact.key)
				&& (1..=8_388_608).contains(&self.artifact.bytes)
				&& (1..=256).contains(&self.artifact.records)
				&& self.records.len() == self.artifact.records as usize,
			"invalid bounded receipt intent"
		);
		ensure!(
			bounded_json(self, 270_336)?.len() <= 270_336,
			"receipt intent capacity reached"
		);
		Ok(())
	}
}
struct Capped {
	bytes: Vec<u8>,
	max: usize,
}
impl Write for Capped {
	fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
		if buf.len() > self.max.saturating_sub(self.bytes.len()) {
			return Err(io::Error::other(
				"bounded commander document exceeds capacity",
			));
		}
		self.bytes.extend_from_slice(buf);
		Ok(buf.len())
	}
	fn flush(&mut self) -> io::Result<()> {
		Ok(())
	}
}
pub(crate) fn bounded_json(value: &impl Serialize, max: usize) -> Result<Vec<u8>> {
	let mut writer = Capped {
		bytes: Vec::with_capacity(max.min(16384)),
		max,
	};
	serde_json::to_writer(&mut writer, value)?;
	Ok(writer.bytes)
}
fn absent(path: &Path) -> Result<bool> {
	Ok(edd_files::entry_absent(path)?)
}
fn scratch_path(path: &Path) -> Result<PathBuf> {
	let name = path
		.file_name()
		.context("publication filename missing")?
		.to_str()
		.context("publication filename is not UTF8")?;
	Ok(path.with_file_name(format!(".{name}.pending")))
}
fn read_optional<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Result<Option<T>> {
	if absent(path)? {
		return Ok(None);
	}
	Ok(Some(serde_json::from_slice(&read_file(path, max)?)?))
}
pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
	let parent = path.parent().context("publication parent missing")?;
	// Deterministic scratch makes interrupted writes discoverable from the
	// single pending intent. Never accumulate unaccounted random raw scratch.
	let scratch = scratch_path(path)?;
	let mut options = OpenOptions::new();
	options.create_new(true).write(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
	}
	let mut file = options.open(&scratch)?;
	file.write_all(bytes)?;
	file.sync_all()?;
	drop(file);
	// No replacement, copy or cleanup of uncertain raw publication.
	edd_files::publish_new(&scratch, path)?;
	File::open(parent)?.sync_all()?;
	Ok(())
}
async fn durable(db: &mut PgConnection) -> Result<()> {
	let safe: bool = sqlx::query_scalar(
		"SELECT pg_catalog.current_setting('fsync')='on' \
		AND pg_catalog.current_setting('full_page_writes')='on' \
		AND NOT pg_catalog.pg_is_in_recovery()",
	)
	.fetch_one(db)
	.await?;
	ensure!(
		safe,
		"SQL receipt authority requires durable writable PostgreSQL"
	);
	Ok(())
}
/// Makes this database connection the only one that may write for the commander.
///
/// The methods of [`OnlineArchive`] do this themselves. On the connection that has the
/// right already, it changes nothing. The connection keeps it until
/// [`OnlineArchive::close`], or until it ends. So use a connection of its own for this,
/// and do not return it to a pool that others take connections from.
///
/// # Errors
///
/// Returns an error if another connection has the right, or if the query fails.
pub async fn attach_writer_session(db: &mut PgConnection) -> Result<()> {
	if !writer_lock_held(&mut *db, false).await? {
		ensure!(
			WriterLock::try_acquire(db).await?.is_some(),
			"another database writer session owns this commander authority"
		);
	}
	Ok(())
}
async fn write_port(
	db: &mut PgConnection,
	sql: &'static str,
	args: &[String],
	values: &[Value],
) -> Result<Value> {
	durable(db).await?;
	let mut tx = db.begin().await?;
	let result = async {
		lock(&mut tx).await?;
		sqlx::query("SET LOCAL synchronous_commit=on")
			.execute(&mut *tx)
			.await?;
		let mut query = sqlx::query_scalar::<_, Value>(sql);
		for arg in args {
			query = query.bind(arg);
		}
		for value in values {
			query = query.bind(value);
		}
		Ok::<_, anyhow::Error>(query.fetch_one(&mut *tx).await?)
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
/// Looks up which of these records are in the index, and returns what it knows about
/// them.
///
/// `sequences` has 1 to 256 record numbers. The result is in the order of the stream, and
/// unknown records are left out.
///
/// To tell whether a record that arrives now is one of them, compare only the number and
/// the `event_id`, which covers the journal file, the place in it and the text. If both
/// are the same, the record was sent again. If only the number is the same, it is a
/// different record. Do not compare the whole [`RecordMetadata`]: a record that was sent
/// again arrives at another time, so its digest differs too.
///
/// # Errors
///
/// Returns an error if there are no or too many numbers, or if the query fails.
pub async fn lookup_receipts(
	db: &mut PgConnection,
	sequences: &[u64],
) -> Result<Vec<RecordMetadata>> {
	ensure!(
		!sequences.is_empty() && sequences.len() <= 256,
		"receipt lookup must contain1..256 sequences"
	);
	let value: Value = sqlx::query_scalar("SELECT edda_commander.lookup_receipts($1)")
		.bind(json!(
			sequences.iter().map(u64::to_string).collect::<Vec<_>>()
		))
		.fetch_one(db)
		.await?;
	Ok(serde_json::from_value(value)?)
}
/// Creates the authority with which the server can add records, and returns it.
///
/// It is the last step of [setting up a commander](crate#setting-up-a-commander), while
/// no program uses the archive in `path`. It indexes the archive once more, for at most
/// `max_seconds`, 1 to 60. If it was interrupted or is repeated, it returns the same
/// authority.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the time runs out, or the archive cannot be used, as for
///   [`bootstrap_archive`](crate::bootstrap_archive),
/// - there is no active generation, or it does not reach the last record of the archive,
/// - the active generation has another parser version than 1, and
///   [`setup_parser_upgrade`](crate::setup_parser_upgrade) was not done,
/// - records are missing before the last one,
/// - a server still writes for this commander, or its last batch needs
///   [`OnlineArchive::recover`],
/// - PostgreSQL is set up in a way that can lose confirmed data, such as with `fsync`
///   off,
/// - the archive or the database has another authority already.
pub async fn prepare_api(
	db: &mut PgConnection,
	path: &Path,
	max_seconds: u32,
) -> Result<ApiAuthority> {
	ensure!(
		(1..=60).contains(&max_seconds),
		"finite API preparation budget required"
	);
	durable(db).await?;
	let profile = crate::read_profile(db).await?;
	let archive = OfflineArchive::open(path, &profile)?;
	ensure!(
		absent(&scratch_path(&archive.root.join(AUTHORITY_MARKER))?)?,
		"unfinished authority publication requires explicit recovery"
	);
	let status = receipt_status(db).await?;
	let prior_marker = read_optional::<ApiAuthority>(&archive.root.join(AUTHORITY_MARKER), 4096)?;
	if let Some(marker) = &prior_marker {
		marker.verify_archive(&archive.root, &archive.lock)?;
		ensure!(
			marker.version == 1
				&& marker.profile_id == profile.profile_id
				&& status.generation_id == Some(marker.generation_id)
				&& status
					.authority_id
					.is_none_or(|id| id == marker.authority_id)
				&& status
					.filesystem
					.is_none_or(|identity| identity == marker.filesystem),
			"existing authority differs before offline preparation"
		);
	}
	ensure!(
		!writer_lock_held(&mut *db, true).await?,
		"active database writer session prevents offline preparation"
	);
	ensure!(
		status.pending.is_none() && absent(&archive.root.join(INTENT))?,
		"pending receipt must recover before offline preparation"
	);
	bootstrap_locked(db, &archive, &profile, max_seconds, Instant::now(), false).await?;
	let context = crate::read_runtime_context(db, &profile.checkpoint)
		.await?
		.context("active compatible checkpoint required")?;
	let status = receipt_status(db).await?;
	ensure!(
		!context.transport_gap && context.checkpoint.processed_through() == status.receipt_through,
		"active checkpoint does not cover complete raw archive"
	);
	let generation = status.generation_id.context("active generation missing")?;
	let marker = prior_marker;
	let expected = ApiAuthority {
		version: 1,
		profile_id: profile.profile_id,
		authority_id: marker
			.as_ref()
			.map_or_else(Uuid::new_v4, |m| m.authority_id),
		generation_id: generation,
		filesystem: ArchiveIdentity::read(&archive.root, &archive.lock)?,
	};
	ensure!(
		marker.as_ref().is_none_or(|m| m == &expected) && !expected.authority_id.is_nil(),
		"existing API authority marker conflicts; explicit recovery required"
	);
	ensure!(
		status
			.authority_id
			.is_none_or(|id| id == expected.authority_id),
		"SQL/FS API authority differs"
	);
	if marker.is_none() {
		publish(
			&archive.root.join(AUTHORITY_MARKER),
			&bounded_json(&expected, 4096)?,
		)?;
	}
	write_port(
		db,
		"SELECT edda_commander.bind_api_authority($1::pg_catalog.text::pg_catalog.uuid,\
		$2::pg_catalog.text::pg_catalog.uuid,$3)",
		&[expected.authority_id.to_string(), generation.to_string()],
		&[serde_json::to_value(&expected.filesystem)?],
	)
	.await?;
	Ok(expected)
}
/// The archive of a commander while the server adds records to it.
///
/// It keeps the archive locked until it is dropped, so no other program can use it. It
/// stays small in memory however long the journal is.
///
/// All methods take the database connection of the server's only writer. See [the
/// steps](crate#receiving-records) in the crate documentation.
pub struct OnlineArchive {
	archive: OfflineArchive,
	profile: CommanderProfile,
	authority: ApiAuthority,
}

impl std::fmt::Debug for OnlineArchive {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("OnlineArchive").finish_non_exhaustive()
	}
}

/// What [`OnlineArchive::append`] has done so far, in this order.
///
/// A crash can happen between any two of these. If the new archive file is there
/// afterwards, [`OnlineArchive::recover`] finishes the batch. Otherwise it undoes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptStage {
	/// The [`ReceiptIntent`] is in the database.
	Prepared,
	/// The intent is also on the disk, beside the archive.
	IntentSynced,
	/// The records are on the disk, as a new file of the archive.
	RawSynced,
	/// The records are in the index, and count as received.
	SqlCommitted,
	/// The intent is deleted from the disk. Nothing is left to do.
	IntentCleared,
}
/// What one step of [`OnlineArchive::tick_with_records`] processed.
pub struct TickOutput {
	/// The records of this step, in the order of the stream: at most 256, with at most 4
	/// MiB of lines. Empty if there was nothing to do.
	pub records: Vec<StoredRecord>,
	/// The last record that the active checkpoint now contains, or 0 if there is none.
	pub processed_through: u64,
}

impl std::fmt::Debug for TickOutput {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TickOutput")
			.field("records", &self.records.len())
			.field("processed_through", &self.processed_through)
			.finish_non_exhaustive()
	}
}

impl OnlineArchive {
	/// Opens and locks the archive in `path` for the server.
	///
	/// `expected` is the authority from the server's settings. The connection also
	/// becomes the commander's only writer. Call [`recover`](Self::recover) next, since
	/// this does not look for an interrupted batch.
	///
	/// # Errors
	///
	/// Returns an error, for example, if
	///
	/// - `expected` differs from the authority in the archive or the database, or the
	///   folder is a copy,
	/// - another program uses the archive, or another connection writes for this
	///   commander,
	/// - this program does not support the parser version of the active generation,
	/// - PostgreSQL is set up in a way that can lose confirmed data, such as with `fsync`
	///   off.
	pub async fn open(db: &mut PgConnection, path: &Path, expected: &ApiAuthority) -> Result<Self> {
		ensure!(
			expected.version == 1 && !expected.authority_id.is_nil(),
			"unsupported API authority marker"
		);
		durable(db).await?;
		let value: Value = sqlx::query_scalar("SELECT edda_commander.ingest_profile()")
			.fetch_one(&mut *db)
			.await?;
		let profile: CommanderProfile = serde_json::from_value(value)?;
		profile.validate()?;
		let archive = OfflineArchive::open(path, &profile)?;
		ensure!(
			absent(&scratch_path(&archive.root.join(AUTHORITY_MARKER))?)?,
			"unfinished authority publication requires explicit recovery"
		);
		let marker: ApiAuthority = read_optional(&archive.root.join(AUTHORITY_MARKER), 4096)?
			.context("explicit prepare-api marker required")?;
		ensure!(
			&marker == expected && marker.profile_id == profile.profile_id,
			"API authority marker/profile mismatch"
		);
		marker.verify_archive(&archive.root, &archive.lock)?;
		let status = receipt_status(db).await?;
		ensure!(
			status.authority_id == Some(marker.authority_id)
				&& status.profile_id == marker.profile_id
				&& status.generation_id == Some(marker.generation_id),
			"SQL/FS authority binding differs"
		);
		ensure!(
			status.filesystem.as_ref() == Some(&marker.filesystem),
			"SQL/FS physical authority differs"
		);
		let context = crate::read_runtime_context(db, &profile.checkpoint)
			.await?
			.context("compatible active checkpoint required")?;
		edd_commander_state::require_supported_versions(
			context.checkpoint.parser_version(),
			edd_commander_state::REDUCER_VERSION,
		)?;
		attach_writer_session(db).await?;
		Ok(Self {
			archive,
			profile,
			authority: marker,
		})
	}
	/// The authority that the archive was opened with.
	#[must_use]
	pub fn authority(&self) -> &ApiAuthority {
		&self.authority
	}
	/// The profile of the commander.
	#[must_use]
	pub fn profile(&self) -> &CommanderProfile {
		&self.profile
	}
	fn verify_local(&self) -> Result<()> {
		self.authority
			.verify_archive(&self.archive.root, &self.archive.lock)?;
		for folder in ArtifactKind::ALL.map(ArtifactKind::folder) {
			let metadata = fs::symlink_metadata(self.archive.root.join(folder))?;
			ensure!(
				metadata.file_type().is_dir(),
				"raw artifact parent must remain a regular directory"
			);
			#[cfg(unix)]
			{
				use std::os::unix::fs::{MetadataExt, PermissionsExt};
				ensure!(
					metadata.dev() == self.authority.filesystem.root_device
						&& metadata.permissions().mode().trailing_zeros() >= 6,
					"raw artifact parent must remain private on the attested volume"
				);
			}
		}
		Ok(())
	}
	/// Unlocks the archive, and lets another connection write for the commander.
	///
	/// If this is dropped without `close`, the archive is unlocked, but the database
	/// connection stays the only writer until it ends.
	///
	/// # Errors
	///
	/// Returns an error if `db` is not the connection that writes, or if the query fails.
	pub async fn close(self, db: &mut PgConnection) -> Result<()> {
		let key = lock_key(&mut *db, WRITER_LOCK).await?;
		let released: bool = sqlx::query_scalar("SELECT pg_catalog.pg_advisory_unlock($1)")
			.bind(key)
			.fetch_one(db)
			.await?;
		ensure!(
			released,
			"commander writer session was not owned by this connection"
		);
		Ok(())
	}
	fn intent_path(&self) -> PathBuf {
		self.archive.root.join(INTENT)
	}
	fn artifact_path(&self, intent: &ReceiptIntent) -> PathBuf {
		self.archive
			.root
			.join(ArtifactKind::Batch.folder())
			.join(&intent.artifact.key)
	}
	fn clear(&self, intent: &ReceiptIntent) -> Result<()> {
		let actual: ReceiptIntent =
			read_optional(&self.intent_path(), 270_336)?.context("recovery intent disappeared")?;
		ensure!(
			serde_json::to_value(&actual)? == serde_json::to_value(intent)?,
			"recovery intent changed"
		);
		fs::remove_file(self.intent_path())?;
		File::open(&self.archive.root)?.sync_all()?;
		Ok(())
	}
	async fn commit(&self, db: &mut PgConnection, intent: &ReceiptIntent) -> Result<Value> {
		write_port(
			db,
			"SELECT edda_commander.commit_receipt($1::pg_catalog.text::pg_catalog.uuid,\
			$2::pg_catalog.text::pg_catalog.uuid)",
			&[
				self.authority.authority_id.to_string(),
				intent.token.to_string(),
			],
			&[],
		)
		.await
	}
	fn validate_raw(&self, intent: &ReceiptIntent) -> Result<()> {
		intent.validate()?;
		let (artifact, records) = self
			.archive
			.artifact(ArtifactKind::Batch, &intent.artifact.key)?;
		let metadata = records
			.iter()
			.enumerate()
			.map(|(i, r)| crate::record_metadata(r, u32::try_from(i)?))
			.collect::<Result<Vec<_>>>()?;
		ensure!(
			serde_json::to_value(artifact)? == serde_json::to_value(&intent.artifact)?
				&& serde_json::to_value(metadata)? == serde_json::to_value(&intent.records)?,
			"immutable pending raw artifact differs from receipt intent"
		);
		Ok(())
	}
	/// Finishes or undoes a batch that [`append`](Self::append) did not complete.
	///
	/// Call it after opening the archive, and after an error of `append`. The result is
	/// JSON, and its `status` is one of these:
	///
	/// - `clean`: there was nothing to do.
	/// - `recovered_committed` or `confirmed_committed`: the batch is stored. Treat both
	///   the same. They only tell whether this call had to finish it.
	/// - `aborted_unpublished`: the batch is not stored and is forgotten. The collector
	///   still has the records and must send them again.
	///
	/// # Errors
	///
	/// Returns an error if the database or the archive cannot be used, or if the traces
	/// of the batch contradict each other or were cut off while they were written. In the
	/// last case it changes nothing, and a person has to look at the archive.
	pub async fn recover(&self, db: &mut PgConnection) -> Result<Value> {
		self.verify_local()?;
		attach_writer_session(db).await?;
		let pending = receipt_status(db).await?.pending;
		let disk: Option<ReceiptIntent> = read_optional(&self.intent_path(), 270_336)?;
		ensure!(
			absent(&scratch_path(&self.intent_path())?)?,
			"unfinished metadata intent publication retained; explicit recovery required"
		);
		if let Some(pending) = pending {
			pending.validate()?;
			ensure!(
				disk.as_ref().is_none_or(
					|d| serde_json::to_value(d).ok() == serde_json::to_value(&pending).ok()
				),
				"SQL/FS recovery intents conflict"
			);
			if absent(&self.artifact_path(&pending))? {
				ensure!(
					absent(&scratch_path(&self.artifact_path(&pending))?)?,
					"unfinished raw artifact publication retained; explicit recovery \
					required"
				);
				write_port(
					db,
					"SELECT pg_catalog.jsonb_build_object('aborted',true,'result',\
					edda_commander.abort_receipt($1::pg_catalog.text::pg_catalog.uuid,\
					$2::pg_catalog.text::pg_catalog.uuid))",
					&[
						self.authority.authority_id.to_string(),
						pending.token.to_string(),
					],
					&[],
				)
				.await?;
				if disk.is_some() {
					self.clear(&pending)?;
				}
				return Ok(json!({"status":"aborted_unpublished","token":pending.token}));
			}
			self.validate_raw(&pending)?;
			self.commit(db, &pending).await?;
			if disk.is_some() {
				self.clear(&pending)?;
			}
			return Ok(json!({"status":"recovered_committed","token":pending.token}));
		}
		if let Some(disk) = disk {
			disk.validate()?;
			self.validate_raw(&disk)?;
			let outcome: Value = sqlx::query_scalar(
				"SELECT \
				edda_commander.receipt_outcome($1::pg_catalog.text::pg_catalog.uuid)",
			)
			.bind(disk.token.to_string())
			.fetch_one(&mut *db)
			.await?;
			ensure!(
				outcome == serde_json::to_value(&disk)?,
				"filesystem intent has no exact committed SQL receipt; recovery refused"
			);
			self.clear(&disk)?;
			return Ok(json!({"status":"confirmed_committed","token":disk.token}));
		}
		Ok(json!({"status":"clean"}))
	}
	/// Stores 1 to 256 new records in the archive and in the index.
	///
	/// When it returns, the records are safe and can be confirmed to the collector. Leave
	/// out records that [`lookup_receipts`] finds, since one that is known already makes
	/// the whole call fail. The records may leave gaps, and their lines may have up to 4
	/// MiB together.
	///
	/// The result is a JSON report, with the `token` of the [`ReceiptIntent`].
	///
	/// # Errors
	///
	/// Returns an error, for example, if there are no or too many records, if one is
	/// invalid or known already, if a limit of the profile would be exceeded, or if an
	/// earlier batch needs [`recover`](Self::recover).
	///
	/// If the disk or the database fails on the way, it is not certain whether the
	/// records are stored. Do not confirm any of them. Call `recover`, and look them up
	/// when the collector sends them again.
	pub async fn append(&self, db: &mut PgConnection, records: &[StoredRecord]) -> Result<Value> {
		self.append_with_hook(db, records, |_| Ok(())).await
	}
	/// Like [`tick_with_records`](Self::tick_with_records), but returns a JSON report.
	///
	/// It has the number of records in this step as `processed`, `processed_through`, and
	/// the [`ReceiptStatus`](crate::ReceiptStatus) afterwards as `receipt`. Call it again
	/// until `processed` is 0.
	///
	/// # Errors
	///
	/// Returns an error for the same reasons as `tick_with_records`.
	pub async fn tick(&self, db: &mut PgConnection) -> Result<Value> {
		let tick = self.tick_with_records(db).await?;
		Ok(json!({
			"processed":tick.records.len(),
			"processed_through":tick.processed_through.to_string(),
			"receipt":receipt_status(db).await?
		}))
	}
	/// Reads the next records after number `after` that the active checkpoint contains
	/// already.
	///
	/// This is for a copy of the journal that is kept elsewhere, such as a search index,
	/// and has fallen behind. The first value of the result is the last processed record.
	/// The second has at most 256 records, with at most 4 MiB of lines, and is empty if
	/// `after` is the last processed record.
	///
	/// # Errors
	///
	/// Returns an error, for example, if `after` is above the last processed record, if a
	/// file of the archive differs from the index, or if the authority changed.
	pub async fn read_processed_records(
		&self,
		db: &mut PgConnection,
		after: u64,
	) -> Result<(u64, Vec<StoredRecord>)> {
		self.verify_local()?;
		attach_writer_session(db).await?;
		let status = receipt_status(db).await?;
		ensure!(
			status.generation_id == Some(self.authority.generation_id)
				&& status.profile_id == self.authority.profile_id
				&& status.authority_id == Some(self.authority.authority_id),
			"secondary read model authority changed; restart/rebuild required"
		);
		let through = status.processed_through;
		ensure!(
			after <= through,
			"secondary index is ahead of active checkpoint"
		);
		if after == through {
			return Ok((through, Vec::new()));
		}
		let page = crate::raw_page(db, after, 256).await?;
		let mut cache: Option<(ArtifactDescriptor, Vec<StoredRecord>)> = None;
		let mut records = Vec::new();
		let mut cursor = after;
		for locator in &page {
			let seq: u64 = locator.sequence.parse()?;
			if seq > through {
				break;
			}
			let (kind, key) = (locator.artifact_kind, &locator.artifact_key);
			if cache
				.as_ref()
				.is_none_or(|(a, _)| a.kind != kind || a.key != *key)
			{
				cache = Some(self.archive.artifact(kind, key)?);
			}
			let (artifact, values) = cache.as_ref().context("raw artifact was not read")?;
			ensure!(
				artifact.sha256 == locator.artifact_sha256
					&& artifact.bytes == locator.artifact_bytes
					&& artifact.records == locator.artifact_records,
				"secondary read artifact differs"
			);
			let record = values
				.get(locator.record_index as usize)
				.context("raw slot outside artifact")?;
			let expected = crate::record_metadata(record, locator.record_index)?;
			ensure!(
				locator.matches(&expected)
					&& cursor.checked_add(1) == Some(record.record.sequence)
					&& seq == record.record.sequence,
				"secondary read prefix/metadata differs"
			);
			cursor = seq;
			records.push(record.clone());
		}
		ensure!(
			!records.is_empty(),
			"processed prefix cannot be resolved from canonical raw records"
		);
		let recheck = receipt_status(db).await?;
		ensure!(
			recheck.authority_id == status.authority_id
				&& recheck.profile_id == status.profile_id
				&& recheck.generation_id == status.generation_id
				&& recheck.processed_through == status.processed_through,
			"secondary read fence changed during page verification"
		);
		self.verify_local()?;
		Ok((through, records))
	}
	/// Moves the active checkpoint over the next records, and returns them.
	///
	/// One call takes at most 256 records and saves one checkpoint. If there is nothing
	/// new, it changes nothing. Records behind a gap have to wait.
	///
	/// # Errors
	///
	/// Returns an error, for example, if a file of the archive differs from the index, if
	/// the checkpoint would exceed the limits of the profile, or if the database fails.
	/// The records then stay unprocessed.
	///
	/// # Panics
	///
	/// Panics if the database returns a row with other types than expected.
	pub async fn tick_with_records(&self, db: &mut PgConnection) -> Result<TickOutput> {
		self.verify_local()?;
		attach_writer_session(db).await?;
		crate::advance_receipt(db, 256).await?;
		let mut checkpoint = crate::read_runtime_context(db, &self.profile.checkpoint)
			.await?
			.context("active checkpoint missing")?
			.checkpoint;
		let previous = checkpoint.processed_through();
		let mut processed_records = Vec::new();
		let page = crate::raw_page(db, previous, 256).await?;
		let mut cache: Option<(ArtifactDescriptor, Vec<StoredRecord>)> = None;
		let mut prefix = String::new();
		for locator in &page {
			let (kind, key) = (locator.artifact_kind, &locator.artifact_key);
			let cached = cache
				.take()
				.filter(|(a, _)| a.kind == kind && a.key == *key);
			let (artifact, records) = &*cache.insert(match cached {
				Some(cached) => cached,
				None => self.archive.artifact(kind, key)?,
			});
			ensure!(
				artifact.sha256 == locator.artifact_sha256
					&& artifact.bytes == locator.artifact_bytes
					&& artifact.records == locator.artifact_records,
				"immutable artifact checksum/count differs"
			);
			let record = records
				.get(locator.record_index as usize)
				.context("raw locator outside artifact")?;
			let expected = crate::record_metadata(record, locator.record_index)?;
			ensure!(
				locator.matches(&expected)
					&& previous <= checkpoint.processed_through()
					&& checkpoint.processed_through().checked_add(1)
						== Some(record.record.sequence),
				"raw locator/prefix differs"
			);
			let event = serde_json::from_str::<Value>(&record.record.raw_line).ok();
			checkpoint.advance(event.as_ref(), record);
			processed_records.push(record.clone());
			prefix.clone_from(&locator.prefix_sha256);
		}
		if !page.is_empty() {
			crate::save_runtime_checkpoint(
				db,
				self.authority.generation_id,
				previous,
				&prefix,
				&checkpoint,
				&self.profile.checkpoint,
			)
			.await?;
		}
		Ok(TickOutput {
			records: processed_records,
			processed_through: checkpoint.processed_through(),
		})
	}
	/// Like [`append`](Self::append), but calls `hook` after each [`ReceiptStage`].
	///
	/// This is for tests of a crash. If `hook` returns an error, the call stops there,
	/// and [`recover`](Self::recover) is needed.
	///
	/// # Errors
	///
	/// Returns an error if `hook` does, or for the same reasons as `append`.
	pub async fn append_with_hook<F>(
		&self,
		db: &mut PgConnection,
		records: &[StoredRecord],
		mut hook: F,
	) -> Result<Value>
	where
		F: FnMut(ReceiptStage) -> Result<()>,
	{
		self.verify_local()?;
		attach_writer_session(db).await?;
		ensure!(
			!records.is_empty() && records.len() <= 256,
			"online receipt requires1..256 records"
		);
		ensure!(
			absent(&self.intent_path())? && receipt_status(db).await?.pending.is_none(),
			"recover outstanding receipt before append"
		);
		let metadata = records
			.iter()
			.enumerate()
			.map(|(i, r)| crate::record_metadata(r, u32::try_from(i)?))
			.collect::<Result<Vec<_>>>()?;
		ensure!(
			records
				.iter()
				.map(|r| r.record.raw_line.len())
				.sum::<usize>()
				<= 4_194_304,
			"online receipt raw bytes exceed4MiB"
		);
		let bytes = bounded_json(
			&edd_journal_archive::batch_value(records)?,
			edd_journal_archive::MAX_ARTIFACT_BYTES.try_into()?,
		)?;
		let intent = ReceiptIntent {
			token: Uuid::new_v4(),
			artifact: ArtifactDescriptor {
				kind: ArtifactKind::Batch,
				key: format!("{}.json", Uuid::new_v4()),
				sha256: sha(&bytes),
				bytes: bytes.len() as u64,
				records: u32::try_from(records.len())?,
			},
			records: metadata,
		};
		intent.validate()?;
		write_port(
			db,
			"SELECT edda_commander.prepare_receipt($1::pg_catalog.text::pg_catalog.uuid,\
			$2::pg_catalog.text::pg_catalog.uuid,$3,$4)",
			&[
				self.authority.authority_id.to_string(),
				intent.token.to_string(),
			],
			&[
				serde_json::to_value(&intent.artifact)?,
				serde_json::to_value(&intent.records)?,
			],
		)
		.await?;
		hook(ReceiptStage::Prepared)?;
		publish(&self.intent_path(), &bounded_json(&intent, 270_336)?)?;
		hook(ReceiptStage::IntentSynced)?;
		publish(&self.artifact_path(&intent), &bytes)?;
		hook(ReceiptStage::RawSynced)?;
		let receipt = self.commit(db, &intent).await?;
		hook(ReceiptStage::SqlCommitted)?;
		self.clear(&intent)?;
		hook(ReceiptStage::IntentCleared)?;
		Ok(receipt)
	}
}
