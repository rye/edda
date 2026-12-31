//! Backs up the material catalog together with the commanders' archives, and restores them.
//!
//! [`backup`] writes a *bundle*, a new folder, and [`restore`] fills an empty database and
//! new archive folders from it. The commands `runtime backup` and `runtime restore` of
//! [`operator`](crate::operator) call them. Both must run on the computer of the PostgreSQL
//! server, and the archive folders must be there too.
//!
//! The database and an archive belong together: the database knows which journal record is
//! in which file of the archive. So they are only saved together, while nothing writes to
//! either.
//!
//! # What it can save
//!
//! Only a database that has no other schemas than those in the
//! [crate documentation](crate#which-data). A database that also has the galaxy data or the
//! accounts is refused as a whole. This crate has no backup for such a database. Other tools
//! save the other schemas:
//!
//! - `scripts/galaxy-backup.py` saves and restores the galaxy data, the schemas `galaxy` and
//!   `edda_galaxy`.
//! - `pg_dump --format=custom --schema=edd_account` saves the accounts, with the paired
//!   collectors, bookmarks and colony plans.
//!
//! It is also only for a small database: `pg_dump` and `pg_restore` may take at most 60
//! seconds each.
//!
//! An archive without an index in PostgreSQL does not need this module. Copy its folder
//! while the server is stopped. Commanders that were added by paired collectors have such
//! archives, in the folder `commanders_dir` of the server's settings.
//!
//! # What a bundle contains
//!
//! - `manifest.json`: what was saved, with sizes and SHA-256 digests. It also has the
//!   `backup_id` and the authority of each commander, which a restore needs.
//! - `database.dump`: the database, as `pg_dump` writes it in its custom format.
//! - `archive`: a copy of the archive folder. If there are several commanders, this is that
//!   of the one who was enrolled first, and each other one has a folder
//!   `archive-PROFILE_ID`.
//!
//! It does not contain the following. Keep what you need of it in another place:
//!
//! - the settings of Eddington, and the files that they name, such as tokens,
//! - the logins of the services, with their passwords and their right to connect. A
//!   restore creates only the roles that cannot log in,
//! - the settings of the PostgreSQL server,
//! - the source files that were downloaded for imports,
//! - journal lines that a collector has not sent yet.
//!
//! # Making a backup
//!
//! Connect as the user who owns the database. A superuser who does not own it is refused. A
//! backup and a restore also read settings of the PostgreSQL server that only superusers and
//! members of the role `pg_read_all_settings` can see.
//!
//! 1. Stop every program that uses the database or an archive. The backup is refused
//!    while another client is connected, an archive is locked, or an import is running. The
//!    journal of each commander must have arrived without a gap and be processed to its
//!    end.
//! 2. Choose [`BackupLimits`] that are large enough, but not much larger, since the space
//!    for them must be free.
//! 3. If logins of a commander have the right to connect by name, list them in
//!    [`BackupOptions::service_connect`].
//! 4. Call [`backup`].
//!
//! # Restoring
//!
//! These are all steps up to a running server. The commands are those of
//! `eddington catalog --database NAME runtime`.
//!
//! 1. Create an empty database whose name is `edda_restore_` or `edd_restore_` and 32
//!    hexadecimal digits. Its owner must have the same name as the user who made the backup,
//!    and the PostgreSQL server the same major version. Nobody else may have been granted
//!    rights to it.
//! 2. Call [`restore`]. It creates the archive folders, and the roles that are missing. The
//!    logins of the services do not have to exist yet.
//! 3. If the bundle has commanders, each archive now contains the file
//!    `.restore-incomplete`, and the server refuses to use it. For each commander, call
//!    [`rebind_commander_physical`](crate::commander_operator::rebind_commander_physical),
//!    or `commander rebind-physical`. It gives the copy an authority of its own and removes
//!    the file. The old authority is the file `.commander-authority` in the commander's
//!    folder of the bundle. Keep the new one, which is in the report.
//! 4. Grant the [right to connect](crate#the-right-to-connect) again. The restore has taken it
//!    away from everybody but the owner of the database.
//! 5. Call [`authorize_login`](crate::authorize_login) and
//!    [`authorize_commander_login`](crate::authorize_commander_login) for each login. They
//!    create those that are missing. Then set up how the logins authenticate.
//! 6. If there are imports, call `resource-observe`, since the old measurement does not
//!    count any more. If the computer, the PostgreSQL server or the folders are others than
//!    before, call `resource-configure` first. The files that were registered for imports count
//!    as missing until each is registered again with `eddington import-work register`. A scan by
//!    `eddington broad-scan` that was not finished needs its command `review-restored`.
//! 7. Change the settings of the server: `data_dir` of each commander is the restored
//!    folder, and the file of `commander_sql_config` needs the new authority and the new
//!    database. Change the database in the settings of the other services too. Then start
//!    them. The database can keep its name. You can also rename it before, but the name must
//!    still begin with `edda` or `edd` and then `-` or `_`.
//!
//! Neither function starts or stops a service, and neither changes the original database.
//!
//! A collector does not send lines again that the server confirmed after the backup. If
//! there are such lines, the restored archive has a gap. The server still stores later
//! lines, up to 100,000 numbers after the last line before the gap, but the state of the
//! commander no longer changes. To go on, the collector must begin a new stream, for a new
//! archive. The crate `edd-collector` describes this.
//!
//! # Trust
//!
//! Restore only bundles that you trust. PostgreSQL runs the SQL in them with the rights of
//! the operator. The digests show damage, but anybody who can change a bundle can also
//! change the digests.
//!
//! # Example
//!
//! The limits are often read from a file. All of them are required there:
//!
//! ```
//! use edd_runtime::backup::BackupLimits;
//!
//! let limits: BackupLimits = serde_json::from_str(r#"{
//!     "max_database_bytes": 2147483648,
//!     "max_dump_bytes": 1073741824,
//!     "max_archive_bytes": 268435456,
//!     "max_file_bytes": 16777216,
//!     "max_files": 4096,
//!     "max_records": 100000,
//!     "tool_seconds": 60,
//!     "min_free_bytes": 1073741824,
//!     "restore_growth_factor": 4
//! }"#)?;
//! assert_eq!(limits.max_files, BackupLimits::default().max_files);
//! # Ok::<(), serde_json::Error>(())
//! ```
use crate::{RoleSet, roles::finish};
use anyhow::{Context, Result, ensure};
use edd_commander::{BackupSnapshot, EnrolledCommander, RebindLimits};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
	collections::HashSet,
	fs::{self, File, OpenOptions},
	io::Write,
	path::{Path, PathBuf},
};
mod capture;
mod companion;
mod files;
mod further;
mod manifest;
mod restoring;
mod roles;
mod service_connect;
mod tools;
use capture::Capture;
pub use further::CommanderArchive;
pub(crate) use manifest::bundled_commanders;
use manifest::{MAX_FURTHER, Manifest, Migration, read_manifest};
use restoring::Restored;
pub use service_connect::{CommanderServiceConnect, ServiceConnectLogin};
/// Says where retained JSON is invalid. The parser's own message can quote it.
fn malformed(message: &'static str, error: serde_json::Error) -> anyhow::Error {
	let error = anyhow::Error::new(error).context(message);
	anyhow::anyhow!(edd_pg_session::safe_cause(&error))
}
async fn metadata_scope(db: &mut PgConnection) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
	edd_pg_session::ensure_typed_or_idle_connection(db)
		.await
		.context("backup metadata requires an idle connection or SQLx-owned transaction")?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='10s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	let origin: bool = sqlx::query_scalar(
		"SELECT pg_catalog.current_setting('session_replication_role')='origin'",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(origin, "backup/restore requires origin trigger mode");
	Ok(tx)
}

