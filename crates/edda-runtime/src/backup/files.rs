use super::{BackupLimits, Entry};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Advisory physical samples, never a quota or a claim that all WAL/index-build
/// growth is measurable from compressed dump size.
pub(super) fn space_preflight(
    parent: &Path,
    database: Option<(&Path, u64)>,
    limits: &BackupLimits,
) -> Result<()> {
    directory(parent)?;
    let parent = fs::canonicalize(parent)?;
    let scratch = limits
        .max_dump_bytes
        .checked_add(limits.max_archive_bytes)
        .and_then(|v| v.checked_add(9 * 1024 * 1024))
        .and_then(|v| v.checked_add(limits.min_free_bytes))
        .context("backup headroom overflow")?;
    let mut same_volume = 0u64;
    if let Some((pg, bytes)) = database {
        let pg = fs::canonicalize(pg)?;
        directory(&pg)?;
        let wal = fs::symlink_metadata(pg.join("pg_wal"))?;
        ensure!(
            wal.file_type().is_dir(),
            "external WAL volume is outside restore headroom accounting"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                wal.dev() == fs::metadata(&pg)?.dev(),
                "separate WAL volume is outside restore headroom accounting"
            );
        }
        let expansion = bytes
            .checked_mul(u64::from(limits.restore_growth_factor))
            .and_then(|v| v.checked_add(limits.min_free_bytes))
            .context("restore database headroom overflow")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if fs::metadata(&parent)?.dev() == fs::metadata(&pg)?.dev() {
                same_volume = expansion;
            } else {
                ensure!(
                    fs2::available_space(pg).context("unknown PostgreSQL volume headroom")?
                        >= expansion,
                    "insufficient PostgreSQL restore headroom"
                );
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (pg, expansion);
            anyhow::bail!("restore volume identity is not implemented on this platform");
        }
    }
    let needed = scratch
        .checked_add(same_volume)
        .context("combined restore headroom overflow")?;
    ensure!(
        fs2::available_space(parent).context("unknown backup filesystem headroom")? >= needed,
        "insufficient backup/restore filesystem headroom"
    );
    Ok(())
}

