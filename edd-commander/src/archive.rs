//! Explicit offline bootstrap/replay with one bounded artifact cache. No raw
//! file is written, removed, renamed or imported into SQL by this workflow.
use crate::{
	ArtifactDescriptor, CommanderProfile, GenerationState, advance_receipt, index_artifact,
	raw_page, read_generation, read_profile, record_metadata, repository::sha, save_checkpoint,
};
use anyhow::{Context, Result, ensure};
use edd_commander_state::Checkpoint;
use edd_journal_archive::{ArtifactKind, DecodeMode, MAX_ARTIFACT_BYTES, StoredRecord};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use std::{
	fs::{self, File, OpenOptions},
	path::{Path, PathBuf},
	time::{Duration, Instant},
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
	collector_id: String,
	stream_id: String,
}
pub(crate) struct OfflineArchive {
	pub(crate) root: PathBuf,
	pub(crate) lock: File,
}
impl OfflineArchive {
	pub(crate) fn open(path: &Path, p: &CommanderProfile) -> Result<Self> {
		ensure!(
			fs::symlink_metadata(path)?.file_type().is_dir(),
			"offline raw archive must be a regular directory"
		);
		let root = fs::canonicalize(path)?;
		refuse_parser_upgrade(&root)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			ensure!(
				fs::metadata(&root)?.permissions().mode().trailing_zeros() >= 6,
				"offline raw archive requires private directory permissions"
			);
		}
		match fs::symlink_metadata(root.join(".restore-incomplete")) {
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
			Err(e) => return Err(e.into()),
			Ok(_) => anyhow::bail!("raw replay authority is an incomplete restore"),
		}
		for directory in ArtifactKind::ALL.map(ArtifactKind::folder) {
			ensure!(
				fs::symlink_metadata(root.join(directory))?
					.file_type()
					.is_dir(),
				"raw artifact directories must not be symlinks"
			);
		}
		let lock_path = root.join("store.lock");
		ensure!(
			fs::symlink_metadata(&lock_path)?.file_type().is_file(),
			"existing raw-store lock required"
		);
		let mut options = OpenOptions::new();
		options.read(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.custom_flags(libc::O_NOFOLLOW);
		}
		let lock = options.open(lock_path)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			ensure!(
				lock.metadata()?.nlink() == 1,
				"hard-linked raw store lock refused"
			);
		}
		lock.try_lock()
			.context("raw archive is active; offline bootstrap/rebuild refused")?;
		refuse_parser_upgrade(&root)?;
		let enrollment: Enrollment =
			serde_json::from_slice(&read_file(&root.join("enrollment.json"), 16384)?)?;
		ensure!(
			enrollment.collector_id == p.collector_id.as_str()
				&& enrollment.stream_id == p.stream_id,
			"archive enrollment differs from immutable commander profile"
		);
		Ok(Self { root, lock })
	}
	pub(crate) fn artifact(
		&self,
		kind: ArtifactKind,
		key: &str,
	) -> Result<(ArtifactDescriptor, Vec<StoredRecord>)> {
		ensure!(
			kind.is_valid_key(key),
			"invalid private raw artifact locator"
		);
		let directory = self.root.join(kind.folder());
		let metadata = fs::symlink_metadata(&directory)?;
		ensure!(
			metadata.file_type().is_dir(),
			"raw artifact parent changed or became a symlink"
		);
		#[cfg(unix)]
		{
			use std::os::unix::fs::{MetadataExt, PermissionsExt};
			ensure!(
				metadata.dev() == fs::symlink_metadata(&self.root)?.dev()
					&& metadata.permissions().mode().trailing_zeros() >= 6,
				"raw artifact parent must stay private on its bound filesystem"
			);
		}
		let path = directory.join(key);
		let bytes = read_file(&path, MAX_ARTIFACT_BYTES)?;
		let records = match kind {
			ArtifactKind::Legacy => vec![edd_journal_archive::decode_record(&bytes)?],
			ArtifactKind::Batch => {
				let batch = edd_journal_archive::decode_batch(&bytes, DecodeMode::Strict)?;
				ensure!(
					batch.archive_version == edd_journal_archive::ARCHIVE_VERSION,
					"unsupported raw archive batch version"
				);
				batch.records
			}
		};
		ensure!(
			!records.is_empty() && records.len() <= 256,
			"raw artifact record count exceeds bound"
		);
		let mut raw_bytes = 0usize;
		for (index, record) in records.iter().enumerate() {
			record_metadata(record, u32::try_from(index)?)?;
			raw_bytes = raw_bytes
				.checked_add(record.record.raw_line.len())
				.context("raw page byte overflow")?;
		}
		ensure!(
			raw_bytes <= 4 * 1024 * 1024,
			"raw artifact logical bytes exceed bounded replay unit"
		);
		if kind == ArtifactKind::Legacy {
			ensure!(
				key == format!("{:020}.json", records[0].record.sequence),
				"legacy raw artifact filename/sequence differs"
			);
		}
		Ok((
			ArtifactDescriptor {
				kind,
				key: key.into(),
				sha256: sha(&bytes),
				bytes: bytes.len() as u64,
				records: u32::try_from(records.len())?,
			},
			records,
		))
	}
}
fn refuse_parser_upgrade(root: &Path) -> Result<()> {
	for name in [
		".commander-upgrade-intent",
		".commander-upgrade-intent.pending",
		".commander-upgrade-authority.pending",
	] {
		ensure!(
			edd_files::entry_absent(&root.join(name))?,
			"parser authority upgrade must finish before opening the raw archive"
		);
	}
	Ok(())
}
pub(crate) fn read_file(path: &Path, max: u64) -> Result<Vec<u8>> {
	let metadata = fs::symlink_metadata(path)?;
	ensure!(
		metadata.file_type().is_file() && metadata.len() <= max,
		"raw archive input must be a bounded regular file"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		use std::os::unix::fs::PermissionsExt;
		ensure!(
			metadata.nlink() == 1 && metadata.permissions().mode().trailing_zeros() >= 6,
			"raw replay input must be private and not hard-linked"
		);
	}
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW);
	}
	let mut file = options.open(path)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let opened = file.metadata()?;
		ensure!(
			opened.nlink() == 1 && opened.ino() == metadata.ino() && opened.dev() == metadata.dev(),
			"raw replay input changed during open"
		);
	}
	let bytes = edd_journal_archive::read_bytes(&mut file, max)?;
	ensure!(
		bytes.len() as u64 <= max && bytes.len() as u64 == metadata.len(),
		"raw archive changed during bounded read"
	);
	Ok(bytes)
}
async fn replay_parser_version(db: &mut PgConnection, generation: uuid::Uuid) -> Result<u32> {
	let metadata = sqlx::query(
		"SELECT parser_version,reducer_version,state \
		FROM edda_commander.generation \
		WHERE id=$1::pg_catalog.text::pg_catalog.uuid",
	)
	.bind(generation.to_string())
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		metadata.try_get::<GenerationState, _>("state")? == GenerationState::Building,
		"offline rebuild requires an inactive generation"
	);
	let parser_version = u32::try_from(metadata.get::<i32, _>("parser_version"))?;
	ensure!(
		u32::try_from(metadata.get::<i32, _>("reducer_version"))?
			== edd_commander_state::REDUCER_VERSION,
		"trusted parser callback cannot supply unknown reducer semantics"
	);
	Ok(parser_version)
}