/// How large a backup or a restore may become, and how long its steps may take.
///
/// They keep a backup from filling the disk. If something exceeds a limit, the function
/// fails. It leaves nothing out to stay within them. As JSON, all fields are required.
///
/// The [default](Self::default) suits a small database.
///
/// # Free space
///
/// Both functions check the free space, and refuse to write if it is less than:
///
/// - For a backup, on the disk of [`BackupOptions::output_dir`]: `max_dump_bytes`, plus
///   `max_archive_bytes` for each commander, plus `min_free_bytes` and 9 MiB. Without a
///   commander, the one archive counts.
/// - For a restore, on the disk of each new archive folder: `max_dump_bytes`, plus
///   `max_archive_bytes`, plus `min_free_bytes` and 9 MiB.
/// - For a restore, on the disk of PostgreSQL: the size of the original database, times
///   `restore_growth_factor`, plus `min_free_bytes`. If the first archive folder is on the
///   same disk, both amounts are added.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupLimits {
	/// The most bytes of the original database, with its indexes: 1 MiB to 128 GiB. By default
	/// 256 MiB.
	pub max_database_bytes: u64,
	/// The most bytes of `database.dump`: 1 MiB to 128 GiB. By default 128 MiB.
	pub max_dump_bytes: u64,
	/// The most bytes of one commander's archive: 1 byte to 128 GiB. By default 64 MiB.
	pub max_archive_bytes: u64,
	/// The most bytes of one file in an archive: 1 byte to 64 MiB. By default 16 MiB.
	pub max_file_bytes: u64,
	/// The most files in one commander's archive: 1 to 32,768. By default 4,096.
	pub max_files: u32,
	/// The most journal records in one commander's archive: 1 to 1,000,000. By default
	/// 100,000.
	pub max_records: u32,
	/// How long `pg_dump` or `pg_restore` may take, in seconds: 1 to 60. By default 60.
	///
	/// A database that needs longer cannot be saved with this module. Comparing a commander's
	/// archive with the database has the same limit.
	pub tool_seconds: u32,
	/// The bytes that must stay free on a disk beside what is needed: 1 byte to 1 TiB. By
	/// default 64 MiB.
	pub min_free_bytes: u64,
	/// How much larger than the original database the restored one may be while it is written:
	/// 1 to 16 times. By default 4.
	///
	/// A restore needs that much free space on the disk of PostgreSQL. A backup ignores it.
	pub restore_growth_factor: u32,
}
impl Default for BackupLimits {
	fn default() -> Self {
		Self {
			max_database_bytes: 256 * 1024 * 1024,
			max_dump_bytes: 128 * 1024 * 1024,
			max_archive_bytes: 64 * 1024 * 1024,
			max_file_bytes: 16 * 1024 * 1024,
			max_files: 4096,
			max_records: 100_000,
			tool_seconds: 60,
			min_free_bytes: 64 * 1024 * 1024,
			restore_growth_factor: 4,
		}
	}
}
impl BackupLimits {
	fn validate(&self) -> Result<()> {
		ensure!(
			(1_048_576..=137_438_953_472).contains(&self.max_database_bytes)
				&& (1_048_576..=137_438_953_472).contains(&self.max_dump_bytes)
				&& (1..=137_438_953_472).contains(&self.max_archive_bytes)
				&& (1..=67_108_864).contains(&self.max_file_bytes)
				&& (1..=32768).contains(&self.max_files)
				&& (1..=1_000_000).contains(&self.max_records)
				&& (1..=60).contains(&self.tool_seconds),
			"invalid explicit finite backup limits"
		);
		ensure!(
			(1..=1_099_511_627_776).contains(&self.min_free_bytes)
				&& (1..=16).contains(&self.restore_growth_factor),
			"invalid explicit finite backup limits"
		);
		Ok(())
	}
}
/// Where the tools of PostgreSQL are, and how they reach the server.
///
/// `pg_dump` and `pg_restore` connect through the Unix socket as the operator, without a
/// password, so the server must allow this. The connection that is passed to [`backup`]
/// or [`restore`] must also use a Unix socket of this server. The environment variable
/// `PGOPTIONS` must not be set.
#[derive(Debug, Clone)]
pub struct LocalTools {
	/// The folder with `pg_dump` and `pg_restore`, of the same major version as the server.
	///
	/// A symbolic link inside the folder is accepted only if it leads to a file in this folder.
	pub bin_dir: PathBuf,
	/// The folder of the Unix socket on which the server listens.
	pub socket_dir: PathBuf,
	/// The operator's assurance that the server runs on this computer.
	///
	/// A socket can be forwarded from another computer, and the program cannot detect that. It
	/// would then check the free space of the wrong disk. `false` is refused.
	pub same_host_untunneled_unix_socket: bool,
}
/// What [`backup`] saves, and where it writes the bundle.
#[derive(Debug)]
pub struct BackupOptions {
	/// The tools of PostgreSQL, and how to reach the server.
	pub local: LocalTools,
	/// The archive folder of the only commander, or of the one that was enrolled first: the
	/// `data_dir` of the server's settings.
	///
	/// It is needed even if the database has no commander. Then it is the archive of a server
	/// that works without an index, and it is copied too. Other users must not have access to
	/// the folder.
	pub archive_dir: PathBuf,
	/// The archive folders of all other commanders, at most 15. None may be missing.
	pub further: Vec<CommanderArchive>,
	/// The folder to create for the bundle.
	///
	/// It must not exist yet. Other users must not have access to the folder that contains it.
	pub output_dir: PathBuf,
	/// The limits, such as for the size of the bundle.
	pub limits: BackupLimits,
	/// The logins of the commanders' services that were granted the right to connect to this
	/// database by name, at most one entry for each commander.
	///
	/// The backup fails if any login has this right by name and is not listed. Those for the
	/// public data cannot be listed: grant the right to their
	/// [capability role](crate#the-right-to-connect) instead. A right that comes from a role
	/// or from `PUBLIC` is no problem. The bundle does not contain this right, so the listed
	/// logins cannot connect to a restored database.
	pub service_connect: Vec<CommanderServiceConnect>,
}
/// What [`restore`] reads, and where it puts the archives.
///
/// The database is not named here. It is the one of the connection.
#[derive(Debug)]
pub struct RestoreOptions {
	/// The tools of PostgreSQL, and how to reach the server.
	pub local: LocalTools,
	/// The folder that [`backup`] has created. It is only read.
	pub bundle_dir: PathBuf,
	/// The archive folder to create, for the only commander or the one that was enrolled
	/// first.
	///
	/// It must not exist yet. Other users must not have access to the folder that contains
	/// it.
	pub archive_dir: PathBuf,
	/// The archive folders to create for all other commanders in the bundle.
	pub further: Vec<CommanderArchive>,
	/// The limits. The bundle must fit into them, whichever were used to make it.
	pub limits: BackupLimits,
}
fn digest(value: &str) -> bool {
	value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn parent(path: &Path) -> Result<&Path> {
	path.parent()
		.filter(|v| !v.as_os_str().is_empty())
		.context("explicit private parent directory required")
}
async fn migrations(db: &mut PgConnection) -> Result<Vec<Migration>> {
	let rows = sqlx::query(
		"SELECT version,sha256 FROM edda_catalog.schema_migration \
		ORDER BY version LIMIT 65",
	)
	.fetch_all(db)
	.await?;
	ensure!(rows.len() <= 64, "backup migration manifest exceeds bound");
	rows.into_iter()
		.map(|row| {
			let m = Migration {
				version: row.get("version"),
				sha256: row.get("sha256"),
			};
			ensure!(
				m.version > 0 && digest(&m.sha256),
				"invalid migration manifest"
			);
			Ok(m)
		})
		.collect()
}
async fn alone(db: &mut PgConnection) -> Result<()> {
	let mut tx = metadata_scope(db).await?;
	let count: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM pg_catalog.pg_stat_activity \
		WHERE datname=pg_catalog.current_database() \
		AND pid<>pg_catalog.pg_backend_pid() \
		AND backend_type='client backend'",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		count == 0,
		"another program is connected to the database; stop the services and close other \
		connections before a backup or a restore"
	);
	tx.commit().await?;
	Ok(())
}
fn archive_lock(path: &Path) -> Result<File> {
	files::directory(path)?;
	let path = path.join("store.lock");
	files::regular(&path, 0)?;
	let file = OpenOptions::new().read(true).write(true).open(path)?;
	file.try_lock().context(
		"a program such as the API server is using the archive; stop it before the backup",
	)?;
	Ok(file)
}

