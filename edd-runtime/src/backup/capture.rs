//! The part of a backup that needs one unchanging view of the database.
//!
//! All queries, the comparisons with the archives, and `pg_dump` see the database as it was
//! at the same moment. For this, everything here runs in one transaction, whose snapshot is
//! exported to `pg_dump`.
use super::{
	BackupOptions, CommanderServiceConnect, commander_role_audit, commander_snapshot, companion,
	companion_of, files, further,
	manifest::{Entry, Manifest, format_version},
	migrations, roles, service_connect,
	tools::{self, Endpoint},
	verify_copied_commander,
};
use crate::{RoleSet, roles::lock_public_data};
use anyhow::{Context, Result, ensure};
use edd_commander::{BackupSnapshot, EnrolledCommander};
use edd_private_journal::ArchiveIndex;
use serde_json::Value;
use sqlx::PgConnection;
use std::{fs::File, path::Path};

/// What is saved, and where it is written.
pub(super) struct Capture<'a> {
	pub options: &'a BackupOptions,
	pub endpoint: &'a Endpoint,
	pub backup_id: uuid::Uuid,
	/// Whether the database has the schema of the commanders. Then the archive has an
	/// authority file.
	pub has_commander: bool,
	/// The commander who was enrolled first, whose archive is
	/// [`BackupOptions::archive_dir`].
	pub first: Option<&'a EnrolledCommander>,
	/// The lock of that archive, which the caller holds.
	pub archive_lock: &'a File,
	/// The archives of all other commanders, which are locked too.
	pub further: &'a [further::Source<'a>],
	/// The folder of this backup for files that are not part of the bundle.
	pub temp: &'a Path,
	/// The unfinished bundle. The folder does not exist yet.
	pub bundle: &'a Path,
}

/// What the first archive contains according to the database and its own files.
struct FirstArchive {
	/// What the database says about the commander. `None` if it has none.
	commander: Option<BackupSnapshot>,
	companion: Option<companion::Snapshot>,
}

/// The journal records of the first archive.
struct JournalRecords {
	count: u64,
	/// The report about the copy of the records in the database.
	mirror: Value,
	/// Whether each record was read to get this. Then the copied archive is read as well.
	/// Otherwise the count comes from the snapshot of the commander, which has compared the
	/// records already.
	scanned: bool,
}