pub(super) fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}
pub(super) fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).read(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}
pub(super) fn directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.file_type().is_dir(),
        "backup directory must be a regular directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "backup directories require private permissions"
        );
    }
    Ok(())
}
pub(super) fn regular(path: &Path, max: u64) -> Result<u64> {
    Ok(regular_metadata(path, max)?.len())
}
fn regular_metadata(path: &Path, max: u64) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.file_type().is_file() && meta.len() <= max,
        "backup input is not a bounded regular file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "hard-linked backup input refused");
    }
    Ok(meta)
}
pub(super) fn open_regular(path: &Path, max: u64) -> Result<File> {
    let before = regular_metadata(path, max)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    ensure!(
        opened.is_file() && opened.len() == before.len(),
        "backup input changed during open"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            opened.dev() == before.dev() && opened.ino() == before.ino() && opened.nlink() == 1,
            "backup input identity changed during open"
        );
    }
    Ok(file)
}
pub(super) fn hash(path: &Path, max: u64) -> Result<(u64, String)> {
    let mut file = open_regular(path, max)?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).context("backup size overflow")?;
        ensure!(size <= max, "backup input grew beyond bound");
        hash.update(&buffer[..n]);
    }
    Ok((size, format!("{:x}", hash.finalize())))
}
pub(super) fn copy(source: &Path, target: &Path, max: u64) -> Result<Entry> {
    let mut input = open_regular(source, max)?;
    let mut output = private_file(target)?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0u8; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ensure!(size <= max, "backup input grew beyond bound");
        output.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
    }
    output.sync_all()?;
    Ok(Entry {
        path: String::new(),
        bytes: size,
        sha256: format!("{:x}", hash.finalize()),
    })
}
pub(super) fn sync(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    Ok(())
}
pub(super) fn absent(path: &Path) -> Result<bool> {
    Ok(edda_files::entry_absent(path)?)
}
/// Atomic exclusive publication; even a dangling symlink or an entry created
/// after validation must remain untouched.
pub(super) fn publish(source: &Path, target: &Path) -> Result<()> {
    edda_files::publish_new(source, target).context("exclusive backup publication refused")
}
pub(super) fn valid_path(value: &str) -> bool {
    if matches!(
        value,
        "enrollment.json" | "processing.jsonl" | ".commander-authority"
    ) {
        return true;
    }
    let Some((folder, name)) = value.split_once('/') else {
        return false;
    };
    match folder {
        "companion" => {
            edda_journal_protocol::valid_companion_name(name)
                || name
                    .strip_prefix("market-history/")
                    .is_some_and(super::companion::valid_market_name)
        }
        "records" => {
            name.len() == 25
                && name.ends_with(".json")
                && name[..20].bytes().all(|c| c.is_ascii_digit())
        }
        "batches" => name
            .strip_suffix(".json")
            .is_some_and(|stem| stem.len() == 36 && uuid::Uuid::parse_str(stem).is_ok()),
        _ => false,
    }
}
pub(super) fn paths(root: &Path, limits: &BackupLimits) -> Result<Vec<String>> {
    paths_with_authority(root, limits, false)
}
pub(super) fn paths_with_authority(
    root: &Path,
    limits: &BackupLimits,
    authority: bool,
) -> Result<Vec<String>> {
    paths_inner(root, limits, false, authority)
}
fn paths_inner(
    root: &Path,
    limits: &BackupLimits,
    marked: bool,
    authority: bool,
) -> Result<Vec<String>> {
    directory(root)?;
    let mut paths = vec![];
    let mut total = 0u64;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("non-UTF8 archive entry refused"))?;
        if name == "store.lock" {
            regular(&entry.path(), 0)?;
            continue;
        }
        if marked && name == ".restore-incomplete" {
            regular(&entry.path(), 128)?;
            continue;
        }
        if matches!(name.as_str(), "records" | "batches" | "companion") {
            directory(&entry.path())?;
            for (index, file) in fs::read_dir(entry.path())?.enumerate() {
                ensure!(
                    name != "companion" || index < 65,
                    "companion file count exceeds bound"
                );
                let file = file?;
                let name = file
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("non-UTF8 archive entry refused"))?;
                let relative = format!("{}/{name}", entry.file_name().to_str().unwrap());
                if relative == "companion/market-history" {
                    directory(&file.path())?;
                    for (index, history) in fs::read_dir(file.path())?.enumerate() {
                        ensure!(index < 4096, "retained market file count exceeds bound");
                        let history = history?;
                        let name = history
                            .file_name()
                            .into_string()
                            .map_err(|_| anyhow::anyhow!("invalid retained market filename"))?;
                        let relative = format!("companion/market-history/{name}");
                        ensure!(
                            valid_path(&relative),
                            "unexpected retained market entry refused"
                        );
                        total += regular(&history.path(), limits.max_file_bytes)?;
                        ensure!(
                            total <= limits.max_archive_bytes
                                && paths.len() < limits.max_files as usize,
                            "archive byte/file bound exceeded"
                        );
                        paths.push(relative);
                    }
                    continue;
                }
                ensure!(valid_path(&relative), "unexpected archive file refused");
                total += regular(&file.path(), limits.max_file_bytes)?;
                ensure!(
                    total <= limits.max_archive_bytes,
                    "raw archive byte bound exceeded"
                );
                ensure!(
                    paths.len() < limits.max_files as usize,
                    "archive file count exceeds bound"
                );
                paths.push(relative);
            }
        } else {
            if name == ".commander-authority" {
                ensure!(
                    authority,
                    "commander authority requires the explicit SQL backup profile"
                );
                regular(&entry.path(), 4096)?;
            }
            ensure!(valid_path(&name), "unexpected archive root entry refused");
            total += regular(&entry.path(), limits.max_file_bytes)?;
            ensure!(
                total <= limits.max_archive_bytes,
                "raw archive byte bound exceeded"
            );
            ensure!(
                paths.len() < limits.max_files as usize,
                "archive file count exceeds bound"
            );
            paths.push(name);
        }
    }
    ensure!(
        paths.iter().any(|p| p == "enrollment.json"),
        "enrolled raw archive required"
    );
    ensure!(
        paths.iter().any(|p| p == ".commander-authority") == authority,
        "raw authority layout differs from explicit backup profile"
    );
    paths.sort();
    Ok(paths)
}
pub(super) fn copy_archive(
    root: &Path,
    target: &Path,
    limits: &BackupLimits,
) -> Result<Vec<Entry>> {
    copy_archive_with_authority(root, target, limits, false)
}
pub(super) fn copy_archive_with_authority(
    root: &Path,
    target: &Path,
    limits: &BackupLimits,
    authority: bool,
) -> Result<Vec<Entry>> {
    private_dir(target)?;
    private_dir(&target.join("records"))?;
    private_dir(&target.join("batches"))?;
    if !absent(&root.join("companion"))? {
        directory(&root.join("companion"))?;
        private_dir(&target.join("companion"))?;
        if !absent(&root.join("companion/market-history"))? {
            directory(&root.join("companion/market-history"))?;
            private_dir(&target.join("companion/market-history"))?;
        }
    }
    let mut entries = vec![];
    let mut total = 0u64;
    for path in paths_with_authority(root, limits, authority)? {
        let mut entry = copy(
            &root.join(&path),
            &target.join(&path),
            limits.max_file_bytes,
        )?;
        entry.path = path;
        total += entry.bytes;
        ensure!(
            total <= limits.max_archive_bytes,
            "raw archive byte bound exceeded"
        );
        entries.push(entry);
    }
    sync(&target.join("records"))?;
    sync(&target.join("batches"))?;
    if !absent(&target.join("companion"))? {
        if !absent(&target.join("companion/market-history"))? {
            sync(&target.join("companion/market-history"))?;
        }
        sync(&target.join("companion"))?;
    }
    sync(target)?;
    Ok(entries)
}
pub(super) fn verify_archive(root: &Path, entries: &[Entry], limits: &BackupLimits) -> Result<()> {
    verify_archive_with_authority(root, entries, limits, false)
}
pub(super) fn verify_archive_with_authority(
    root: &Path,
    entries: &[Entry],
    limits: &BackupLimits,
    authority: bool,
) -> Result<()> {
    verify_archive_inner(root, entries, limits, false, authority)
}
pub(super) fn verify_marked_archive(
    root: &Path,
    entries: &[Entry],
    limits: &BackupLimits,
) -> Result<()> {
    verify_marked_archive_with_authority(root, entries, limits, false)
}
pub(super) fn verify_marked_archive_with_authority(
    root: &Path,
    entries: &[Entry],
    limits: &BackupLimits,
    authority: bool,
) -> Result<()> {
    verify_archive_inner(root, entries, limits, true, authority)
}
fn verify_archive_inner(
    root: &Path,
    entries: &[Entry],
    limits: &BackupLimits,
    marked: bool,
    authority: bool,
) -> Result<()> {
    let paths = paths_inner(root, limits, marked, authority)?;
    ensure!(
        paths
            == entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>(),
        "archive membership changed"
    );
    let mut total = 0u64;
    for entry in entries {
        ensure!(valid_path(&entry.path), "unsafe archive path");
        let (bytes, sha) = hash(&root.join(&entry.path), limits.max_file_bytes)?;
        ensure!(
            bytes == entry.bytes && sha == entry.sha256,
            "archive bytes changed or corrupt"
        );
        total += bytes;
        ensure!(
            total <= limits.max_archive_bytes,
            "raw archive byte bound exceeded"
        );
    }
    Ok(())
}
pub(super) struct Temp {
    pub path: PathBuf,
    pub keep: bool,
}
impl Temp {
    pub fn new(parent: &Path) -> Result<Self> {
        directory(parent)?;
        let path = parent.join(format!(".edda-backup-{}.tmp", uuid::Uuid::new_v4()));
        private_dir(&path)?;
        Ok(Self { path, keep: false })
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclusive_publication_preserves_an_empty_target_created_after_check() {
        let path = std::env::temp_dir().join(format!(
            "edda-backup-publish-proof-{}",
            uuid::Uuid::new_v4()
        ));
        private_dir(&path).unwrap();
        let _owned = Temp {
            path: path.clone(),
            keep: false,
        };
        let source = path.join("source");
        let target = path.join("target");
        private_dir(&source).unwrap();
        private_file(&source.join("source-only")).unwrap();
        assert!(absent(&target).unwrap());
        private_dir(&target).unwrap();
        assert!(publish(&source, &target).is_err());
        assert!(source.join("source-only").exists() && !target.join("source-only").exists());
        let fresh = path.join("fresh");
        publish(&source, &fresh).unwrap();
        assert!(fresh.join("source-only").exists() && !source.exists());
        #[cfg(unix)]
        {
            let link = path.join("dangling");
            std::os::unix::fs::symlink(path.join("missing"), &link).unwrap();
            assert!(!absent(&link).unwrap());
        }
    }
}