async fn commander_present(db: &mut PgConnection) -> Result<bool> {
	let mut tx = metadata_scope(db).await?;
	let present =
		sqlx::query_scalar("SELECT pg_catalog.to_regnamespace('edda_commander') IS NOT NULL")
			.fetch_one(&mut *tx)
			.await?;
	tx.commit().await?;
	Ok(present)
}
async fn commander_snapshot(
	db: &mut PgConnection,
	profile_id: uuid::Uuid,
	path: &Path,
	lock: &File,
	limits: &BackupLimits,
	marker: Option<&[u8]>,
) -> Result<BackupSnapshot> {
	edd_commander::use_commander(&mut *db, profile_id).await?;
	edd_commander::verify_backup_archive(
		db,
		path,
		lock,
		&RebindLimits {
			max_files: limits.max_files,
			max_records: limits.max_records,
			max_archive_bytes: limits.max_archive_bytes,
			max_seconds: limits.tool_seconds,
		},
		marker,
	)
	.await
}
async fn commander_role_audit(db: &mut PgConnection, expected: &BackupSnapshot) -> Result<()> {
	edd_commander::use_commander(&mut *db, expected.profile.profile_id).await?;
	let status = crate::audit_commander_profile(db).await?;
	ensure!(
		status.roles == expected.roles && status.profile_id == expected.profile.profile_id,
		"commander role binding differs from backup authority"
	);
	Ok(())
}
async fn verify_copied_commander(
	db: &mut PgConnection,
	path: &Path,
	limits: &BackupLimits,
	expected: &BackupSnapshot,
	id: uuid::Uuid,
) -> Result<()> {
	let lock_path = path.join("store.lock");
	let marker_path = path.join(".restore-incomplete");
	let lock = files::private_file(&lock_path)?;
	lock.try_lock()?;
	let marker = format!("edda-copy-verification-v1:{id}\n");
	let mut marker_file = files::private_file(&marker_path)?;
	marker_file.write_all(marker.as_bytes())?;
	marker_file.sync_all()?;
	files::sync(path)?;
	ensure!(
		commander_snapshot(
			db,
			expected.profile.profile_id,
			path,
			&lock,
			limits,
			Some(marker.as_bytes())
		)
		.await?
			== *expected,
		"copied commander authority differs from SQL snapshot"
	);
	// These two files were created only in our unpublished private staging tree.
	ensure!(
		fs::read(&marker_path)? == marker.as_bytes(),
		"owned copy-verification marker changed"
	);
	fs::remove_file(marker_path)?;
	fs::remove_file(lock_path)?;
	files::sync(path)?;
	Ok(())
}

