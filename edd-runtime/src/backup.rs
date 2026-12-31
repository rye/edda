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
use crate::RoleSet;
use anyhow::{Context, Result, ensure};
use edd_commander::{BackupSnapshot, CommanderRoles, EnrolledCommander, RebindLimits};
use edd_domain::CommanderId;
use edd_private_journal::ArchiveIndex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
	collections::BTreeSet,
	collections::HashSet,
	fs::{self, File, OpenOptions},
	io::{Read, Write},
	path::{Path, PathBuf},
};
mod companion;
mod files;
mod further;
mod roles;
mod service_connect;
mod tools;
pub use further::CommanderArchive;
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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
	path: String,
	bytes: u64,
	sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Migration {
	version: i32,
	sha256: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
	format_version: u32,
	backup_id: uuid::Uuid,
	source_database: String,
	source_operator: String,
	source_system_identifier: String,
	postgres_major: u32,
	exported_snapshot: String,
	roles: RoleSet,
	source_reader_login: bool,
	database_bytes: u64,
	catalog_generation: i64,
	migrations: Vec<Migration>,
	#[serde(default)]
	broad: Option<edd_ingestion::broad_restore::Snapshot>,
	#[serde(default)]
	commander: Option<BackupSnapshot>,
	mirror: Value,
	raw_records: u64,
	database: Entry,
	archive: Vec<Entry>,
	limits: BackupLimits,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	source_service_connect: Option<CommanderServiceConnect>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	companion: Option<companion::Snapshot>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	further: Vec<further::Further>,
}
impl Manifest {
	fn commander_roles(&self) -> Vec<&CommanderRoles> {
		self.commander
			.iter()
			.chain(self.further.iter().map(|further| &further.commander))
			.map(|commander| &commander.roles)
			.collect()
	}
	fn service_logins(&self) -> usize {
		let first = self.source_service_connect.as_ref();
		first.map_or(0, |authorization| authorization.logins.len())
			+ self
				.further
				.iter()
				.map(further::Further::service_logins)
				.sum::<usize>()
	}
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
async fn mirror_snapshot(
	db: &mut PgConnection,
	path: &Path,
	limits: &BackupLimits,
) -> Result<(u64, Value)> {
	let archive = ArchiveIndex::scan(path, limits.max_records as usize)?;
	let count = archive.source_records() as u64;
	let mirror = edd_private_journal::verify_archive_mirror(db, &archive).await?;
	Ok((count, mirror))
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
#[expect(
	clippy::too_many_lines,
	reason = "locks, one exported snapshot, artifact checks, and durable publication share a single backup workflow"
)]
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
	let enrolled = edd_commander::enrolled_commanders(db).await?;
	let sources = further_sources(&enrolled, options)?;
	let service_connect = match enrolled.first() {
		Some(first) => options
			.service_connect
			.iter()
			.find(|authorization| authorization.profile_id == first.profile_id),
		None => None,
	};
	let archive_lock = archive_lock(&options.archive_dir)?;
	files::paths(&options.archive_dir, &options.limits, has_commander)?;
	let mut total = options.limits.clone();
	total.max_archive_bytes = total
		.max_archive_bytes
		.saturating_mul(1 + u64::try_from(sources.len())?);
	files::space_preflight(parent(&options.output_dir)?, None, &total)?;
	let temp = files::Temp::new(parent(&options.output_dir)?)?;
	tools::versions(&endpoint, &temp.path).await?;
	alone(db).await?;
	let backup_id = uuid::Uuid::new_v4();
	let bundle = temp.path.join("bundle");
	let mut snapshot = db.begin().await?;
	let capture = async {
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
			.execute(&mut *snapshot)
			.await?;
		sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
			.execute(&mut *snapshot)
			.await?;
		sqlx::query("SET LOCAL statement_timeout='30s'")
			.execute(&mut *snapshot)
			.await?;
		sqlx::query("SET LOCAL lock_timeout='2s'")
			.execute(&mut *snapshot)
			.await?;
		sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
			.execute(&mut *snapshot)
			.await?;
		let readiness = edd_ingestion::restore_source_readiness(&mut snapshot).await?;
		let broad = edd_ingestion::broad_restore::snapshot(&mut snapshot).await?;
		let commander = if has_commander {
			let first = enrolled
				.first()
				.context("the commander schema has no profile")?;
			Some(
				commander_snapshot(
					&mut snapshot,
					first.profile_id,
					&options.archive_dir,
					&archive_lock,
					&options.limits,
					None,
				)
				.await
				.with_context(|| further::named(&first.commander_id))?,
			)
		} else {
			None
		};
		let companion = companion::snapshot(
			&options.archive_dir,
			&options.limits,
			commander
				.as_ref()
				.map(|snapshot| snapshot.profile.collector_id.as_str()),
		)?;
		ensure!(
			readiness.is_quiescent(),
			"an import is running, or disk space is still reserved; finish or release that before the backup"
		);
		let mut services = if let Some(authorization) = service_connect {
			service_connect::audit(
				&mut snapshot,
				authorization,
				commander
					.as_ref()
					.context("service-CONNECT authorization needs a commander snapshot")?,
				&endpoint,
			)
			.await?
		} else {
			Vec::new()
		};
		let mut further = Vec::new();
		for source in &sources {
			let (state, logins) = source
				.audit(&mut snapshot, &options.limits, &endpoint)
				.await
				.with_context(|| further::named(source.commander_id()))?;
			further.push(state);
			services.extend(logins);
		}
		let commander_roles: Vec<_> = commander
			.iter()
			.chain(further.iter().map(|further| &further.commander))
			.map(|commander| &commander.roles)
			.collect();
		let (roles, reader_login) =
			roles::read(&mut snapshot, &endpoint, &commander_roles, &services).await?;
		let audit = crate::verify_bound_configuration(&mut snapshot, &roles).await?;
		ensure!(
			audit.reader_can_log_in == reader_login,
			"backup role audit changed"
		);
		if let Some(commander) = &commander {
			commander_role_audit(&mut snapshot, commander).await?;
			if let Some(authorization) = service_connect {
				authorization.validate_manifest(commander, &roles, &endpoint.operator)?;
			}
		}
		let needs_index = commander.is_none()
			|| edd_private_journal::archive_mirror_present(&mut snapshot).await?;
		let unmirrored = commander.as_ref().filter(|_| !needs_index);
		let (raw_records, mirror) = if let Some(commander) = unmirrored {
			(
				commander.indexed_records,
				edd_private_journal::no_archive_mirror(),
			)
		} else {
			let (count, mirror) =
				mirror_snapshot(&mut snapshot, &options.archive_dir, &options.limits).await?;
			if let Some(commander) = &commander {
				ensure!(
					count == commander.indexed_records,
					"commander raw/mirror record count differs"
				);
			}
			(count, mirror)
		};
		ensure!(
			serde_json::to_vec(&mirror)?.len() <= 16384,
			"mirror report exceeds bound"
		);
		let database_bytes: i64 =
			sqlx::query_scalar("SELECT pg_catalog.pg_database_size(pg_catalog.current_database())")
				.fetch_one(&mut *snapshot)
				.await?;
		let database_bytes =
			u64::try_from(database_bytes).context("database exceeds explicit backup bound")?;
		ensure!(
			database_bytes <= options.limits.max_database_bytes,
			"database exceeds explicit backup bound"
		);
		let generation = edd_catalog::catalog_generation(&mut snapshot).await?;
		let migration_list = migrations(&mut snapshot).await?;
		let exported: String = sqlx::query_scalar("SELECT pg_catalog.pg_export_snapshot()")
			.fetch_one(&mut *snapshot)
			.await?;
		ensure!(
			exported.len() <= 128 && exported.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
			"invalid exported snapshot identity"
		);
		files::private_dir(&bundle)?;
		let entries = files::copy_archive(
			&options.archive_dir,
			&bundle.join("archive"),
			&options.limits,
			has_commander,
		)?;
		ensure!(
			companion::snapshot(
				&bundle.join("archive"),
				&options.limits,
				commander
					.as_ref()
					.map(|snapshot| snapshot.profile.collector_id.as_str())
			)? == companion,
			"copied companion authority differs from source"
		);
		if let Some(commander) = &commander {
			verify_copied_commander(
				&mut snapshot,
				&bundle.join("archive"),
				&options.limits,
				commander,
				backup_id,
			)
			.await?;
		}
		for (source, further) in sources.iter().zip(&mut further) {
			source
				.copy(&mut snapshot, further, &bundle, &options.limits, backup_id)
				.await
				.with_context(|| further::named(source.commander_id()))?;
		}
		if needs_index {
			let (count, copied) =
				mirror_snapshot(&mut snapshot, &bundle.join("archive"), &options.limits).await?;
			ensure!(
				count == raw_records && copied == mirror,
				"copied raw authority does not match SQL snapshot"
			);
		}
		let mut command = endpoint.command("pg_dump")?;
		command
			.arg("--format=custom")
			.arg("--no-password")
			.arg("--lock-wait-timeout=2s")
			.arg("--snapshot")
			.arg(&exported)
			.arg("--dbname")
			.arg(&endpoint.database);
		if endpoint.major >= 17 {
			command
				.arg("--exclude-extension")
				.arg(roles::UNDUMPED_EXTENSION);
		}
		let dump = bundle.join("database.dump");
		tools::run(
			command,
			&dump,
			&temp.path.join("dump.err"),
			options.limits.max_dump_bytes,
			u64::from(options.limits.tool_seconds),
		)
		.await?;
		files::verify_archive(
			&options.archive_dir,
			&entries,
			&options.limits,
			has_commander,
		)?;
		let (bytes, sha256) = files::hash(&dump, options.limits.max_dump_bytes)?;
		ensure!(bytes > 0, "empty database backup refused");
		ensure!(
			companion::snapshot(
				&options.archive_dir,
				&options.limits,
				commander
					.as_ref()
					.map(|snapshot| snapshot.profile.collector_id.as_str())
			)? == companion,
			"source companion authority changed during capture"
		);
		for (source, further) in sources.iter().zip(&further) {
			source
				.verify_unchanged(further, &options.limits)
				.with_context(|| further::named(source.commander_id()))?;
		}
		let manifest = Manifest {
			format_version: if !further.is_empty() {
				6
			} else if companion.is_some() {
				5
			} else if service_connect.is_some() {
				4
			} else {
				3
			},
			backup_id,
			source_database: endpoint.database,
			source_operator: endpoint.operator,
			source_system_identifier: endpoint.system,
			postgres_major: endpoint.major,
			exported_snapshot: exported,
			roles,
			source_reader_login: reader_login,
			database_bytes,
			catalog_generation: generation,
			migrations: migration_list,
			broad: Some(broad),
			commander,
			mirror,
			raw_records,
			database: Entry {
				path: "database.dump".into(),
				bytes,
				sha256,
			},
			archive: entries,
			limits: options.limits.clone(),
			source_service_connect: service_connect.cloned(),
			companion,
			further,
		};
		let bytes = serde_json::to_vec_pretty(&manifest)?;
		ensure!(
			bytes.len() <= manifest_bound(manifest.further.len()),
			"backup manifest exceeds bound"
		);
		let mut file = files::private_file(&bundle.join("manifest.json"))?;
		file.write_all(&bytes)?;
		file.sync_all()?;
		files::sync(&bundle)?;
		Ok::<Manifest, anyhow::Error>(manifest)
	}
	.await;
	let manifest = match capture {
		Ok(manifest) => {
			snapshot.commit().await?;
			manifest
		}
		Err(error) => {
			snapshot.rollback().await?;
			return Err(error);
		}
	};
	ensure!(
		files::absent(&options.output_dir)?,
		"backup output appeared during capture"
	);
	files::publish(&bundle, &options.output_dir)?;
	files::sync(parent(&options.output_dir)?)?;
	Ok(
		json!({"status":"backed_up","backup_id":manifest.backup_id,"database_bytes":manifest.database.bytes,"raw_records":manifest.raw_records,"raw_files":manifest.archive.iter().filter(|entry|!entry.path.starts_with("companion/")).count(),"archive_files":manifest.archive.len(),"further_commanders":manifest.further.len(),"quiesced":true,"ownership_and_acl_preserved":manifest.service_logins()==0,"managed_object_ownership_and_acl_preserved":true,"credentials_copied":false,"activated":false,
            "source_service_connect_excluded":manifest.service_logins(),
            "source_service_connect_restored":false,
            "companion_directory_included":manifest.companion.is_some(),"companion_files":manifest.companion.as_ref().map_or(0,|state|state.files),"companion_bytes":manifest.companion.as_ref().map_or(0,|state|state.bytes),"market_history_files":manifest.companion.as_ref().and_then(|state|state.market_history.as_ref()).map_or(0,|history|history.files)}),
	)
}