/// Indexes all files of an archive that exists already.
///
/// `path` is the archive folder. This runs while no program uses the archive, and locks
/// it. It only reads the files. Records that are in the index already count once, so it
/// can be repeated.
///
/// It works for at most `max_seconds`, 1 to 60, and then stops with an error. What it
/// indexed so far stays. The next call reads all files from the start again, but has less
/// to write. So if 60 seconds are not enough to read the whole archive, it cannot be
/// indexed.
///
/// The result is a JSON report, with the number of files and of new records.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the time runs out, or a limit of the profile is reached,
/// - the archive is in use, belongs to another collector or stream, or is a restored
///   backup that was not rebound,
/// - other users of the computer have access to the archive, or it contains an unexpected
///   file,
/// - a record is invalid or conflicts with one in the index.
pub async fn bootstrap_archive(
	db: &mut PgConnection,
	path: &Path,
	max_seconds: u32,
) -> Result<Value> {
	ensure!(
		(1..=60).contains(&max_seconds),
		"offline bootstrap requires finite 1..60 second work budget"
	);
	let started = Instant::now();
	let profile = read_profile(db).await?;
	let archive = OfflineArchive::open(path, &profile)?;
	bootstrap_locked(db, &archive, &profile, max_seconds, started, true).await
}
pub(crate) async fn bootstrap_locked(
	db: &mut PgConnection,
	archive: &OfflineArchive,
	profile: &CommanderProfile,
	max_seconds: u32,
	started: Instant,
	allow_legacy_scratch: bool,
) -> Result<Value> {
	sqlx::query("SELECT edda_commander.begin_bootstrap()")
		.execute(&mut *db)
		.await?;
	let mut files = 0u64;
	let mut bytes = 0u64;
	let mut indexed = 0u64;
	for kind in ArtifactKind::ALL {
		for entry in fs::read_dir(archive.root.join(kind.folder()))? {
			ensure!(
				started.elapsed() < Duration::from_secs(u64::from(max_seconds)),
				"offline bootstrap time budget exhausted; raw input and committed metadata preserved"
			);
			let entry = entry?;
			let name = entry
				.file_name()
				.into_string()
				.map_err(|_not_utf8| anyhow::anyhow!("non-UTF8 raw artifact name"))?;
			// Uncommitted atomic-write scratch is never replay input; do not delete it.
			if name.starts_with('.') && name.strip_suffix(".tmp").is_some() {
				ensure!(
					allow_legacy_scratch,
					"unpublished legacy raw scratch must be reviewed before API authority preparation"
				);
				continue;
			}
			ensure!(
				kind.is_valid_key(&name),
				"unexpected file in raw archive artifact directory"
			);
			files += 1;
			ensure!(
				files <= u64::from(profile.max_artifacts),
				"raw artifact inventory capacity reached"
			);
			let (artifact, records) = archive.artifact(kind, &name)?;
			bytes = bytes
				.checked_add(artifact.bytes)
				.context("archive byte overflow")?;
			ensure!(
				bytes <= profile.max_archive_bytes,
				"raw archive byte capacity reached"
			);
			let metadata = records
				.iter()
				.enumerate()
				.map(|(i, r)| record_metadata(r, u32::try_from(i)?))
				.collect::<Result<Vec<_>>>()?;
			indexed += index_artifact(db, &artifact, &metadata).await?.indexed;
		}
	}
	loop {
		ensure!(
			started.elapsed() < Duration::from_secs(u64::from(max_seconds)),
			"bootstrap receipt-prefix budget exhausted; restart safely"
		);
		if advance_receipt(db, 256).await?.advanced == 0 {
			break;
		}
	}
	sqlx::query("SELECT edda_commander.finish_bootstrap($1,$2)")
		.bind(i64::try_from(files)?)
		.bind(i64::try_from(bytes)?)
		.execute(db)
		.await?;
	Ok(json!({
		"status":"indexed_offline",
		"artifacts":files,
		"archive_bytes":bytes,
		"new_indexed_records":indexed,
		"raw_content_copied":false,
		"default_api_activated":false
	}))
}
/// Moves a generation that is being built through the archive, to the end of the received
/// records.
///
/// It begins at the generation's checkpoint, or at the first record if there is none. The
/// archive is locked meanwhile, but not changed, and neither is the active generation. A
/// line that is not JSON counts as processed, but changes nothing in the commander's
/// state.
///
/// It works for at most `max_seconds`, 1 to 60, and then stops with an error. It saves a
/// checkpoint at least every 256 records, so repeated calls get to the end.
///
/// The result is a JSON report, with `replayed_records` and `processed_through`.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the time runs out,
/// - the generation does not exist or is not being built, or this program does not
///   support its versions,
/// - the archive cannot be used, as for [`bootstrap_archive`],
/// - a file of the archive differs from the index,
/// - the checkpoint exceeds the limits of the profile.
pub async fn replay_generation(
	db: &mut PgConnection,
	path: &Path,
	generation: uuid::Uuid,
	max_seconds: u32,
) -> Result<Value> {
	let version = sqlx::query(
		"SELECT parser_version,reducer_version \
		FROM edda_commander.generation \
		WHERE id=$1::pg_catalog.text::pg_catalog.uuid",
	)
	.bind(generation.to_string())
	.fetch_one(&mut *db)
	.await?;
	edd_commander_state::require_supported_versions(
		u32::try_from(version.get::<i32, _>("parser_version"))?,
		u32::try_from(version.get::<i32, _>("reducer_version"))?,
	)?;
	replay_generation_with(db, path, generation, max_seconds, |raw| {
		Ok(serde_json::from_str(&raw.record.raw_line).ok())
	})
	.await
}
/// Like [`replay_generation`], but `parse` turns each record into the event that changes
/// the state.
///
/// `parse` returns the journal line as JSON, or `None` if it cannot be read. If it
/// returns an error, the replay stops at the last saved checkpoint. The parser version of
/// the generation is not checked. So this can also build a generation for a parser that
/// this program does not have.
///
/// # Errors
///
/// Returns an error if `parse` does, if this program does not support the reducer
/// version, or for the other reasons of `replay_generation`.
///
/// # Panics
///
/// Panics if the database returns a row with other types than expected.
pub async fn replay_generation_with<F>(
	db: &mut PgConnection,
	path: &Path,
	generation: uuid::Uuid,
	max_seconds: u32,
	mut parse: F,
) -> Result<Value>
where
	F: FnMut(&StoredRecord) -> Result<Option<Value>>,
{
	ensure!(
		(1..=60).contains(&max_seconds),
		"offline replay requires finite 1..60 second work budget"
	);
	let started = Instant::now();
	let profile = read_profile(db).await?;
	let archive = OfflineArchive::open(path, &profile)?;
	let parser_version = replay_parser_version(db, generation).await?;
	let mut checkpoint = read_generation(db, generation)
		.await?
		.map_or_else(|| Checkpoint::new(parser_version), |c| c.checkpoint);
	let mut cache: Option<(ArtifactDescriptor, Vec<StoredRecord>)> = None;
	let mut replayed = 0u64;
	loop {
		ensure!(
			started.elapsed() < Duration::from_secs(u64::from(max_seconds)),
			"offline replay time budget exhausted; inactive checkpoint preserved"
		);
		let page = raw_page(db, checkpoint.processed_through(), 256).await?;
		if page.is_empty() {
			if checkpoint.processed_through() == 0 {
				save_checkpoint(
					db,
					generation,
					0,
					&"0".repeat(64),
					&checkpoint,
					&profile.checkpoint,
				)
				.await?;
			}
			break;
		}
		let previous = checkpoint.processed_through();
		let mut prefix = String::new();
		for locator in page {
			let cached = cache.take().filter(|(a, _)| {
				a.kind == locator.artifact_kind
					&& a.key == locator.artifact_key
					&& a.sha256 == locator.artifact_sha256
			});
			let (artifact, records) = &*cache.insert(match cached {
				Some(cached) => cached,
				None => archive.artifact(locator.artifact_kind, &locator.artifact_key)?,
			});
			ensure!(
				artifact.sha256 == locator.artifact_sha256
					&& artifact.bytes == locator.artifact_bytes
					&& artifact.records == locator.artifact_records,
				"immutable raw artifact hash/count changed; replay refused"
			);
			let record = records
				.get(locator.record_index as usize)
				.context("raw record locator is outside artifact")?;
			let expected = record_metadata(record, locator.record_index)?;
			ensure!(
				locator.matches(&expected)
					&& record.record.sequence == checkpoint.processed_through() + 1,
				"immutable raw locator/content/prefix proof differs"
			);
			checkpoint.advance(parse(record)?.as_ref(), record);
			prefix = locator.prefix_sha256;
			replayed += 1;
		}
		save_checkpoint(
			db,
			generation,
			previous,
			&prefix,
			&checkpoint,
			&profile.checkpoint,
		)
		.await?;
	}
	Ok(json!({
		"status":"replayed_inactive",
		"generation_id":generation,
		"replayed_records":replayed,
		"processed_through":checkpoint.processed_through().to_string(),
		"default_api_activated":false
	}))
}