/// Reads the companion files of an archive, if it has any. They must be from the collector of
/// the commander, if there is one.
fn companion_of(
	archive: &Path,
	limits: &BackupLimits,
	commander: Option<&BackupSnapshot>,
) -> Result<Option<companion::Snapshot>> {
	let collector = commander.map(|commander| commander.profile.collector_id.as_str());
	companion::snapshot(archive, limits, collector)
}

/// Locks the archive of every commander but the first.
fn further_sources<'a>(
	enrolled: &'a [EnrolledCommander],
	options: &'a BackupOptions,
) -> Result<Vec<further::Source<'a>>> {
	let others = enrolled.get(1..).unwrap_or_default();
	ensure!(
		others.len() <= MAX_FURTHER,
		"a backup holds at most {} commanders",
		1 + MAX_FURTHER
	);
	let ids: Vec<_> = others.iter().map(|other| &other.commander_id).collect();
	let paths = further::directories(&ids, &options.further)?;
	ensure!(
		options.service_connect.iter().all(|authorization| enrolled
			.iter()
			.any(|commander| commander.profile_id == authorization.profile_id)),
		"service-CONNECT authorization profile changed"
	);
	let authorized: HashSet<_> = options
		.service_connect
		.iter()
		.map(|authorization| authorization.profile_id)
		.collect();
	ensure!(
		authorized.len() == options.service_connect.len(),
		"a commander has more than one service-CONNECT authorization"
	);
	others
		.iter()
		.zip(paths)
		.map(|(commander, path)| {
			further::Source::open(commander, path, &options.service_connect, &options.limits)
				.with_context(|| further::named(&commander.commander_id))
		})
		.collect()
}

