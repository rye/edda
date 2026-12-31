//! The steps of a restore, in the order in which [`restore`](super::restore) takes them.
//!
//! Until all checks have passed, only the operator can use the restored data: the roles have
//! lost the right to connect to the database, and each new archive is locked and contains the
//! file `.restore-incomplete`.
use super::{
	BackupLimits, RestoreOptions, alone, commander_present, commander_role_audit,
	commander_snapshot, companion_of, files, further,
	manifest::Manifest,
	metadata_scope, migrations, parent, roles,
	tools::{self, Endpoint},
};
use crate::roles::finish;
use anyhow::{Context, Result, ensure};
use edd_private_journal::ArchiveIndex;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	fs::{self, File},
	io::Write,
	path::Path,
};

/// The file that keeps the server from using a restored archive.
const QUARANTINE_MARKER: &str = ".restore-incomplete";

/// Checks that the database is empty and that nobody else is connected to it.
pub(super) async fn check_target(db: &mut PgConnection, endpoint: &Endpoint) -> Result<()> {
	let mut check = metadata_scope(db).await?;
	roles::empty_target(&mut check, endpoint).await?;
	alone(&mut check).await?;
	check.commit().await?;
	Ok(())
}

/// Copies the dump out of the bundle, which could have changed since its manifest was read.
pub(super) fn copy_dump(options: &RestoreOptions, manifest: &Manifest, dump: &Path) -> Result<()> {
	let copied = files::copy(
		&options.bundle_dir.join("database.dump"),
		dump,
		options.limits.max_dump_bytes,
	)?;
	ensure!(
		copied.bytes == manifest.database.bytes && copied.sha256 == manifest.database.sha256,
		"backup changed while preparing restore"
	);
	Ok(())
}

/// Copies the first archive out of the bundle, and compares the copy with the manifest.
pub(super) fn copy_first_archive(
	options: &RestoreOptions,
	manifest: &Manifest,
	archive: &Path,
) -> Result<()> {
	let copied = files::copy_archive(
		&options.bundle_dir.join("archive"),
		archive,
		&options.limits,
		manifest.commander.is_some(),
	)?;
	ensure!(
		serde_json::to_vec(&copied)? == serde_json::to_vec(&manifest.archive)?,
		"raw backup changed while preparing restore"
	);
	ensure!(
		companion_of(archive, &options.limits, manifest.commander.as_ref())? == manifest.companion,
		"companion authority changed while preparing restore"
	);
	Ok(())
}

/// Reads the records of the first archive in the bundle, if they have to be compared with
/// their copy in the database.
///
/// Otherwise returns `None`: the database has no such copy, and the check of the commander
/// reads the records.
pub(super) fn index_first_archive(
	options: &RestoreOptions,
	manifest: &Manifest,
) -> Result<Option<ArchiveIndex>> {
	if manifest.commander.is_some() && manifest.mirror["present"] != true {
		return Ok(None);
	}
	let index = ArchiveIndex::scan(
		&options.bundle_dir.join("archive"),
		options.limits.max_records as usize,
	)?;
	ensure!(
		index.source_records() as u64 == manifest.raw_records,
		"restored raw record count mismatch"
	);
	Ok(Some(index))
}

/// Locks a new archive and puts the quarantine marker in it. Returns the lock.
pub(super) fn quarantine(archive: &Path, marker: &str) -> Result<File> {
	let lock = files::private_file(&archive.join("store.lock"))?;
	lock.try_lock()?;
	let mut marker_file = files::private_file(&archive.join(QUARANTINE_MARKER))?;
	marker_file.write_all(marker.as_bytes())?;
	marker_file.sync_all()?;
	Ok(lock)
}

/// Creates the roles that are missing, and takes the right to connect from all of them.
///
/// The target is checked again, since preparing the archives can take long.
pub(super) async fn prepare_roles(
	db: &mut PgConnection,
	endpoint: &Endpoint,
	manifest: &Manifest,
) -> Result<()> {
	let commander_roles = manifest.commander_roles();
	let mut preparation = metadata_scope(db).await?;
	let prepared = async {
		roles::empty_target(&mut preparation, endpoint).await?;
		roles::prepare(&mut preparation, &manifest.roles, &commander_roles).await?;
		roles::close_connect(
			&mut preparation,
			endpoint,
			&manifest.roles,
			&commander_roles,
		)
		.await?;
		alone(&mut preparation).await
	}
	.await;
	finish(preparation, prepared).await
}

