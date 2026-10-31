//! Explicit offline bootstrap/replay with one bounded artifact cache. No raw
//! file is written, removed, renamed or imported into SQL by this workflow.
use crate::repository::sha;
use crate::{
    ArtifactDescriptor, CommanderProfile, Projection, StoredRecord, advance_receipt,
    index_artifact, raw_page, read_generation, read_profile, record_metadata, save_projection,
};
use anyhow::{Context, Result, ensure};
use edda_journal_archive::{DecodeMode, MAX_ARTIFACT_BYTES};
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
    pub(crate) _lock: File,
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
                fs::metadata(&root)?.permissions().mode() & 0o077 == 0,
                "offline raw archive requires private directory permissions"
            );
        }
        match fs::symlink_metadata(root.join(".restore-incomplete")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => anyhow::bail!("raw replay authority is an incomplete restore"),
        }
        for directory in ["records", "batches"] {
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
        Ok(Self { root, _lock: lock })
    }
    pub(crate) fn artifact(
        &self,
        kind: &str,
        key: &str,
    ) -> Result<(ArtifactDescriptor, Vec<StoredRecord>)> {
        let folder = match kind {
            "legacy" => "records",
            "batch" => "batches",
            _ => anyhow::bail!("unsupported raw artifact kind"),
        };
        ensure!(valid_key(kind, key), "invalid private raw artifact locator");
        let directory = self.root.join(folder);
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
                    && metadata.permissions().mode() & 0o077 == 0,
                "raw artifact parent must stay private on its bound filesystem"
            );
        }
        let path = directory.join(key);
        let bytes = read_file(&path, MAX_ARTIFACT_BYTES)?;
        let records = if kind == "legacy" {
            vec![edda_journal_archive::decode_record(&bytes)?]
        } else {
            let batch = edda_journal_archive::decode_batch(&bytes, DecodeMode::Strict)?;
            ensure!(
                batch.archive_version == edda_journal_archive::ARCHIVE_VERSION,
                "unsupported raw archive batch version"
            );
            batch.records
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
        if kind == "legacy" {
            ensure!(
                key == format!("{:020}.json", records[0].record.sequence),
                "legacy raw artifact filename/sequence differs"
            );
        }
        Ok((
            ArtifactDescriptor {
                kind: kind.into(),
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
            edda_files::entry_absent(&root.join(name))?,
            "parser authority upgrade must finish before opening the raw archive"
        );
    }
    Ok(())
}
pub(crate) fn valid_key(kind: &str, key: &str) -> bool {
    edda_journal_archive::valid_artifact_key(kind, key)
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
            metadata.nlink() == 1 && metadata.permissions().mode() & 0o077 == 0,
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
    let bytes = edda_journal_archive::read_bytes(&mut file, max)?;
    ensure!(
        bytes.len() as u64 <= max && bytes.len() as u64 == metadata.len(),
        "raw archive changed during bounded read"
    );
    Ok(bytes)
}
/// Restart resumes idempotently from the archive's beginning. Memory is one
/// artifact and one locator page; no history-sized map/Vec is constructed.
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
    for (folder, kind) in [("records", "legacy"), ("batches", "batch")] {
        for entry in fs::read_dir(archive.root.join(folder))? {
            ensure!(
                started.elapsed() < Duration::from_secs(u64::from(max_seconds)),
                "offline bootstrap time budget exhausted; raw input and committed metadata preserved"
            );
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF8 raw artifact name"))?;
            // Uncommitted atomic-write scratch is never replay input; do not delete it.
            if name.starts_with('.') && name.ends_with(".tmp") {
                ensure!(
                    allow_legacy_scratch,
                    "unpublished legacy raw scratch must be reviewed before API authority preparation"
                );
                continue;
            }
            ensure!(
                valid_key(kind, &name),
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
                .map(|(i, r)| record_metadata(r, i as u32))
                .collect::<Result<Vec<_>>>()?;
            let receipt = index_artifact(db, &artifact, &metadata).await?;
            indexed += receipt["indexed"]
                .as_u64()
                .context("invalid metadata index receipt")?;
        }
    }
    loop {
        ensure!(
            started.elapsed() < Duration::from_secs(u64::from(max_seconds)),
            "bootstrap receipt-prefix budget exhausted; restart safely"
        );
        if advance_receipt(db, 256).await?["advanced"] == 0 {
            break;
        }
    }
    sqlx::query("SELECT edda_commander.finish_bootstrap($1,$2)")
        .bind(i64::try_from(files)?)
        .bind(i64::try_from(bytes)?)
        .execute(db)
        .await?;
    Ok(
        json!({"status":"indexed_offline","artifacts":files,"archive_bytes":bytes,"new_indexed_records":indexed,"raw_content_copied":false,"default_api_activated":false}),
    )
}
#[derive(Deserialize)]
struct Locator {
    sequence: String,
    event_id: String,
    file_id_hex: String,
    byte_offset: String,
    received_at_unix: String,
    raw_bytes: u32,
    record_sha256: String,
    record_index: u32,
    artifact_kind: String,
    artifact_key: String,
    prefix_sha256: String,
    artifact_sha256: String,
    artifact_bytes: u64,
    artifact_records: u32,
}
/// Build/restart an inactive generation. The supplied trusted parser callback
/// enables corrected-parser tests without mutating the active state or raw facts.
pub async fn replay_generation(
    db: &mut PgConnection,
    path: &Path,
    generation: uuid::Uuid,
    max_seconds: u32,
) -> Result<Value> {
    let version=sqlx::query("SELECT parser_version,reducer_version FROM edda_commander.generation WHERE id=$1::pg_catalog.text::pg_catalog.uuid").bind(generation.to_string()).fetch_one(&mut *db).await?;
    crate::require_supported_versions(
        u32::try_from(version.get::<i32, _>("parser_version"))?,
        u32::try_from(version.get::<i32, _>("reducer_version"))?,
    )?;
    replay_generation_with(db, path, generation, max_seconds, |raw| {
        Ok(serde_json::from_str(&raw.record.raw_line).ok())
    })
    .await
}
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
    let metadata = sqlx::query(
        "SELECT parser_version,reducer_version,state FROM edda_commander.generation WHERE id=$1::pg_catalog.text::pg_catalog.uuid",
    )
    .bind(generation.to_string())
    .fetch_one(&mut *db)
    .await?;
    ensure!(
        metadata.get::<String, _>("state") == "building",
        "offline rebuild requires an inactive generation"
    );
    let parser_version = u32::try_from(metadata.get::<i32, _>("parser_version"))?;
    ensure!(
        u32::try_from(metadata.get::<i32, _>("reducer_version"))? == crate::REDUCER_VERSION,
        "trusted parser callback cannot supply unknown reducer semantics"
    );
    let mut projection = read_generation(db, generation)
        .await?
        .map(|c| c.projection)
        .unwrap_or_else(|| Projection {
            parser_version,
            ..Default::default()
        });
    let mut cache: Option<(ArtifactDescriptor, Vec<StoredRecord>)> = None;
    let mut replayed = 0u64;
    loop {
        ensure!(
            started.elapsed() < Duration::from_secs(u64::from(max_seconds)),
            "offline replay time budget exhausted; inactive checkpoint preserved"
        );
        let page: Vec<Locator> =
            serde_json::from_value(raw_page(db, projection.processed_through, 256).await?)?;
        if page.is_empty() {
            if projection.processed_through == 0 {
                save_projection(
                    db,
                    generation,
                    0,
                    &"0".repeat(64),
                    &projection,
                    &profile.checkpoint,
                )
                .await?;
            }
            break;
        }
        let previous = projection.processed_through;
        let mut prefix = String::new();
        for locator in page {
            if cache.as_ref().is_none_or(|(a, _)| {
                a.kind != locator.artifact_kind
                    || a.key != locator.artifact_key
                    || a.sha256 != locator.artifact_sha256
            }) {
                cache = Some(archive.artifact(&locator.artifact_kind, &locator.artifact_key)?);
            }
            let (artifact, records) = cache.as_ref().unwrap();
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
                expected.sequence == locator.sequence
                    && expected.event_id == locator.event_id
                    && expected.file_id_hex == locator.file_id_hex
                    && expected.byte_offset == locator.byte_offset
                    && expected.received_at_unix == locator.received_at_unix
                    && expected.raw_bytes == locator.raw_bytes
                    && expected.record_sha256 == locator.record_sha256
                    && record.record.sequence == projection.processed_through + 1,
                "immutable raw locator/content/prefix proof differs"
            );
            if let Some(parsed) = parse(record)? {
                projection.apply_parsed(&parsed, record);
            } else {
                projection.malformed_record();
            }
            projection.processed_through = record.record.sequence;
            prefix = locator.prefix_sha256;
            replayed += 1;
        }
        save_projection(
            db,
            generation,
            previous,
            &prefix,
            &projection,
            &profile.checkpoint,
        )
        .await?;
    }
    Ok(
        json!({"status":"replayed_inactive","generation_id":generation,"replayed_records":replayed,"processed_through":projection.processed_through.to_string(),"default_api_activated":false}),
    )
}