/// Saves the database and the archives in a new folder.
///
/// See the [module documentation](self#making-a-backup) for what to do before. `db` is a
/// connection of the operator without an open transaction. It must be the only connection
/// to the database.
///
/// The bundle appears under its name only when it is complete. Before that it has a
/// temporary name in the same folder. The archives are compared with the database, so a
/// damaged archive makes the backup fail. The result is a report. Its `backup_id` is also in
/// the bundle.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - another client is connected to the database, an archive is in use, or an import or a
///   download is not finished,
/// - the output folder exists already, or there is not enough free space,
/// - an archive is missing, belongs to another commander, or differs from the database,
/// - an archive has unexpected files, or other users have access to it,
/// - the database has other schemas than those of this crate, or its roles have other
///   rights than they should,
/// - a login has the right to connect by name and is not in
///   [`BackupOptions::service_connect`],
/// - something exceeds [`BackupOptions::limits`].
pub async fn backup(db: &mut PgConnection, options: &BackupOptions) -> Result<Value> {
	for authorization in &options.service_connect {
		authorization.validate()?;
	}
	options.limits.validate()?;
	edd_pg_session::ensure_idle_connection(db)
		.await
		.context("backup requires its own idle SQL connection")?;
	ensure!(
		files::absent(&options.output_dir)?,
		"the output folder {} already exists; choose a new name",
		options.output_dir.display()
	);
	let endpoint = tools::Endpoint::read(db, &options.local).await?;
	let has_commander = commander_present(db).await?;
	ensure!(
		options.service_connect.is_empty() || has_commander,
		"service-CONNECT capture requires a prepared commander authority"
	);

	// The locks keep the archives unchanged until the bundle is published.
	let enrolled = edd_commander::enrolled_commanders(db).await?;
	let further = further_sources(&enrolled, options)?;
	let archive_lock = archive_lock(&options.archive_dir)?;
	files::paths(&options.archive_dir, &options.limits, has_commander)?;

	let output_parent = parent(&options.output_dir)?;
	let mut all_archives = options.limits.clone();
	all_archives.max_archive_bytes = all_archives
		.max_archive_bytes
		.saturating_mul(1 + u64::try_from(further.len())?);
	files::space_preflight(output_parent, None, &all_archives)?;
	let temp = files::Temp::new(output_parent)?;
	tools::versions(&endpoint, &temp.path).await?;
	alone(db).await?;

	let bundle = temp.path.join("bundle");
	let capture = Capture {
		options,
		endpoint: &endpoint,
		backup_id: uuid::Uuid::new_v4(),
		has_commander,
		first: enrolled.first(),
		archive_lock: &archive_lock,
		further: &further,
		temp: &temp.path,
		bundle: &bundle,
	};
	let mut snapshot = db.begin().await?;
	let captured = capture.run(&mut snapshot).await;
	let manifest = finish(snapshot, captured).await?;

	ensure!(
		files::absent(&options.output_dir)?,
		"backup output appeared during capture"
	);
	files::publish(&bundle, &options.output_dir)?;
	files::sync(output_parent)?;
	Ok(backup_report(&manifest))
}