/// The most commanders in one bundle beside the first one.
const MAX_FURTHER: usize = 15;

/// The size limit of a manifest, which lists the files of every archive.
const fn manifest_bound(further: usize) -> usize {
	8 * 1024 * 1024 * (1 + further)
}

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

fn read_manifest(root: &Path, limits: &BackupLimits) -> Result<Manifest> {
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
		companion::snapshot(
			&root.join("archive"),
			limits,
			m.commander
				.as_ref()
				.map(|snapshot| snapshot.profile.collector_id.as_str())
		)? == m.companion,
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
		.commander
		.iter()
		.chain(manifest.further.iter().map(|further| &further.commander))
		.map(|commander| commander.profile.commander_id.clone())
		.collect())
}

fn validate_manifest_metadata(m: &Manifest, limits: &BackupLimits) -> Result<()> {
	ensure!(
		((m.format_version == 1 && m.broad.is_none() && m.commander.is_none())
			|| (m.format_version == 2 && m.broad.is_some() && m.commander.is_none())
			|| (m.format_version == 3 && m.broad.is_some())
			|| (m.format_version == 4
				&& m.broad.is_some()
				&& m.commander.is_some()
				&& m.source_service_connect.is_some())
			|| (m.format_version == 5 && m.broad.is_some() && m.companion.is_some())
			|| (m.format_version == 6 && m.broad.is_some() && m.commander.is_some()))
			&& (m.format_version == 6) != m.further.is_empty()
			&& (matches!(m.format_version, 4..=6) || m.source_service_connect.is_none())
			&& (m.source_service_connect.is_none() || m.commander.is_some())
			&& (matches!(m.format_version, 5 | 6) || m.companion.is_none())
			&& tools::name(&m.source_database)
			&& tools::name(&m.source_operator)
			&& m.source_system_identifier.len() <= 20
			&& !m.source_system_identifier.is_empty()
			&& m.source_system_identifier
				.bytes()
				.all(|b| b.is_ascii_digit())
			&& m.raw_records <= u64::from(limits.max_records),
		"unsupported or out-of-bound backup manifest"
	);
	m.roles.validate()?;
	m.limits.validate()?;
	if let Some(companion) = &m.companion {
		companion.validate(limits)?;
	}
	if let Some(broad) = &m.broad {
		broad.validate()?;
	}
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
		.commander
		.iter()
		.chain(m.further.iter().map(|further| &further.commander))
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
	ensure!(
		m.database.path == "database.dump"
			&& m.database.bytes > 0
			&& m.database.bytes <= limits.max_dump_bytes
			&& digest(&m.database.sha256)
			&& m.database_bytes <= limits.max_database_bytes
			&& m.migrations.len() <= 64,
		"backup manifest exceeds explicit restore limits"
	);
	validate_entries(&m.archive, m.companion.is_some(), limits)
}

