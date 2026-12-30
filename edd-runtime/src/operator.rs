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

#[derive(Debug, clap::Args)]
pub struct BackupConnection {
	#[arg(long)]
	pg_bin_dir: PathBuf,
	#[arg(long)]
	pg_socket_dir: PathBuf,
	#[arg(long, required = true)]
	same_host_untunneled_unix_socket: bool,
	/// Optional finite size/time bounds; no SQL credentials are accepted here.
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
/// The raw archives of a backup or a restore.
#[derive(Debug, clap::Args)]
#[group(required = true, multiple = false)]
pub struct Archives {
	/// The archive, if the database holds one commander or none.
	#[arg(long)]
	archive_dir: Option<PathBuf>,
	/// The archive of one commander, as ID=DIRECTORY. Repeat it for each of several.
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
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Optional private checkpoint profile; explicit offline actions only.
	Commander {
		/// The commander ID. Needed once the database holds several commanders.
		#[arg(long, global = true)]
		commander: Option<String>,
		#[command(subcommand)]
		command: crate::commander_operator::Command,
	},
	Migrate,
	/// Create NOLOGIN capability/owner roles and bind protected SQL ports.
	ConfigureRoles {
		#[arg(long)]
		role_file: Option<PathBuf>,
	},
	RoleStatus,
	/// Quiesced trusted local backup; refuses active raw stores and leases.
	Backup {
		#[command(flatten)]
		connection: BackupConnection,
		#[command(flatten)]
		archives: Archives,
		#[arg(long)]
		output_dir: PathBuf,
		/// Explicit version1 commander login/profile authorization; source CONNECT only, never restored access.
		/// Repeat it for each commander that needs one.
		#[arg(long)]
		commander_service_connect_file: Vec<PathBuf>,
	},
	/// Restore a trusted bundle into an empty generated target; never activates it.
	Restore {
		#[command(flatten)]
		connection: BackupConnection,
		#[arg(long)]
		bundle_dir: PathBuf,
		#[command(flatten)]
		archives: Archives,
	},
	/// Measure retained PostgreSQL heap/index costs; never downloads or deletes data.
	Storage {
		#[arg(long)]
		exact_catalog_counts: bool,
	},
	/// Display operator-only local PG host metadata for explicit attestation.
	ResourceHost,
	/// Install explicit finite resource budgets. No automatic policy defaults.
	ResourceConfigure {
		#[arg(long)]
		policy_file: PathBuf,
	},
	/// Measure attested local disk headroom and commit pressure hysteresis.
	ResourceObserve,
	/// Aggregate admission status. Does not measure disk or delete anything.
	ResourceStatus,
	/// Report advisory storage readiness for a proposed import as JSON.
	ImportReadiness {
		#[command(flatten)]
		growth: ImportGrowth,
	},
	/// List at most two outstanding acquisition commitments for crash recovery.
	ResourceReservations,
	/// Release a known acquisition commitment; does not remove any files.
	ResourceRelease {
		#[arg(long)]
		reservation_id: String,
	},
	/// Explicitly authorize a distinct restricted login; no password is handled.
	AuthorizeLogin {
		#[arg(long)]
		login: String,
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
/// Runs an operator command, and returns its report.
///
/// # Errors
/// Returns an error if the selected operator command rejects its arguments or fails.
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
