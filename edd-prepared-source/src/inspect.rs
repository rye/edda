use crate::{
	JsonlReader, MAX_PREPARED_BYTES, MAX_RECORD_BYTES, ProjectionFamily, read_manifest_with_check,
	sha256_hex as digest,
};
use anyhow::{Context, Result, ensure};
use edd_domain::{RegionalSystem, SystemAddress};
use serde_json::Value;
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
	scopes: Vec<Scope>,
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
fn validate_inputs(directory: &Path) -> Result<()> {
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
	Ok(())
}

fn validate_disposition(manifest: &Value) -> Result<()> {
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
	Ok(())
}

/// What the source has of one system for one tier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
	pub address: SystemAddress,
	pub tier: &'static str,
	/// The oldest of the times that its facts were observed, if any of them has one.
	pub observed_at: Option<String>,
	/// How many of the facts are missing or have no time, and at least 1 if the source
	/// has records in quarantine.
	pub unknown: i64,
}

fn append_body_scopes(
	s: &edd_domain::SystemObservation,
	address: SystemAddress,
	count: usize,
	include_bodies: bool,
	scopes: &mut Vec<Scope>,
	check: &impl Fn() -> Result<()>,
) -> Result<()> {
	let mut earliest = None;
	let mut unknown = i64::from(count == 0);
	for b in s.bodies.iter().flatten() {
		check()?;
		let time = source_time(b.observed_at.as_deref(), &s.provider)?;
		if let Some(time) = time {
			earliest =
				Some(earliest.map_or(time, |old: chrono::DateTime<chrono::Utc>| old.min(time)));
		} else {
			unknown += 1;
		}
	}
	if include_bodies {
		for tier in ["body_details", "body_materials"] {
			scopes.push(Scope {
				address,
				tier,
				observed_at: earliest.map(|t| t.to_rfc3339()),
				unknown,
			});
		}
	}
	Ok(())
}

impl PreparedSource {
	#[must_use]
	pub fn id(&self) -> &str {
		&self.id
	}
	#[must_use]
	pub fn directory(&self) -> &Path {
		&self.directory
	}
	#[must_use]
	pub fn bytes(&self) -> u64 {
		self.bytes
	}
	#[must_use]
	pub fn systems(&self) -> &[SystemAddress] {
		&self.systems
	}
	#[must_use]
	pub fn bodies(&self) -> u64 {
		self.bodies
	}
	#[must_use]
	pub fn normalizer_revision(&self) -> i32 {
		self.revision
	}
	/// Private operational metadata; public projection filtering belongs to the catalog.
	#[must_use]
	pub fn manifest(&self) -> &Value {
		&self.manifest
	}
	#[must_use]
	pub fn manifest_hash(&self) -> &str {
		&self.manifest_hash
	}
	#[must_use]
	pub fn scopes(&self) -> &[Scope] {
		&self.scopes
	}
	/// Verify EOF, checksums, counts and finite budgets before registering bytes.
	/// No downloads, gzip seeking, directory writes or unbounded source traversal.
	///
	/// # Errors
	///
	/// Returns an error if the prepared source is unreadable, fails manifest, scope, or checksum
	/// validation, exceeds a budget, or the check callback fails.
	pub fn inspect(directory: &Path) -> Result<Self> {
		Self::inspect_with_check(directory, || Ok(()))
	}
	/// Cooperative application deadline/cancellation check around bounded IO and
	/// row/body processing. An already blocked OS read cannot be preempted.
	///
	/// # Errors
	///
	/// Returns an error if the prepared source is unreadable, fails manifest, scope, or checksum
	/// validation, exceeds a budget, or the check callback fails.
	///
	/// # Panics
	///
	/// Panics if the validated manifest unexpectedly lacks its string output checksum.
	pub fn inspect_with_check(directory: &Path, check: impl Fn() -> Result<()>) -> Result<Self> {
		check()?;
		let directory = directory.canonicalize()?;
		validate_inputs(&directory)?;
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
		validate_disposition(&manifest)?;
		let revision = crate::normalizer_revision(&manifest)?;
		let families = crate::projection_families(&manifest)?;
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
			if families.contains(&ProjectionFamily::System) {
				let time = if s.position_ly.is_some() {
					source_time(s.observed_at.as_deref(), &s.provider)?
				} else {
					None
				};
				scopes.push(Scope {
					address,
					tier: "system_coordinates",
					observed_at: time.map(|t| t.to_rfc3339()),
					unknown: i64::from(s.position_ly.is_none() || s.observed_at.is_none()),
				});
			}
			let count = s.bodies.as_ref().map_or(0, Vec::len);
			bodies += count as u64;
			ensure!(bodies <= 100_000, "prepared source exceeds body budget");
			append_body_scopes(
				&s,
				address,
				count,
				families.contains(&ProjectionFamily::Body),
				&mut scopes,
				&check,
			)?;
		}
		ensure!(
			!systems.is_empty()
				&& manifest["systems_selected"].as_u64() == Some(systems.len() as u64)
				&& manifest["bodies_selected"].as_u64() == Some(bodies),
			"prepared source count mismatch"
		);
		let stream = reader.finish()?;
		if quarantine.is_some() {
			for scope in &mut scopes {
				scope.unknown = scope.unknown.max(1);
			}
		}
		ensure!(
			manifest["output_sha256"] == stream.sha256.as_str(),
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
			revision,
			manifest,
			manifest_hash,
			scopes,
		})
	}
}
