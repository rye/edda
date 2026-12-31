//! The commanders of a bundle beside the first one. The first commander is in the
//! manifest's own fields, as in a bundle that holds only one. Each further one has
//! its own archive, which is quarantined after a restore until its own rebind.
use super::{
	BackupLimits, BackupSnapshot, CommanderServiceConnect, Context, Deserialize, Entry, File, Path,
	PathBuf, PgConnection, Result, RoleSet, Serialize, Write, archive_lock, commander_role_audit,
	commander_snapshot, companion, ensure, files, fs, parent, service_connect, tools::Endpoint,
	validate_entries, verify_copied_commander,
};
use edd_commander::EnrolledCommander;
use edd_domain::CommanderId;
use uuid::Uuid;

/// The archive folder of one commander, for a database with several.
///
/// It is for every commander but the one that was enrolled first. See
/// [`BackupOptions::further`](super::BackupOptions::further).
#[derive(Debug, Clone)]
pub struct CommanderArchive {
	/// The commander.
	pub commander_id: CommanderId,
	/// The folder. A backup reads it. A restore creates it, so it must not exist then.
	pub archive_dir: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Further {
	pub commander: BackupSnapshot,
	pub archive: Vec<Entry>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	companion: Option<companion::Snapshot>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	source_service_connect: Option<CommanderServiceConnect>,
}

fn companion_of(
	path: &Path,
	limits: &BackupLimits,
	commander: &BackupSnapshot,
) -> Result<Option<companion::Snapshot>> {
	companion::snapshot(path, limits, Some(commander.profile.collector_id.as_str()))
}

/// Says in an error whose archive or rows it is about.
pub(super) fn named(id: &CommanderId) -> String {
	format!("commander {}", id.as_str())
}

impl Further {
	pub(super) fn commander_id(&self) -> &CommanderId {
		&self.commander.profile.commander_id
	}
	/// The archive's directory in the bundle.
	pub(super) fn folder(&self) -> String {
		format!("archive-{}", self.commander.profile.profile_id)
	}
	pub(super) fn service_logins(&self) -> usize {
		self.source_service_connect
			.as_ref()
			.map_or(0, |authorization| authorization.logins.len())
	}
	pub(super) fn validate(
		&self,
		roles: &RoleSet,
		operator: &str,
		limits: &BackupLimits,
	) -> Result<()> {
		self.commander.validate()?;
		ensure!(
			self.commander.indexed_records <= u64::from(limits.max_records)
				&& self.commander.artifacts <= u64::from(limits.max_files)
				&& self.commander.archive_bytes <= limits.max_archive_bytes,
			"commander snapshot exceeds restore bounds"
		);
		if let Some(companion) = &self.companion {
			companion.validate(limits)?;
		}
		if let Some(authorization) = &self.source_service_connect {
			authorization.validate_manifest(&self.commander, roles, operator)?;
		}
		validate_entries(&self.archive, self.companion.is_some(), limits)
	}
	/// Checks the archive in an unpacked bundle against the manifest.
	pub(super) fn verify_bundle(&self, root: &Path, limits: &BackupLimits) -> Result<()> {
		let path = root.join(self.folder());
		files::verify_archive(&path, &self.archive, limits, true)?;
		let marker = path.join(".commander-authority");
		files::regular(&marker, 4096)?;
		let marker: edd_commander::ApiAuthority = serde_json::from_slice(&fs::read(marker)?)?;
		ensure!(
			marker == self.commander.authority,
			"commander manifest/marker authority differs"
		);
		ensure!(
			companion_of(&path, limits, &self.commander)? == self.companion,
			"companion authority differs from explicit manifest"
		);
		Ok(())
	}
}

/// Pairs each commander with the directory that the operator gave for it.
pub(super) fn directories<'a>(
	commanders: &[&CommanderId],
	given: &'a [CommanderArchive],
) -> Result<Vec<&'a Path>> {
	let directories = commanders
		.iter()
		.map(|id| {
			given
				.iter()
				.find(|archive| archive.commander_id == **id)
				.map(|archive| archive.archive_dir.as_path())
				.with_context(|| {
					let id = id.as_str();
					format!(
						"name the archive of commander {id} with --commander-archive {id}=DIRECTORY"
					)
				})
		})
		.collect::<Result<Vec<_>>>()?;
	ensure!(
		given.len() == commanders.len(),
		"an archive is given for a commander that is not a further one, or given twice"
	);
	Ok(directories)
}

