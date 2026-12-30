//! The commands of `eddington catalog runtime`, for the person who looks after the
//! database.
//!
//! [`Command`] is a set of subcommands for [`clap`]. A program includes it in its own
//! command line, connects to the database as the operator, and calls [`execute`]. That
//! returns a report as JSON, for the program to print. `edd-catalog-cli` does this.
//!
//! Each command calls a function of this crate or of `edd-ingestion`. The options are
//! file names and IDs. No command takes a password. The comments on the commands and
//! their fields are also the text that `--help` shows.
use crate::backup::{CommanderArchive, CommanderServiceConnect};
use crate::{RoleSet, ServiceCapability, authorize_login, configure_roles, role_status};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use edd_commander::EnrolledCommander;
use edd_domain::CommanderId;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs::File, io::Read, path::PathBuf};

mod import_readiness;
pub use import_readiness::ImportGrowth;

/// How a backup or a restore reaches PostgreSQL, and its limits.
///
/// The options are `--pg-bin-dir`, `--pg-socket-dir`, `--same-host-untunneled-unix-socket` and
/// `--limits-file`.
#[derive(Debug, clap::Args)]
pub struct BackupConnection {
	/// The folder with `pg_dump` and `pg_restore`, of the same major version as the server.
	#[arg(long)]
	pg_bin_dir: PathBuf,
	/// The folder of the Unix socket on which the PostgreSQL server listens.
	#[arg(long)]
	pg_socket_dir: PathBuf,
	/// Confirms that the socket belongs to a PostgreSQL server on this computer, and is not
	/// forwarded from another one. The program can't detect that.
	#[arg(long, required = true)]
	same_host_untunneled_unix_socket: bool,
	/// JSON file with all limits for size and time, at most 16 KiB. Without it, the default
	/// limits apply, which suit a small database.
	#[arg(long)]
	limits_file: Option<PathBuf>,
}
impl BackupConnection {
	fn options(self) -> Result<(crate::backup::LocalTools, crate::backup::BackupLimits)> {
		let limits = if let Some(path) = self.limits_file {
			let mut bytes = vec![];
			File::open(path)?.take(16385).read_to_end(&mut bytes)?;
			ensure!(bytes.len() <= 16384, "backup limits document exceeds bound");
			serde_json::from_slice(&bytes)?
		} else {
			crate::backup::BackupLimits::default()
		};
		Ok((
			crate::backup::LocalTools {
				bin_dir: self.pg_bin_dir,
				socket_dir: self.pg_socket_dir,
				same_host_untunneled_unix_socket: self.same_host_untunneled_unix_socket,
			},
			limits,
		))
	}
}
/// The archives of a backup or a restore.
///
/// Use either `--archive-dir`, or `--commander-archive` once for each commander.
#[derive(Debug, clap::Args)]
#[group(required = true, multiple = false)]
pub struct Archives {
	/// The archive folder, if the database holds one commander or none. A backup reads it.
	/// A restore creates it, so it must not exist yet.
	#[arg(long)]
	archive_dir: Option<PathBuf>,
	/// The archive folder of one commander, as ID=DIRECTORY. Repeat it for each commander.
	#[arg(long, value_parser = commander_archive)]
	commander_archive: Vec<CommanderArchive>,
}
fn commander_archive(value: &str) -> Result<CommanderArchive> {
	let (id, path) = value
		.split_once('=')
		.context("expected COMMANDER_ID=DIRECTORY")?;
	ensure!(!path.is_empty(), "expected COMMANDER_ID=DIRECTORY");
	Ok(CommanderArchive {
		commander_id: id.parse()?,
		archive_dir: path.into(),
	})
}
impl Archives {
	/// The archive of the first commander, and those of the others.
	fn resolve(self, commanders: &[&CommanderId]) -> Result<(PathBuf, Vec<CommanderArchive>)> {
		if let Some(path) = self.archive_dir {
			let ids: Vec<_> = commanders.iter().map(|id| id.as_str()).collect();
			ensure!(
				commanders.len() <= 1,
				"several commanders need one --commander-archive ID=DIRECTORY each: {}",
				ids.join(", ")
			);
			return Ok((path, Vec::new()));
		}
		let first = commanders
			.first()
			.context("without a commander, use --archive-dir")?;
		let mut further = self.commander_archive;
		let position = further
			.iter()
			.position(|archive| archive.commander_id == **first)
			.with_context(|| {
				let first = first.as_str();
				format!(
					"name the archive of commander {first} with --commander-archive {first}=DIRECTORY"
				)
			})?;
		Ok((further.remove(position).archive_dir, further))
	}
}
/// A command for setting up, checking or backing up the database.
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Set up and maintain the index of a commander's journal.
	Commander {
		/// The commander ID. Needed once the database holds several commanders.
		#[arg(long, global = true)]
		commander: Option<String>,
		/// What to do for the commander.
		#[command(subcommand)]
		command: crate::commander_operator::Command,
	},
	/// Create the tables of the material catalog, or bring them up to date.
	Migrate,
	/// Set up the tables and the database roles of the services. Repeat it after an update.
	///
	/// The roles can't log in. Use authorize-login for that. Their names can't be changed
	/// later.
	ConfigureRoles {
		/// JSON file with the names of all six roles, at most 64 KiB. Without it, the roles get
		/// the standard names.
		#[arg(long)]
		role_file: Option<PathBuf>,
	},
	/// Show the database roles that configure-roles has set up.
	RoleStatus,
	/// Back up the database and the archives of all commanders to a new folder.
	///
	/// Stop the services first. The backup is refused if another program is connected to the
	/// database or uses an archive. It contains no passwords and no settings.
	Backup {
		/// How to reach PostgreSQL, and the limits.
		#[command(flatten)]
		connection: BackupConnection,
		/// The archives to include.
		#[command(flatten)]
		archives: Archives,
		/// The folder to create for the backup. It must not exist yet, and other users must
		/// not have access to the folder that contains it.
		#[arg(long)]
		output_dir: PathBuf,
		/// JSON file that names the logins of one commander's services which may connect to
		/// this database. Without it, such logins make the backup fail. A restored database
		/// doesn't get their access. Repeat the option for each commander that needs one.
		#[arg(long)]
		commander_service_connect_file: Vec<PathBuf>,
	},
	/// Restore a backup into an empty database and new archive folders.
	///
	/// Use it only for a backup that you trust, since PostgreSQL runs the SQL in it. No
	/// service is started, and no login gets access. With a commander, "commander
	/// rebind-physical" must follow.
	Restore {
		/// How to reach PostgreSQL, and the limits.
		#[command(flatten)]
		connection: BackupConnection,
		/// The folder that the backup command has created.
		#[arg(long)]
		bundle_dir: PathBuf,
		/// The archives to create.
		#[command(flatten)]
		archives: Archives,
	},
	/// Show how much space the database and its tables take.
	Storage {
		/// Also count the entries of the catalog. In a large catalog this can exceed the time
		/// limit of 5 seconds, and the command fails.
		#[arg(long)]
		exact_catalog_counts: bool,
	},
	/// Show the facts about the PostgreSQL server that a resource policy must contain.
	ResourceHost,
	/// Store the resource policy: how much space imports may use. There is no default.
	ResourceConfigure {
		/// JSON file with the whole policy, at most 16 KiB.
		#[arg(long)]
		policy_file: PathBuf,
	},
	/// Measure the free and the used space, and store the result for later decisions.
	ResourceObserve,
	/// Show whether an import may start now, from the last measurement. It measures nothing.
	ResourceStatus,
	/// Estimate whether an import of a certain size would fit. It reserves nothing.
	ImportReadiness {
		/// How much the import is expected to add.
		#[command(flatten)]
		growth: ImportGrowth,
	},
	/// List the space that is reserved for downloads, for example after a crash.
	ResourceReservations,
	/// Give up a reservation of space. It deletes no files.
	///
	/// First check the files of the interrupted download, and delete them if necessary. Then
	/// run resource-observe, since the next download needs a new measurement.
	ResourceRelease {
		/// The ID of the reservation, as resource-reservations shows it.
		#[arg(long)]
		reservation_id: String,
	},
	/// Give a login the rights of one service, and create the login if it is missing.
	///
	/// It gets no password. Set up its authentication and its right to connect in PostgreSQL.
	AuthorizeLogin {
		/// The name of the login. It must begin with `edda_` or `edd_`, and have only lowercase
		/// letters, digits and underscores.
		#[arg(long)]
		login: String,
		/// What the login is for.
		#[arg(long, value_enum)]
		capability: ServiceCapability,
	},
}
/// The commanders in the database, and the documents that authorize their logins.
async fn authorized_service_connect(
	db: &mut PgConnection,
	files: &[PathBuf],
) -> Result<(Vec<EnrolledCommander>, Vec<CommanderServiceConnect>)> {
	if !files.is_empty() {
		// Authorize before opening any newly selected operator document.
		edd_pg_session::ensure_idle_connection(db).await?;
		crate::commander_roles::operator(db).await?;
	}
	let enrolled = edd_commander::enrolled_commanders(db).await?;
	if !files.is_empty() {
		for commander in &enrolled {
			edd_commander::use_commander(db, commander.profile_id).await?;
			crate::audit_commander_profile(db).await?;
		}
	}
	let documents = files
		.iter()
		.map(|file| CommanderServiceConnect::read(file))
		.collect::<Result<_>>()?;
	Ok((enrolled, documents))
}
async fn restore(
	db: &mut PgConnection,
	connection: BackupConnection,
	bundle_dir: PathBuf,
	archives: Archives,
) -> Result<Value> {
	let (local, limits) = connection.options()?;
	let commanders = crate::backup::bundled_commanders(&bundle_dir, &limits)?;
	let (archive_dir, further) = archives.resolve(&commanders.iter().collect::<Vec<_>>())?;
	crate::backup::restore(
		db,
		&crate::backup::RestoreOptions {
			local,
			bundle_dir,
			archive_dir,
			further,
			limits,
		},
	)
	.await
}
/// Runs a command, and returns its report.
///
/// `db` must be connected to Eddington's database as an operator, without an open
/// transaction. The database is not chosen by the command. The report is JSON to print
/// for the operator, and its fields depend on the command.
///
/// # Errors
///
/// Returns an error if a file in the command cannot be read, is too large or has the wrong
/// content, or if the function behind the command fails.
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	match command {
		Command::Commander { commander, command } => {
			crate::commander_operator::execute(db, commander.as_deref(), command).await
		}
		Command::Migrate => {
			crate::migrate(db).await?;
			Ok(json!({"migrations":edd_catalog::migration_versions(db).await?,"status":"applied"}))
		}
		Command::RoleStatus => role_status(db).await,
		Command::Backup {
			connection,
			archives,
			output_dir,
			commander_service_connect_file,
		} => {
			let (enrolled, service_connect) =
				authorized_service_connect(db, &commander_service_connect_file).await?;
			let ids: Vec<_> = enrolled.iter().map(|c| &c.commander_id).collect();
			let (archive_dir, further) = archives.resolve(&ids)?;
			let (local, limits) = connection.options()?;
			let options = crate::backup::BackupOptions {
				local,
				archive_dir,
				further,
				output_dir,
				limits,
				service_connect,
			};
			crate::backup::backup(db, &options).await
		}
		Command::Restore {
			connection,
			bundle_dir,
			archives,
		} => restore(db, connection, bundle_dir, archives).await,
		Command::ResourceHost => Ok(serde_json::to_value(
			edd_ingestion::local_resource_identity(db).await?,
		)?),
		Command::ResourceConfigure { policy_file } => {
			let mut raw = vec![];
			File::open(policy_file)?.take(16385).read_to_end(&mut raw)?;
			ensure!(raw.len() <= 16384, "resource policy document exceeds bound");
			let policy = serde_json::from_slice(&raw)?;
			let revision = edd_ingestion::configure_resource_policy(db, &policy).await?;
			Ok(json!({
				"configured": true,
				"revision": revision,
				"fresh_observation_required": true,
				"automatic_eviction": false,
			}))
		}
		Command::ResourceObserve => Ok(serde_json::to_value(
			edd_ingestion::observe_resources(db).await?,
		)?),
		Command::ResourceStatus => Ok(serde_json::to_value(
			edd_ingestion::resource_admission(db, edd_ingestion::ResourceGrowth::default()).await?,
		)?),
		Command::ImportReadiness { growth } => import_readiness::report(db, growth).await,
		Command::ResourceReservations => Ok(json!({
			"reservations": edd_ingestion::resource_reservations(db).await?,
			"release_does_not_delete_files": true,
			"release_requires_fresh_observation": true,
		})),
		Command::ResourceRelease { reservation_id } => {
			let released = edd_ingestion::release_resources(db, reservation_id.parse()?).await?;
			Ok(json!({"released": released, "fresh_observation_required": released}))
		}
		Command::Storage {
			exact_catalog_counts,
		} => crate::storage(db, exact_catalog_counts).await,
		Command::ConfigureRoles { role_file } => {
			let roles = if let Some(path) = role_file {
				let mut raw = vec![];
				File::open(path)?.take(65537).read_to_end(&mut raw)?;
				ensure!(raw.len() <= 65536, "role document exceeds bound");
				serde_json::from_slice(&raw)?
			} else {
				RoleSet::default()
			};
			configure_roles(db, &roles).await
		}
		Command::AuthorizeLogin { login, capability } => {
			authorize_login(db, &login, capability).await
		}
	}
}