/// Moves the prepared first archive to the folder that the operator has chosen.
pub(super) fn publish_first_archive(prepared: &Path, archive_dir: &Path) -> Result<()> {
	ensure!(
		files::absent(archive_dir)?,
		"restore archive appeared during preparation"
	);
	files::sync(prepared)?;
	files::publish(prepared, archive_dir)?;
	files::sync(parent(archive_dir)?)
}

/// Lets `pg_restore` load the entries of `list` from the dump, all or nothing.
pub(super) async fn load_database(
	endpoint: &Endpoint,
	dump: &Path,
	list: &Path,
	temp: &Path,
	limits: &BackupLimits,
) -> Result<()> {
	let mut command = endpoint.command("pg_restore")?;
	command
		.arg("--no-password")
		.arg("--single-transaction")
		.arg("--exit-on-error")
		.arg("--dbname")
		.arg(&endpoint.database)
		.arg("--use-list")
		.arg(list)
		.arg(dump);
	tools::run(
		command,
		&temp.join("restore.out"),
		&temp.join("restore.err"),
		65536,
		u64::from(limits.tool_seconds),
	)
	.await
}

/// The restored database and archives, which are still in quarantine.
pub(super) struct Restored<'a> {
	pub options: &'a RestoreOptions,
	pub manifest: &'a Manifest,
	pub endpoint: &'a Endpoint,
	/// The lock of the first archive.
	pub lock: &'a File,
	/// The content of the quarantine marker in each archive.
	pub marker: &'a str,
	/// What [`index_first_archive`] has returned.
	pub index: Option<&'a ArchiveIndex>,
	/// The archives of the further commanders.
	pub targets: &'a [further::Target<'a>],
}

/// What was done with the imports that the original database knew, for the report.
pub(super) struct ImportRecovery {
	source_readiness: Value,
	broad_recovery: Value,
}

