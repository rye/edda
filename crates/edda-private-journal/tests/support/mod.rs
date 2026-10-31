#![allow(dead_code)]
//! Synthetic private archives and owned-child helpers shared by Rust proofs.
use anyhow::{Context, Result, ensure};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_private_journal::{Enrollment, StoredRecord};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::process::Command;

pub struct Temp(pub PathBuf);
impl Temp {
    pub fn new(label: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("edda-{label}-{}", uuid::Uuid::new_v4()));
        let mut directory = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)?;
    Ok(())
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
pub fn record(sequence: u64, event: Value) -> StoredRecord {
    raw_record(
        sequence,
        format!("{}\n", serde_json::to_string(&event).unwrap()),
    )
}
pub fn raw_record(sequence: u64, raw_line: String) -> StoredRecord {
    let file_id = "synthetic-private-journal".to_owned();
    let byte_offset = sequence * 4096;
    StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: now(),
    }
}
pub struct Archive {
    pub path: PathBuf,
    pub collector: String,
    pub stream: String,
}
impl Archive {
    pub fn new(root: &Path, name: &str, collector: &str, stream: &str) -> Result<Self> {
        let path = root.join(name);
        fs::create_dir(&path)?;
        fs::create_dir(path.join("records"))?;
        fs::create_dir(path.join("batches"))?;
        private_write(
            &path.join("enrollment.json"),
            &serde_json::to_vec(&Enrollment {
                collector_id: collector.into(),
                stream_id: stream.into(),
            })?,
        )?;
        Ok(Self {
            path,
            collector: collector.into(),
            stream: stream.into(),
        })
    }
    pub fn legacy_path(&self, sequence: u64) -> PathBuf {
        self.path
            .join("records")
            .join(format!("{sequence:020}.json"))
    }
    pub fn legacy(&self, value: &StoredRecord) -> Result<()> {
        private_write(
            &self.legacy_path(value.record.sequence),
            &serde_json::to_vec(value)?,
        )
    }
    pub fn batch(&self, records: &[StoredRecord]) -> Result<PathBuf> {
        let path = self
            .path
            .join("batches")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        private_write(
            &path,
            &serde_json::to_vec(&json!({"archive_version":1,"records":records}))?,
        )?;
        Ok(path)
    }
    pub fn hashes(&self) -> Result<BTreeMap<String, String>> {
        let mut paths = vec![self.path.join("enrollment.json")];
        for folder in ["records", "batches"] {
            for entry in fs::read_dir(self.path.join(folder))? {
                let path = entry?.path();
                if path.extension().is_some_and(|e| e == "json") {
                    paths.push(path);
                }
            }
        }
        paths
            .into_iter()
            .map(|path| {
                Ok((
                    path.strip_prefix(&self.path)?
                        .to_string_lossy()
                        .into_owned(),
                    format!("{:x}", Sha256::digest(fs::read(&path)?)),
                ))
            })
            .collect()
    }
}
pub async fn binary(name: &str) -> Result<PathBuf> {
    ensure!(
        [
            "edda-ingest-api",
            "edda-journal-projector",
            "edda-catalog-cli",
            "edda-broad-scan"
        ]
        .contains(&name),
        "unknown synthetic proof binary"
    );
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--offline",
                "--no-deps",
                "--format-version",
                "1",
            ])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(
        output.status.success(),
        "unable to read local Cargo target metadata"
    );
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let path = PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .context("Cargo target directory missing")?,
    )
    .join("debug")
    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        path.is_file(),
        "build sibling proof binaries first: cargo build -p edda-ingest-api -p edda-journal-projector -p edda-catalog-cli -p edda-importer --bins"
    );
    Ok(path)
}
pub async fn run(mut command: Command, success: bool) -> Result<std::process::Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .context("synthetic child deadline exceeded")??;
    ensure!(
        output.stdout.len() <= 65536 && output.stderr.len() <= 65536,
        "synthetic child output exceeded bound"
    );
    ensure!(
        output.status.success() == success,
        "synthetic child returned an unexpected exit status"
    );
    Ok(output)
}
