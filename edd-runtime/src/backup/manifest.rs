//! The file `manifest.json` of a bundle: what it contains, and which contents are accepted.
use super::{
	BackupLimits, CommanderServiceConnect, companion, companion_of, digest, files, further, roles,
	tools,
};
use crate::RoleSet;
use anyhow::{Context, Result, bail, ensure};
use edd_commander::{BackupSnapshot, CommanderRoles};
use edd_domain::CommanderId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
	collections::BTreeSet,
	fs::{self, File},
	io::{Read, Write},
	path::Path,
};

/// The most commanders in one bundle beside the first one.
pub(super) const MAX_FURTHER: usize = 15;

/// The size limit of a manifest, which lists the files of every archive.
const fn manifest_bound(further: usize) -> usize {
	8 * 1024 * 1024 * (1 + further)
}

/// A file in a bundle. Its path is relative to the folder that lists it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
	pub path: String,
	pub bytes: u64,
	pub sha256: String,
}
/// A migration that was applied to the original database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Migration {
	pub version: i32,
	pub sha256: String,
}
/// Everything that a restore has to know about the original.
///
/// The fields are written in this order. Which of the optional ones a bundle has depends on
/// its `format_version`, see [`validate_sections`].
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
	pub format_version: u32,
	pub backup_id: uuid::Uuid,
	pub source_database: String,
	pub source_operator: String,
	pub source_system_identifier: String,
	pub postgres_major: u32,
	pub exported_snapshot: String,
	pub roles: RoleSet,
	pub source_reader_login: bool,
	/// The size of the original database. That of the dump is in `database`.
	pub database_bytes: u64,
	pub catalog_generation: i64,
	pub migrations: Vec<Migration>,
	#[serde(default)]
	pub broad: Option<edd_ingestion::broad_restore::Snapshot>,
	/// The commander who was enrolled first. All others are in `further`.
	#[serde(default)]
	pub commander: Option<BackupSnapshot>,
	pub mirror: Value,
	pub raw_records: u64,
	pub database: Entry,
	pub archive: Vec<Entry>,
	pub limits: BackupLimits,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub source_service_connect: Option<CommanderServiceConnect>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub companion: Option<companion::Snapshot>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub further: Vec<further::Further>,
}
impl Manifest {
	/// All commanders in the bundle, the first one first.
	fn commanders(&self) -> impl Iterator<Item = &BackupSnapshot> {
		self.commander
			.iter()
			.chain(self.further.iter().map(|further| &further.commander))
	}
	pub(super) fn commander_roles(&self) -> Vec<&CommanderRoles> {
		self.commanders()
			.map(|commander| &commander.roles)
			.collect()
	}
	pub(super) fn service_logins(&self) -> usize {
		let first = self.source_service_connect.as_ref();
		first.map_or(0, |authorization| authorization.logins.len())
			+ self
				.further
				.iter()
				.map(further::Further::service_logins)
				.sum::<usize>()
	}
	/// Writes the manifest into the bundle, whose other files must be complete.
	pub(super) fn write(&self, bundle: &Path) -> Result<()> {
		let bytes = serde_json::to_vec_pretty(self)?;
		ensure!(
			bytes.len() <= manifest_bound(self.further.len()),
			"backup manifest exceeds bound"
		);
		let mut file = files::private_file(&bundle.join("manifest.json"))?;
		file.write_all(&bytes)?;
		file.sync_all()?;
		files::sync(bundle)
	}
}

/// Reads the manifest and checks its content, but not the other files of the bundle.
fn parse_manifest(root: &Path, limits: &BackupLimits) -> Result<Manifest> {
	files::directory(root)?;
	let path = root.join("manifest.json");
	// How many commanders the bundle has is known only after reading it.
	let most = u64::try_from(manifest_bound(MAX_FURTHER))?;
	files::regular(&path, most)?;
	let mut bytes = vec![];
	File::open(path)?.take(most + 1).read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= manifest_bound(MAX_FURTHER),
		"backup manifest exceeds bound"
	);
	let m: Manifest = serde_json::from_slice(&bytes)?;
	ensure!(
		bytes.len() <= manifest_bound(m.further.len()),
		"backup manifest exceeds bound"
	);
	validate_manifest_metadata(&m, limits)?;
	Ok(m)
}