impl Capture<'_> {
	/// Writes the complete bundle, with the manifest as its last file.
	///
	/// `db` must be in a transaction that has not run a statement yet. The caller ends it.
	pub(super) async fn run(&self, db: &mut PgConnection) -> Result<Manifest> {
		let options = self.options;
		freeze(db).await?;
		let readiness = edd_ingestion::restore_source_readiness(db).await?;
		let broad = edd_ingestion::broad_restore::snapshot(db).await?;
		let first = self.first_archive(db).await?;
		ensure!(
			readiness.is_quiescent(),
			"an import is running, or disk space is still reserved; finish or release that before the backup"
		);
		let mut services = self.first_services(db, &first).await?;
		let mut further = Vec::new();
		for source in self.further {
			let (state, logins) = source
				.audit(db, &options.limits, self.endpoint)
				.await
				.with_context(|| further::named(source.commander_id()))?;
			further.push(state);
			services.extend(logins);
		}
		let (roles, reader_login) = self.audit_roles(db, &first, &further, &services).await?;
		let records = self.journal_records(db, &first).await?;
		let database_bytes = self.database_bytes(db).await?;
		let catalog_generation = edd_catalog::catalog_generation(db).await?;
		let migrations = migrations(db).await?;
		let exported_snapshot = export_snapshot(db).await?;

		let archive = self
			.copy_archives(db, &first, &records, &mut further)
			.await?;
		self.dump_database(&exported_snapshot).await?;

		// The archives must still be as they were when they were compared with the database.
		files::verify_archive(
			&options.archive_dir,
			&archive,
			&options.limits,
			self.has_commander,
		)?;
		let database = self.describe_dump()?;
		self.verify_companion_and_further(&first, &further)?;

		let service_connect = self.first_service_connect();
		let manifest = Manifest {
			format_version: format_version(
				service_connect.is_some(),
				first.companion.is_some(),
				!further.is_empty(),
			),
			backup_id: self.backup_id,
			source_database: self.endpoint.database.clone(),
			source_operator: self.endpoint.operator.clone(),
			source_system_identifier: self.endpoint.system.clone(),
			postgres_major: self.endpoint.major,
			exported_snapshot,
			roles,
			source_reader_login: reader_login,
			database_bytes,
			catalog_generation,
			migrations,
			broad: Some(broad),
			commander: first.commander,
			mirror: records.mirror,
			raw_records: records.count,
			database,
			archive,
			limits: options.limits.clone(),
			source_service_connect: service_connect.cloned(),
			companion: first.companion,
			further,
		};
		manifest.write(self.bundle)?;
		Ok(manifest)
	}

	/// The logins of the first commander's services that may keep the right to connect.
	fn first_service_connect(&self) -> Option<&CommanderServiceConnect> {
		let first = self.first?;
		self.options
			.service_connect
			.iter()
			.find(|authorization| authorization.profile_id == first.profile_id)
	}

	/// Compares the first archive with the database.
	async fn first_archive(&self, db: &mut PgConnection) -> Result<FirstArchive> {
		let commander = if self.has_commander {
			let first = self.first.context("the commander schema has no profile")?;
			let snapshot = commander_snapshot(
				db,
				first.profile_id,
				&self.options.archive_dir,
				self.archive_lock,
				&self.options.limits,
				None,
			)
			.await
			.with_context(|| further::named(&first.commander_id))?;
			Some(snapshot)
		} else {
			None
		};
		let companion = companion_of(
			&self.options.archive_dir,
			&self.options.limits,
			commander.as_ref(),
		)?;
		Ok(FirstArchive {
			commander,
			companion,
		})
	}

	/// Audits the logins of the first commander's services, and returns their names.
	async fn first_services(
		&self,
		db: &mut PgConnection,
		first: &FirstArchive,
	) -> Result<Vec<String>> {
		let Some(authorization) = self.first_service_connect() else {
			return Ok(Vec::new());
		};
		let commander = first
			.commander
			.as_ref()
			.context("service-CONNECT authorization needs a commander snapshot")?;
		service_connect::audit(db, authorization, commander, self.endpoint).await
	}

	/// Checks the rights of all roles. `services` are the logins that may connect by name.
	///
	/// Returns the roles for the public data, and whether their reader can log in.
	async fn audit_roles(
		&self,
		db: &mut PgConnection,
		first: &FirstArchive,
		further: &[further::Further],
		services: &[String],
	) -> Result<(RoleSet, bool)> {
		let commander_roles: Vec<_> = first
			.commander
			.iter()
			.chain(further.iter().map(|further| &further.commander))
			.map(|commander| &commander.roles)
			.collect();
		let (roles, reader_login) =
			roles::read(db, self.endpoint, &commander_roles, services).await?;
		let audit = crate::verify_bound_configuration(db, &roles).await?;
		ensure!(
			audit.reader_can_log_in == reader_login,
			"backup role audit changed"
		);
		// Those of the further commanders were audited with their archives.
		if let Some(commander) = &first.commander {
			commander_role_audit(db, commander).await?;
			if let Some(authorization) = self.first_service_connect() {
				authorization.validate_manifest(commander, &roles, &self.endpoint.operator)?;
			}
		}
		Ok((roles, reader_login))
	}

	/// Counts the records of the first archive, and compares them with their copy in the
	/// database if it has one.
	async fn journal_records(
		&self,
		db: &mut PgConnection,
		first: &FirstArchive,
	) -> Result<JournalRecords> {
		let scanned =
			first.commander.is_none() || edd_private_journal::archive_mirror_present(db).await?;
		let records = match &first.commander {
			Some(commander) if !scanned => JournalRecords {
				count: commander.indexed_records,
				mirror: edd_private_journal::no_archive_mirror(),
				scanned,
			},
			commander => {
				let (count, mirror) = self.scan_records(db, &self.options.archive_dir).await?;
				if let Some(commander) = commander {
					ensure!(
						count == commander.indexed_records,
						"commander raw/mirror record count differs"
					);
				}
				JournalRecords {
					count,
					mirror,
					scanned,
				}
			}
		};
		ensure!(
			serde_json::to_vec(&records.mirror)?.len() <= 16384,
			"mirror report exceeds bound"
		);
		Ok(records)
	}

	/// Reads every record of an archive. Returns their number and the report about their copy
	/// in the database.
	async fn scan_records(&self, db: &mut PgConnection, archive: &Path) -> Result<(u64, Value)> {
		let archive = ArchiveIndex::scan(archive, self.options.limits.max_records as usize)?;
		let count = archive.source_records() as u64;
		let mirror = edd_private_journal::verify_archive_mirror(db, &archive).await?;
		Ok((count, mirror))
	}

	/// The size of the database with its indexes, which must be within the limit.
	async fn database_bytes(&self, db: &mut PgConnection) -> Result<u64> {
		let bytes: i64 =
			sqlx::query_scalar("SELECT pg_catalog.pg_database_size(pg_catalog.current_database())")
				.fetch_one(db)
				.await?;
		let bytes = u64::try_from(bytes).context("database exceeds explicit backup bound")?;
		ensure!(
			bytes <= self.options.limits.max_database_bytes,
			"database exceeds explicit backup bound"
		);
		Ok(bytes)
	}

	/// Creates the bundle with a copy of each archive, and compares the copies with the
	/// database as the originals were.
	///
	/// Returns the files of the first archive. Those of the others are added to `further`.
	async fn copy_archives(
		&self,
		db: &mut PgConnection,
		first: &FirstArchive,
		records: &JournalRecords,
		further: &mut [further::Further],
	) -> Result<Vec<Entry>> {
		let limits = &self.options.limits;
		let copy = self.bundle.join("archive");
		files::private_dir(self.bundle)?;
		let entries =
			files::copy_archive(&self.options.archive_dir, &copy, limits, self.has_commander)?;
		ensure!(
			companion_of(&copy, limits, first.commander.as_ref())? == first.companion,
			"copied companion authority differs from source"
		);
		if let Some(commander) = &first.commander {
			verify_copied_commander(db, &copy, limits, commander, self.backup_id).await?;
		}
		for (source, further) in self.further.iter().zip(further) {
			source
				.copy(db, further, self.bundle, limits, self.backup_id)
				.await
				.with_context(|| further::named(source.commander_id()))?;
		}
		if records.scanned {
			let (count, mirror) = self.scan_records(db, &copy).await?;
			ensure!(
				count == records.count && mirror == records.mirror,
				"copied raw authority does not match SQL snapshot"
			);
		}
		Ok(entries)
	}

	/// Lets `pg_dump` write the database into the bundle, as `exported_snapshot` shows it.
	async fn dump_database(&self, exported_snapshot: &str) -> Result<()> {
		let mut command = self.endpoint.command("pg_dump")?;
		command
			.arg("--format=custom")
			.arg("--no-password")
			.arg("--lock-wait-timeout=2s")
			.arg("--snapshot")
			.arg(exported_snapshot)
			.arg("--dbname")
			.arg(&self.endpoint.database);
		if self.endpoint.major >= 17 {
			command
				.arg("--exclude-extension")
				.arg(roles::UNDUMPED_EXTENSION);
		}
		tools::run(
			command,
			&self.bundle.join("database.dump"),
			&self.temp.join("dump.err"),
			self.options.limits.max_dump_bytes,
			u64::from(self.options.limits.tool_seconds),
		)
		.await
	}

	/// The size and the digest of the dump, for the manifest.
	fn describe_dump(&self) -> Result<Entry> {
		let (bytes, sha256) = files::hash(
			&self.bundle.join("database.dump"),
			self.options.limits.max_dump_bytes,
		)?;
		ensure!(bytes > 0, "empty database backup refused");
		Ok(Entry {
			path: "database.dump".into(),
			bytes,
			sha256,
		})
	}

	/// Checks that the original archives did not change: the companion files of the first one,
	/// and all files of the others.
	fn verify_companion_and_further(
		&self,
		first: &FirstArchive,
		further: &[further::Further],
	) -> Result<()> {
		let limits = &self.options.limits;
		ensure!(
			companion_of(&self.options.archive_dir, limits, first.commander.as_ref())?
				== first.companion,
			"source companion authority changed during capture"
		);
		for (source, further) in self.further.iter().zip(further) {
			source
				.verify_unchanged(further, limits)
				.with_context(|| further::named(source.commander_id()))?;
		}
		Ok(())
	}
}

/// Makes the transaction see the database as it is now, and keeps imports from starting.
async fn freeze(db: &mut PgConnection) -> Result<()> {
	// PostgreSQL accepts this only before the first query.
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='30s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *db)
		.await?;
	lock_public_data(db).await
}

/// Makes the snapshot of this transaction available to `pg_dump`, and returns its name.
async fn export_snapshot(db: &mut PgConnection) -> Result<String> {
	let exported: String = sqlx::query_scalar("SELECT pg_catalog.pg_export_snapshot()")
		.fetch_one(db)
		.await?;
	ensure!(
		exported.len() <= 128 && exported.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
		"invalid exported snapshot identity"
	);
	Ok(exported)
}