/// What [`backup`] returns.
fn backup_report(manifest: &Manifest) -> Value {
	let raw_files = manifest
		.archive
		.iter()
		.filter(|entry| !entry.path.starts_with("companion/"))
		.count();
	let service_logins = manifest.service_logins();
	let companion = manifest.companion.as_ref();
	let market_history = companion.and_then(|state| state.market_history.as_ref());
	json!({
		"status": "backed_up",
		"backup_id": manifest.backup_id,
		"database_bytes": manifest.database.bytes,
		"raw_records": manifest.raw_records,
		"raw_files": raw_files,
		"archive_files": manifest.archive.len(),
		"further_commanders": manifest.further.len(),
		"quiesced": true,
		"ownership_and_acl_preserved": service_logins == 0,
		"managed_object_ownership_and_acl_preserved": true,
		"credentials_copied": false,
		"activated": false,
		"source_service_connect_excluded": service_logins,
		"source_service_connect_restored": false,
		"companion_directory_included": companion.is_some(),
		"companion_files": companion.map_or(0, |state| state.files),
		"companion_bytes": companion.map_or(0, |state| state.bytes),
		"market_history_files": market_history.map_or(0, |history| history.files),
	})
}

/// Restores a bundle into an empty database and new archive folders.
///
/// See the module documentation for [what to do before and after](self#restoring), and for
/// [which bundles to trust](self#trust). `db` is a connection of the operator to the empty
/// database, without an open transaction. It must be the only one.
///
/// Afterwards, the function compares the archives, the commanders, the applied migrations
/// and the roles with the bundle. The rows of the catalog are not compared one by one. The
/// result is a report.
/// Its `status` is `restored_commander_quarantined` if the bundle has commanders, who all
/// need a rebind, and otherwise `restored_offline`.
///
/// If it fails after it has begun to write, the new folders and the content of the
/// database can stay, for the operator to look at. Delete both before you try again.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the database is not empty, has the wrong name or owner, or other clients are
///   connected,
/// - the PostgreSQL server has another major version than that of the original,
/// - an archive folder exists already, or there is not enough free space,
/// - the bundle is damaged, or something in it exceeds [`RestoreOptions::limits`],
/// - a role of the bundle exists already and can log in, has a special right such as
///   creating databases, or belongs to another role,
/// - the result differs from the bundle.
pub async fn restore(db: &mut PgConnection, options: &RestoreOptions) -> Result<Value> {
	options.limits.validate()?;
	edd_pg_session::ensure_idle_connection(db)
		.await
		.context("restore requires its own idle SQL connection")?;
	ensure!(
		files::absent(&options.archive_dir)?,
		"the archive folder {} already exists; choose a new name",
		options.archive_dir.display()
	);
	let manifest = read_manifest(&options.bundle_dir, &options.limits)?;
	let further_ids: Vec<_> = manifest
		.further
		.iter()
		.map(further::Further::commander_id)
		.collect();
	let further_paths = further::directories(&further_ids, &options.further)?;
	let endpoint = tools::Endpoint::read(db, &options.local).await?;
	ensure!(
		endpoint.operator == manifest.source_operator && endpoint.major == manifest.postgres_major,
		"the restore needs PostgreSQL {} and the database user {}, as the backup had them",
		manifest.postgres_major,
		manifest.source_operator
	);
	restoring::check_target(db, &endpoint).await?;
	let archive_parent = parent(&options.archive_dir)?;
	files::space_preflight(
		archive_parent,
		Some((&endpoint.data_dir, manifest.database_bytes)),
		&options.limits,
	)?;

	// Prepare everything in temporary folders beside the new archives.
	let temp = files::Temp::new(archive_parent)?;
	tools::versions(&endpoint, &temp.path).await?;
	let dump = temp.path.join("database.dump");
	restoring::copy_dump(options, &manifest, &dump)?;
	let archive = temp.path.join("archive");
	restoring::copy_first_archive(options, &manifest, &archive)?;
	let index = restoring::index_first_archive(options, &manifest)?;
	let marker = edd_commander::restore_marker(manifest.backup_id);
	let lock = restoring::quarantine(&archive, &marker)?;
	let targets = manifest
		.further
		.iter()
		.zip(further_paths)
		.map(|(further, path)| {
			further::Target::prepare(further, &options.bundle_dir, path, &options.limits, &marker)
				.with_context(|| further::named(further.commander_id()))
		})
		.collect::<Result<Vec<_>>>()?;
	let list = tools::restore_list(&endpoint, &dump, &temp.path).await?;
	restoring::prepare_roles(db, &endpoint, &manifest).await?;

	// Publish durable raw input before the SQL transaction can commit; its store
	// lock remains held and target DB CONNECT remains closed throughout.
	restoring::publish_first_archive(&archive, &options.archive_dir)?;
	for target in &targets {
		target
			.publish()
			.with_context(|| further::named(target.commander_id()))?;
	}
	restoring::load_database(&endpoint, &dump, &list, &temp.path, &options.limits).await?;

	// Database-wide TOC entries are excluded and access is closed again before
	// any operator inspection; no service enrollment/activation is performed.
	let restored = Restored {
		options,
		manifest: &manifest,
		endpoint: &endpoint,
		lock: &lock,
		marker: &marker,
		index: index.as_ref(),
		targets: &targets,
	};
	let imports = restored.check(db).await?;
	restored.end_quarantine()?;
	drop(targets);
	drop(lock);
	Ok(restoring::report(&manifest, &imports))
}
