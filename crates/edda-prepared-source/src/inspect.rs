use crate::{
    JsonlReader, MAX_PREPARED_BYTES, MAX_RECORD_BYTES, read_manifest_with_check,
    sha256_hex as digest,
};
use anyhow::{Context, Result, ensure};
use edda_domain::{RegionalSystem, SystemAddress};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct PreparedSource {
    id: String,
    directory: PathBuf,
    bytes: u64,
    systems: Vec<SystemAddress>,
    bodies: u64,
    revision: i32,
    manifest: Value,
    manifest_hash: String,
    scopes: Vec<(SystemAddress, &'static str, Option<String>, i64)>,
}
fn source_time(
    value: Option<&str>,
    provider: &str,
) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
    value
        .map(|s| {
            chrono::DateTime::parse_from_rfc3339(s)
                .map(|t| t.to_utc())
                .or_else(|error| {
                    // EDSM's documented UTC format also occurs in existing extracts:
                    // https://www.edsm.net/en_GB/api-v1
                    if provider == "edsm" {
                        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
                            .map(|t| t.and_utc())
                    } else {
                        Err(error)
                    }
                })
                .context("invalid public observation timestamp")
        })
        .transpose()
}
impl PreparedSource {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn systems(&self) -> &[SystemAddress] {
        &self.systems
    }
    pub fn bodies(&self) -> u64 {
        self.bodies
    }
    pub fn normalizer_revision(&self) -> i32 {
        self.revision
    }
    /// Private operational metadata; public projection filtering belongs to the catalog.
    pub fn manifest(&self) -> &Value {
        &self.manifest
    }
    pub fn manifest_hash(&self) -> &str {
        &self.manifest_hash
    }
    pub fn scopes(&self) -> &[(SystemAddress, &'static str, Option<String>, i64)] {
        &self.scopes
    }
    /// Verify EOF, checksums, counts and finite budgets before registering bytes.
    /// No downloads, gzip seeking, directory writes or unbounded source traversal.
    pub fn inspect(directory: &Path) -> Result<Self> {
        Self::inspect_with_check(directory, || Ok(()))
    }
    /// Cooperative application deadline/cancellation check around bounded IO and
    /// row/body processing. An already blocked OS read cannot be preempted.
    pub fn inspect_with_check(directory: &Path, check: impl Fn() -> Result<()>) -> Result<Self> {
        check()?;
        let directory = directory.canonicalize()?;
        ensure!(
            directory
                .join("manifest.json")
                .symlink_metadata()?
                .is_file()
                && directory
                    .join("systems.jsonl")
                    .symlink_metadata()?
                    .is_file(),
            "prepared source requires regular files"
        );
        let metadata = read_manifest_with_check(&directory, &check)?;
        let manifest = metadata.value().clone();
        ensure!(
            matches!(manifest["source"].as_str(), Some("edsm" | "spansh")),
            "unsupported source provider"
        );
        let quarantine = crate::manifest_quarantine(&manifest)?;
        if let Some(summary) = &quarantine {
            crate::verify_quarantine(&directory, summary, &check)?;
        }
        ensure!(
            manifest["coverage"]["status"] == "partial",
            "prepared source must declare partial public coverage"
        );
        for name in ["source_sha256", "output_sha256"] {
            let s = manifest[name].as_str().context("source digest missing")?;
            ensure!(
                s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid source digest"
            );
        }
        let revision = manifest
            .get("normalizer_revision")
            .unwrap_or(&manifest["format_version"])
            .as_i64()
            .context("normalizer revision missing")?;
        ensure!(
            (1..=65535).contains(&revision),
            "invalid normalizer revision"
        );
        let families = manifest
            .get("projection_families")
            .cloned()
            .unwrap_or_else(|| json!(["system", "body"]));
        let families = families.as_array().context("invalid source capabilities")?;
        ensure!(
            !families.is_empty()
                && families.len() <= 2
                && families.iter().all(|v| v == "system" || v == "body"),
            "unsupported source capability"
        );
        let mut reader = JsonlReader::with_check(
            File::open(directory.join("systems.jsonl"))?,
            MAX_RECORD_BYTES,
            Some(MAX_PREPARED_BYTES),
            &check,
        )?;
        let mut bodies = 0u64;
        let mut systems = BTreeSet::new();
        let mut scopes = vec![];
        while let Some(line) = reader.read_record()? {
            check()?;
            let row: RegionalSystem = serde_json::from_slice(&line)?;
            let s = row.system;
            ensure!(
                s.provider == manifest["source"],
                "prepared source provider mismatch"
            );
            let address=s.system_address.context("prepared work requires exact known game identities; unresolved sources need operator reconciliation")?;
            ensure!(
                systems.insert(address) && systems.len() <= 64,
                "duplicate or excessive prepared system scope"
            );
            if let Some(p) = s.position_ly {
                p.validate()?;
            }
            if families.iter().any(|f| f == "system") {
                let time = if s.position_ly.is_some() {
                    source_time(s.observed_at.as_deref(), &s.provider)?
                } else {
                    None
                };
                scopes.push((
                    address,
                    "system_coordinates",
                    time.map(|t| t.to_rfc3339()),
                    i64::from(s.position_ly.is_none() || s.observed_at.is_none()),
                ));
            }
            let count = s.bodies.as_ref().map_or(0, Vec::len);
            bodies += count as u64;
            ensure!(bodies <= 100000, "prepared source exceeds body budget");
            let mut earliest = None;
            let mut unknown = if count == 0 { 1 } else { 0 };
            for b in s.bodies.iter().flatten() {
                check()?;
                let time = source_time(b.observed_at.as_deref(), &s.provider)?;
                if let Some(time) = time {
                    earliest = Some(
                        earliest.map_or(time, |old: chrono::DateTime<chrono::Utc>| old.min(time)),
                    );
                } else {
                    unknown += 1;
                }
            }
            if families.iter().any(|f| f == "body") {
                for tier in ["body_details", "body_materials"] {
                    scopes.push((address, tier, earliest.map(|t| t.to_rfc3339()), unknown));
                }
            }
        }
        ensure!(
            !systems.is_empty()
                && manifest["systems_selected"].as_u64() == Some(systems.len() as u64)
                && manifest["bodies_selected"].as_u64() == Some(bodies),
            "prepared source count mismatch"
        );
        let stream = reader.finish()?;
        if quarantine.is_some() {
            for (_, _, _, unknown) in &mut scopes {
                *unknown = (*unknown).max(1);
            }
        }
        ensure!(
            stream.sha256 == manifest["output_sha256"].as_str().unwrap(),
            "prepared source checksum mismatch"
        );
        check()?;
        let manifest_hash = metadata.sha256().to_owned();
        let id = digest(format!("{}:{}", manifest_hash, manifest["output_sha256"]).as_bytes());
        Ok(Self {
            id,
            directory,
            bytes: stream.bytes,
            systems: systems.into_iter().collect(),
            bodies,
            revision: revision as i32,
            manifest,
            manifest_hash,
            scopes,
        })
    }
}