impl Restored<'_> {
	/// Compares everything with the manifest, and stops the imports of the original.
	///
	/// All changes to the database are undone if a check fails. The files stay.
	pub(super) async fn check(&self, db: &mut PgConnection) -> Result<ImportRecovery> {
		let mut postflight = metadata_scope(db).await?;
		let checked = self.check_in_transaction(&mut postflight).await;
		finish(postflight, checked).await
	}

	async fn check_in_transaction(&self, db: &mut PgConnection) -> Result<ImportRecovery> {
		self.check_roles(db).await?;
		self.check_commanders(db).await?;
		self.check_catalog(db).await?;
		let recovery = ImportRecovery {
			source_readiness: edd_ingestion::quiesce_restored_sources(db).await?,
			broad_recovery: edd_ingestion::broad_restore::quiesce(db).await?,
		};
		self.check_first_archive()?;
		Ok(recovery)
	}

	/// Takes the right to connect away again, and checks the rights of all roles.
	async fn check_roles(&self, db: &mut PgConnection) -> Result<()> {
		let roles = &self.manifest.roles;
		let commander_roles = self.manifest.commander_roles();
		roles::close_connect(db, self.endpoint, roles, &commander_roles).await?;
		let audit = crate::verify_bound_configuration(db, roles).await?;
		ensure!(
			!audit.reader_can_log_in,
			"restored reader unexpectedly permits direct login"
		);
		roles::audit(db, roles, self.endpoint, &commander_roles, &[]).await
	}

	/// Compares each commander and their archive with the backup.
	async fn check_commanders(&self, db: &mut PgConnection) -> Result<()> {
		let limits = &self.options.limits;
		ensure!(
			commander_present(db).await? == self.manifest.commander.is_some(),
			"restored commander profile differs from explicit manifest"
		);
		if let Some(commander) = &self.manifest.commander {
			let restored = commander_snapshot(
				db,
				commander.profile.profile_id,
				&self.options.archive_dir,
				self.lock,
				limits,
				Some(self.marker.as_bytes()),
			)
			.await?;
			ensure!(
				restored == *commander,
				"restored commander checkpoint differs from backup"
			);
			commander_role_audit(db, commander).await?;
		}
		for target in self.targets {
			target
				.verify(db, limits, self.marker)
				.await
				.with_context(|| further::named(target.commander_id()))?;
		}
		Ok(())
	}

	/// Compares the migrations, the state of the catalog, the copy of the journal records, and
	/// the runs of broad scans with the backup.
	async fn check_catalog(&self, db: &mut PgConnection) -> Result<()> {
		ensure!(
			migrations(db).await? == self.manifest.migrations
				&& edd_catalog::catalog_generation(db).await? == self.manifest.catalog_generation,
			"restored migration/catalog checkpoint mismatch"
		);
		let mirror = if let Some(index) = self.index {
			edd_private_journal::verify_archive_mirror(db, index).await?
		} else {
			ensure!(
				!edd_private_journal::archive_mirror_present(db).await?,
				"unexpected private mirror requires explicit archive verification"
			);
			edd_private_journal::no_archive_mirror()
		};
		ensure!(
			mirror == self.manifest.mirror,
			"restored raw mirror checkpoint differs from backup"
		);
		let restored = edd_ingestion::broad_restore::snapshot(db).await?;
		// A bundle of format version 1 does not say anything about broad scans.
		let unchanged = match &self.manifest.broad {
			Some(expected) => *expected == restored,
			None => restored.runs == 0,
		};
		ensure!(unchanged, "restored Broad snapshot differs from backup");
		Ok(())
	}

	/// Compares the files of the first archive with the manifest once more.
	///
	/// Those of the others were compared together with their commanders.
	fn check_first_archive(&self) -> Result<()> {
		let Self {
			options, manifest, ..
		} = self;
		files::verify_marked_archive(
			&options.archive_dir,
			&manifest.archive,
			&options.limits,
			manifest.commander.is_some(),
		)?;
		ensure!(
			companion_of(
				&options.archive_dir,
				&options.limits,
				manifest.commander.as_ref()
			)? == manifest.companion,
			"restored companion authority differs from backup"
		);
		Ok(())
	}

	/// Checks that nobody touched the quarantine marker of the first archive, and removes it
	/// if there is no commander who needs a rebind.
	pub(super) fn end_quarantine(&self) -> Result<()> {
		let archive = &self.options.archive_dir;
		let marker = archive.join(QUARANTINE_MARKER);
		files::regular(&marker, 128)?;
		ensure!(
			fs::read(&marker)? == self.marker.as_bytes(),
			"restore quarantine marker changed"
		);
		if self.manifest.commander.is_none() {
			fs::remove_file(marker)?;
			files::sync(archive)?;
		}
		Ok(())
	}
}

/// What [`restore`](super::restore) returns.
pub(super) fn report(manifest: &Manifest, imports: &ImportRecovery) -> Value {
	let has_commander = manifest.commander.is_some();
	let status = if has_commander {
		"restored_commander_quarantined"
	} else {
		"restored_offline"
	};
	let service_logins = manifest.service_logins();
	let companion = manifest.companion.as_ref();
	let market_history = companion.and_then(|state| state.market_history.as_ref());
	json!({
		"status": status,
		"backup_id": manifest.backup_id,
		"raw_records": manifest.raw_records,
		"further_commanders": manifest.further.len(),
		"catalog_generation": manifest.catalog_generation,
		"ownership_and_acl_preserved": service_logins == 0,
		"managed_object_ownership_and_acl_preserved": true,
		"service_connect_open": false,
		"reader_login": false,
		"credentials_copied": false,
		"automatic_enrollment": false,
		"activated": false,
		"source_readiness": imports.source_readiness,
		"fresh_resource_host_review_required": true,
		"owner_metadata_connect_activation_required": true,
		"service_enrollment_requires_explicit_target_connect": true,
		"source_service_connect_excluded": service_logins,
		"source_service_connect_restored": false,
		"companion_directory_included": companion.is_some(),
		"companion_files": companion.map_or(0, |state| state.files),
		"companion_bytes": companion.map_or(0, |state| state.bytes),
		"market_history_files": market_history.map_or(0, |history| history.files),
		"companion_receipts_preserved": companion.is_some(),
		"broad_recovery": imports.broad_recovery,
		"commander_rebind_required": has_commander,
		"quarantine_marker_retained": has_commander,
		"replay_authority": "restored_filesystem_archive",
		"collector_reupload_required": false,
	})
}