/// Reads the manifest and compares every other file of the bundle with it.
pub(super) fn read_manifest(root: &Path, limits: &BackupLimits) -> Result<Manifest> {
	let m = parse_manifest(root, limits)?;
	let names = fs::read_dir(root)?
		.map(|entry| entry.map(|e| e.file_name()))
		.collect::<std::io::Result<Vec<_>>>()?;
	ensure!(
		names.len() == 3 + m.further.len()
			&& names
				.iter()
				.all(|n| ["manifest.json", "database.dump", "archive"]
					.iter()
					.any(|v| n == v)
					|| m.further.iter().any(|further| *n == *further.folder())),
		"unexpected backup bundle entry"
	);
	let (bytes, sha) = files::hash(&root.join("database.dump"), limits.max_dump_bytes)?;
	ensure!(
		bytes == m.database.bytes && sha == m.database.sha256,
		"database backup checksum mismatch"
	);
	files::verify_archive(
		&root.join("archive"),
		&m.archive,
		limits,
		m.commander.is_some(),
	)?;
	if let Some(commander) = &m.commander {
		let path = root.join("archive/.commander-authority");
		files::regular(&path, 4096)?;
		let marker: edd_commander::ApiAuthority = serde_json::from_slice(&fs::read(path)?)?;
		ensure!(
			marker == commander.authority,
			"commander manifest/marker authority differs"
		);
	}
	ensure!(
		companion_of(&root.join("archive"), limits, m.commander.as_ref())? == m.companion,
		"companion authority differs from explicit manifest"
	);
	for further in &m.further {
		further
			.verify_bundle(root, limits)
			.with_context(|| further::named(further.commander_id()))?;
	}
	Ok(m)
}

/// The commanders in a bundle, the first one first.
pub(crate) fn bundled_commanders(root: &Path, limits: &BackupLimits) -> Result<Vec<CommanderId>> {
	let manifest = parse_manifest(root, limits)?;
	Ok(manifest
		.commanders()
		.map(|commander| commander.profile.commander_id.clone())
		.collect())
}

/// What is said about a manifest that this version cannot restore, whatever the reason.
const UNSUPPORTED: &str = "unsupported or out-of-bound backup manifest";

/// Whether bundles of one format version have a section of the manifest.
#[derive(Clone, Copy)]
enum Presence {
	Required,
	Optional,
	Forbidden,
}
impl Presence {
	const fn allows(self, present: bool) -> bool {
		match self {
			Self::Required => present,
			Self::Optional => true,
			Self::Forbidden => !present,
		}
	}
}

/// The version for a new bundle: the lowest one that has a place for its sections.
///
/// It is at least 3, because a new bundle always has the section `broad` and may have a
/// commander.
pub(super) const fn format_version(service_connect: bool, companion: bool, further: bool) -> u32 {
	if further {
		6
	} else if companion {
		5
	} else if service_connect {
		4
	} else {
		3
	}
}

/// Checks that a manifest has the sections of its format version and no others.
///
/// `present` says which sections it has, in the order of the table below.
fn validate_sections(version: u32, present: [bool; 5]) -> Result<()> {
	use Presence::{Forbidden, Optional, Required};
	let [
		has_broad,
		has_commander,
		has_service_connect,
		has_companion,
		has_further,
	] = present;
	let [broad, commander, service_connect, companion, further] = match version {
		1 => [Forbidden, Forbidden, Forbidden, Forbidden, Forbidden],
		2 => [Required, Forbidden, Forbidden, Forbidden, Forbidden],
		3 => [Required, Optional, Forbidden, Forbidden, Forbidden],
		4 => [Required, Required, Required, Forbidden, Forbidden],
		5 => [Required, Optional, Optional, Required, Forbidden],
		6 => [Required, Required, Optional, Optional, Required],
		_ => bail!(UNSUPPORTED),
	};
	ensure!(
		broad.allows(has_broad)
			&& commander.allows(has_commander)
			&& service_connect.allows(has_service_connect)
			&& companion.allows(has_companion)
			&& further.allows(has_further),
		UNSUPPORTED
	);
	// The logins are those of the first commander's services.
	ensure!(has_commander || !has_service_connect, UNSUPPORTED);
	Ok(())
}

/// Checks everything in a manifest that can be checked without the files of the bundle.
///
/// The names in it become part of SQL and of paths, and its sizes decide how much a restore
/// reads, so a manifest is only passed on after this.
fn validate_manifest_metadata(m: &Manifest, limits: &BackupLimits) -> Result<()> {
	validate_sections(
		m.format_version,
		[
			m.broad.is_some(),
			m.commander.is_some(),
			m.source_service_connect.is_some(),
			m.companion.is_some(),
			!m.further.is_empty(),
		],
	)?;
	validate_source(m)?;
	ensure!(m.raw_records <= u64::from(limits.max_records), UNSUPPORTED);
	m.roles.validate()?;
	m.limits.validate()?;
	if let Some(companion) = &m.companion {
		companion.validate(limits)?;
	}
	if let Some(broad) = &m.broad {
		broad.validate()?;
	}
	validate_commanders(m, limits)?;
	validate_database(m, limits)?;
	validate_entries(&m.archive, m.companion.is_some(), limits)
}