fn validate_entries(entries: &[Entry], companion: bool, limits: &BackupLimits) -> Result<()> {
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
#[expect(
	clippy::too_many_lines,
	reason = "the restore quarantine stays in force across preflight, database restore, and durable postflight"
)]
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
		.map(|further| &further.commander.profile.commander_id)
		.collect();
	let further_paths = further::directories(&further_ids, &options.further)?;
	let endpoint = tools::Endpoint::read(db, &options.local).await?;
	ensure!(
		endpoint.operator == manifest.source_operator && endpoint.major == manifest.postgres_major,
		"the restore needs PostgreSQL {} and the database user {}, as the backup had them",
		manifest.postgres_major,
		manifest.source_operator
	);
	let mut check = metadata_scope(db).await?;
	roles::empty_target(&mut check, &endpoint).await?;
	alone(&mut check).await?;
	check.commit().await?;
	files::space_preflight(
		parent(&options.archive_dir)?,
		Some((&endpoint.data_dir, manifest.database_bytes)),
		&options.limits,
	)?;
	let temp = files::Temp::new(parent(&options.archive_dir)?)?;
	tools::versions(&endpoint, &temp.path).await?;
	let dump = temp.path.join("database.dump");
	let copied = files::copy(
		&options.bundle_dir.join("database.dump"),
		&dump,
		options.limits.max_dump_bytes,
	)?;
	ensure!(
		copied.bytes == manifest.database.bytes && copied.sha256 == manifest.database.sha256,
		"backup changed while preparing restore"
	);
	let raw = temp.path.join("archive");
	let copied = files::copy_archive(
		&options.bundle_dir.join("archive"),
		&raw,
		&options.limits,
		manifest.commander.is_some(),
	)?;
	ensure!(
		serde_json::to_vec(&copied)? == serde_json::to_vec(&manifest.archive)?,
		"raw backup changed while preparing restore"
	);
	ensure!(
		companion::snapshot(
			&raw,
			&options.limits,
			manifest
				.commander
				.as_ref()
				.map(|snapshot| snapshot.profile.collector_id.as_str())
		)? == manifest.companion,
		"companion authority changed while preparing restore"
	);
	let archive = if manifest.commander.is_none() || manifest.mirror["present"] == true {
		Some(ArchiveIndex::scan(
			&options.bundle_dir.join("archive"),
			options.limits.max_records as usize,
		)?)
	} else {
		None
	};
	if let Some(archive) = &archive {
		ensure!(
			archive.source_records() as u64 == manifest.raw_records,
			"restored raw record count mismatch"
		);
	}
	let lock = files::private_file(&raw.join("store.lock"))?;
	lock.try_lock()?;
	let marker = edd_commander::restore_marker(manifest.backup_id);
	let mut marker_file = files::private_file(&raw.join(".restore-incomplete"))?;
	marker_file.write_all(marker.as_bytes())?;
	marker_file.sync_all()?;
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
	let commander_roles = manifest.commander_roles();
	let mut preparation = metadata_scope(db).await?;
	let prepared = async {
		roles::empty_target(&mut preparation, &endpoint).await?;
		roles::prepare(&mut preparation, &manifest.roles, &commander_roles).await?;
		roles::close_connect(
			&mut preparation,
			&endpoint,
			&manifest.roles,
			&commander_roles,
		)
		.await?;
		alone(&mut preparation).await?;
		Ok::<(), anyhow::Error>(())
	}
	.await;
	match prepared {
		Ok(()) => preparation.commit().await?,
		Err(error) => {
			preparation.rollback().await?;
			return Err(error);
		}
	}
	// Publish durable raw input before the SQL transaction can commit; its store
	// lock remains held and target DB CONNECT remains closed throughout.
	ensure!(
		files::absent(&options.archive_dir)?,
		"restore archive appeared during preparation"
	);
	files::sync(&raw)?;
	files::publish(&raw, &options.archive_dir)?;
	files::sync(parent(&options.archive_dir)?)?;
	for target in &targets {
		target
			.publish()
			.with_context(|| further::named(target.commander_id()))?;
	}
	let mut command = endpoint.command("pg_restore")?;
	command
		.arg("--no-password")
		.arg("--single-transaction")
		.arg("--exit-on-error")
		.arg("--dbname")
		.arg(&endpoint.database)
		.arg("--use-list")
		.arg(&list)
		.arg(&dump);
	tools::run(
		command,
		&temp.path.join("restore.out"),
		&temp.path.join("restore.err"),
		65536,
		u64::from(options.limits.tool_seconds),
	)
	.await?;
	// Database-wide TOC entries are excluded and access is closed again before
	// any operator inspection; no service enrollment/activation is performed.
	let mut postflight = metadata_scope(db).await?;
	let checked = async {
		roles::close_connect(
			&mut postflight,
			&endpoint,
			&manifest.roles,
			&commander_roles,
		)
		.await?;
		let audit = crate::verify_bound_configuration(&mut postflight, &manifest.roles).await?;
		ensure!(
			!audit.reader_can_log_in,
			"restored reader unexpectedly permits direct login"
		);
		roles::audit(
			&mut postflight,
			&manifest.roles,
			&endpoint,
			&commander_roles,
			&[],
		)
		.await?;
		ensure!(
			commander_present(&mut postflight).await? == manifest.commander.is_some(),
			"restored commander profile differs from explicit manifest"
		);
		if let Some(commander) = &manifest.commander {
			let verified = commander_snapshot(
				&mut postflight,
				commander.profile.profile_id,
				&options.archive_dir,
				&lock,
				&options.limits,
				Some(marker.as_bytes()),
			)
			.await?;
			ensure!(
				verified == *commander,
				"restored commander checkpoint differs from backup"
			);
			commander_role_audit(&mut postflight, commander).await?;
		}
		for target in &targets {
			target
				.verify(&mut postflight, &options.limits, &marker)
				.await
				.with_context(|| further::named(target.commander_id()))?;
		}
		ensure!(
			migrations(&mut postflight).await? == manifest.migrations
				&& edd_catalog::catalog_generation(&mut postflight).await?
					== manifest.catalog_generation,
			"restored migration/catalog checkpoint mismatch"
		);
		let mirror = if let Some(archive) = &archive {
			edd_private_journal::verify_archive_mirror(&mut postflight, archive).await?
		} else {
			ensure!(
				!edd_private_journal::archive_mirror_present(&mut postflight).await?,
				"unexpected private mirror requires explicit archive verification"
			);
			edd_private_journal::no_archive_mirror()
		};
		ensure!(
			mirror == manifest.mirror,
			"restored raw mirror checkpoint differs from backup"
		);
		let broad_snapshot = edd_ingestion::broad_restore::snapshot(&mut postflight).await?;
		ensure!(
			manifest
				.broad
				.as_ref()
				.map_or(broad_snapshot.runs == 0, |expected| expected
					== &broad_snapshot),
			"restored Broad snapshot differs from backup"
		);
		let readiness = edd_ingestion::quiesce_restored_sources(&mut postflight).await?;
		let broad_recovery = edd_ingestion::broad_restore::quiesce(&mut postflight).await?;
		files::verify_marked_archive(
			&options.archive_dir,
			&manifest.archive,
			&options.limits,
			manifest.commander.is_some(),
		)?;
		ensure!(
			companion::snapshot(
				&options.archive_dir,
				&options.limits,
				manifest
					.commander
					.as_ref()
					.map(|snapshot| snapshot.profile.collector_id.as_str())
			)? == manifest.companion,
			"restored companion authority differs from backup"
		);
		Ok::<_, anyhow::Error>((readiness, broad_recovery))
	}
	.await;
	let (readiness, broad_recovery) = match checked {
		Ok(value) => {
			postflight.commit().await?;
			value
		}
		Err(error) => {
			postflight.rollback().await?;
			return Err(error);
		}
	};
	files::regular(&options.archive_dir.join(".restore-incomplete"), 128)?;
	ensure!(
		fs::read(options.archive_dir.join(".restore-incomplete"))? == marker.as_bytes(),
		"restore quarantine marker changed"
	);
	if manifest.commander.is_none() {
		fs::remove_file(options.archive_dir.join(".restore-incomplete"))?;
		files::sync(&options.archive_dir)?;
	}
	drop(targets);
	drop(lock);
	Ok(
		json!({"status":if manifest.commander.is_some(){"restored_commander_quarantined"}else{"restored_offline"},"backup_id":manifest.backup_id,"raw_records":manifest.raw_records,"further_commanders":manifest.further.len(),"catalog_generation":manifest.catalog_generation,"ownership_and_acl_preserved":manifest.service_logins()==0,"managed_object_ownership_and_acl_preserved":true,
        "service_connect_open":false,"reader_login":false,"credentials_copied":false,"automatic_enrollment":false,"activated":false,"source_readiness":readiness,"fresh_resource_host_review_required":true,
        "owner_metadata_connect_activation_required":true,"service_enrollment_requires_explicit_target_connect":true,
        "source_service_connect_excluded":manifest.service_logins(),"source_service_connect_restored":false,
        "companion_directory_included":manifest.companion.is_some(),"companion_files":manifest.companion.as_ref().map_or(0,|state|state.files),"companion_bytes":manifest.companion.as_ref().map_or(0,|state|state.bytes),"market_history_files":manifest.companion.as_ref().and_then(|state|state.market_history.as_ref()).map_or(0,|history|history.files),"companion_receipts_preserved":manifest.companion.is_some(),
        "broad_recovery":broad_recovery,
        "commander_rebind_required":manifest.commander.is_some(),"quarantine_marker_retained":manifest.commander.is_some(),
        "replay_authority":"restored_filesystem_archive","collector_reupload_required":false}),
	)
}