/// The archive of a further commander, locked while the backup reads it.
pub(super) struct Source<'a> {
	commander: &'a EnrolledCommander,
	path: &'a Path,
	lock: File,
	authorization: Option<&'a CommanderServiceConnect>,
}
impl<'a> Source<'a> {
	pub(super) fn open(
		commander: &'a EnrolledCommander,
		path: &'a Path,
		authorizations: &'a [CommanderServiceConnect],
		limits: &BackupLimits,
	) -> Result<Self> {
		let lock = archive_lock(path)?;
		files::paths(path, limits, true)?;
		Ok(Self {
			commander,
			path,
			lock,
			authorization: authorizations
				.iter()
				.find(|authorization| authorization.profile_id == commander.profile_id),
		})
	}
	pub(super) fn commander_id(&self) -> &CommanderId {
		&self.commander.commander_id
	}
	/// Audits the commander, and returns the logins that may keep CONNECT.
	pub(super) async fn audit(
		&self,
		db: &mut PgConnection,
		limits: &BackupLimits,
		endpoint: &Endpoint,
	) -> Result<(Further, Vec<String>)> {
		let commander = commander_snapshot(
			db,
			self.commander.profile_id,
			self.path,
			&self.lock,
			limits,
			None,
		)
		.await?;
		let services = match self.authorization {
			Some(authorization) => {
				service_connect::audit(db, authorization, &commander, endpoint).await?
			}
			None => Vec::new(),
		};
		commander_role_audit(db, &commander).await?;
		let further = Further {
			companion: companion_of(self.path, limits, &commander)?,
			commander,
			archive: Vec::new(),
			source_service_connect: self.authorization.cloned(),
		};
		Ok((further, services))
	}
	pub(super) async fn copy(
		&self,
		db: &mut PgConnection,
		further: &mut Further,
		bundle: &Path,
		limits: &BackupLimits,
		backup_id: Uuid,
	) -> Result<()> {
		let target = bundle.join(further.folder());
		further.archive = files::copy_archive(self.path, &target, limits, true)?;
		ensure!(
			companion_of(&target, limits, &further.commander)? == further.companion,
			"copied companion authority differs from source"
		);
		verify_copied_commander(db, &target, limits, &further.commander, backup_id).await
	}
	/// Checks that the source did not change while the bundle was written.
	pub(super) fn verify_unchanged(&self, further: &Further, limits: &BackupLimits) -> Result<()> {
		files::verify_archive(self.path, &further.archive, limits, true)?;
		ensure!(
			companion_of(self.path, limits, &further.commander)? == further.companion,
			"source companion authority changed during capture"
		);
		Ok(())
	}
}

/// The archive of a further commander on its way to its target directory.
pub(super) struct Target<'a> {
	further: &'a Further,
	path: &'a Path,
	lock: File,
	temp: files::Temp,
}
impl<'a> Target<'a> {
	/// Copies the archive beside its target and puts the quarantine marker in it.
	pub(super) fn prepare(
		further: &'a Further,
		bundle: &Path,
		path: &'a Path,
		limits: &BackupLimits,
		marker: &str,
	) -> Result<Self> {
		ensure!(
			files::absent(path)?,
			"the archive folder {} already exists; choose a new name",
			path.display()
		);
		files::space_preflight(parent(path)?, None, limits)?;
		let temp = files::Temp::new(parent(path)?)?;
		let raw = temp.path.join("archive");
		let copied = files::copy_archive(&bundle.join(further.folder()), &raw, limits, true)?;
		ensure!(
			serde_json::to_vec(&copied)? == serde_json::to_vec(&further.archive)?,
			"raw backup changed while preparing restore"
		);
		ensure!(
			companion_of(&raw, limits, &further.commander)? == further.companion,
			"companion authority changed while preparing restore"
		);
		let lock = files::private_file(&raw.join("store.lock"))?;
		lock.try_lock()?;
		let mut file = files::private_file(&raw.join(".restore-incomplete"))?;
		file.write_all(marker.as_bytes())?;
		file.sync_all()?;
		files::sync(&raw)?;
		Ok(Self {
			further,
			path,
			lock,
			temp,
		})
	}
	pub(super) fn commander_id(&self) -> &CommanderId {
		self.further.commander_id()
	}
	pub(super) fn publish(&self) -> Result<()> {
		ensure!(
			files::absent(self.path)?,
			"restore archive appeared during preparation"
		);
		files::publish(&self.temp.path.join("archive"), self.path)?;
		files::sync(parent(self.path)?)
	}
	/// Compares the restored commander with the backup.
	pub(super) async fn verify(
		&self,
		db: &mut PgConnection,
		limits: &BackupLimits,
		marker: &str,
	) -> Result<()> {
		let expected = &self.further.commander;
		let restored = commander_snapshot(
			db,
			expected.profile.profile_id,
			self.path,
			&self.lock,
			limits,
			Some(marker.as_bytes()),
		)
		.await?;
		ensure!(
			restored == *expected,
			"restored commander checkpoint differs from backup"
		);
		commander_role_audit(db, expected).await?;
		files::verify_marked_archive(self.path, &self.further.archive, limits, true)?;
		ensure!(
			companion_of(self.path, limits, expected)? == self.further.companion,
			"restored companion authority differs from backup"
		);
		Ok(())
	}
}