/// Checks the names of the original database and its owner, and the identity of its server.
fn validate_source(m: &Manifest) -> Result<()> {
	ensure!(
		tools::name(&m.source_database) && tools::name(&m.source_operator),
		UNSUPPORTED
	);
	let system = &m.source_system_identifier;
	ensure!(
		(1..=20).contains(&system.len()) && system.bytes().all(|b| b.is_ascii_digit()),
		UNSUPPORTED
	);
	Ok(())
}

/// Checks each commander with the logins of their services, and that no commander and no role
/// is there twice.
fn validate_commanders(m: &Manifest, limits: &BackupLimits) -> Result<()> {
	if let Some(commander) = &m.commander {
		commander.validate()?;
		ensure!(
			commander.indexed_records == m.raw_records
				&& commander.indexed_records <= u64::from(limits.max_records)
				&& commander.artifacts <= u64::from(limits.max_files)
				&& commander.archive_bytes <= limits.max_archive_bytes,
			"commander snapshot exceeds restore bounds"
		);
	}
	for further in &m.further {
		further.validate(&m.roles, &m.source_operator, limits)?;
	}
	let profiles: BTreeSet<_> = m
		.commanders()
		.map(|commander| commander.profile.profile_id)
		.collect();
	ensure!(
		profiles.len() == m.further.len() + usize::from(m.commander.is_some()),
		"backup manifest names a commander twice"
	);
	roles::names(&m.roles, &m.commander_roles())?;
	if let Some(authorization) = &m.source_service_connect {
		authorization.validate_manifest(
			m.commander
				.as_ref()
				.context("service-CONNECT authorization needs a commander snapshot")?,
			&m.roles,
			&m.source_operator,
		)?;
	}
	Ok(())
}

/// Checks the sizes of the dump and of the original database.
fn validate_database(m: &Manifest, limits: &BackupLimits) -> Result<()> {
	ensure!(
		m.database.path == "database.dump"
			&& m.database.bytes > 0
			&& m.database.bytes <= limits.max_dump_bytes
			&& digest(&m.database.sha256)
			&& m.database_bytes <= limits.max_database_bytes
			&& m.migrations.len() <= 64,
		"backup manifest exceeds explicit restore limits"
	);
	Ok(())
}

/// Checks the list of files of one archive. `companion` says whether it may have the folder
/// of that name.
pub(super) fn validate_entries(
	entries: &[Entry],
	companion: bool,
	limits: &BackupLimits,
) -> Result<()> {
	ensure!(
		entries.len() <= limits.max_files as usize,
		"backup manifest exceeds explicit restore limits"
	);
	ensure!(
		entries.windows(2).all(|v| v[0].path < v[1].path)
			&& entries.iter().all(|e| files::valid_path(&e.path)
				&& (!e.path.starts_with("companion/") || companion)
				&& e.bytes <= limits.max_file_bytes
				&& digest(&e.sha256)),
		"invalid or duplicate archive manifest entry"
	);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Every choice of sections, in the order of [`validate_sections`].
	fn choices() -> impl Iterator<Item = [bool; 5]> {
		(0..32_u8).map(|bits| [0, 1, 2, 3, 4].map(|section| bits & (1 << section) != 0))
	}

	#[test]
	fn each_format_version_accepts_only_its_own_sections() {
		let accepted = |version| {
			choices()
				.filter(|present| validate_sections(version, *present).is_ok())
				.collect::<Vec<_>>()
		};
		let (yes, no) = (true, false);
		assert_eq!(accepted(0), [[no; 5]; 0]);
		assert_eq!(accepted(1), [[no, no, no, no, no]]);
		assert_eq!(accepted(2), [[yes, no, no, no, no]]);
		assert_eq!(accepted(3), [[yes, no, no, no, no], [yes, yes, no, no, no]]);
		assert_eq!(accepted(4), [[yes, yes, yes, no, no]]);
		// Logins of services without their commander are refused.
		assert_eq!(
			accepted(5),
			[
				[yes, no, no, yes, no],
				[yes, yes, no, yes, no],
				[yes, yes, yes, yes, no]
			]
		);
		assert_eq!(
			accepted(6),
			[
				[yes, yes, no, no, yes],
				[yes, yes, yes, no, yes],
				[yes, yes, no, yes, yes],
				[yes, yes, yes, yes, yes]
			]
		);
		assert_eq!(accepted(7), [[no; 5]; 0]);
	}

	#[test]
	fn a_new_bundle_gets_a_version_that_accepts_its_sections() {
		for present in choices() {
			let [broad, commander, service_connect, companion, further] = present;
			// A backup always has the first section, and the third and fifth need the second.
			if broad && (commander || !(service_connect || further)) {
				let version = format_version(service_connect, companion, further);
				validate_sections(version, present).unwrap();
			}
		}
	}

	#[test]
	fn a_refused_manifest_keeps_its_message() {
		for (version, present) in [(7, [false; 5]), (1, [true; 5])] {
			let error = validate_sections(version, present).unwrap_err();
			assert_eq!(error.to_string(), UNSUPPORTED);
		}
	}
}
