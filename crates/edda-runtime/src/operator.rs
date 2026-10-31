use crate::{RoleSet, authorize_login, configure_roles, role_status};
use anyhow::{Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs::File, io::Read, path::PathBuf};
#[derive(Debug, Clone, ValueEnum)]
pub enum Capability {
    Cache,
    Importer,
    Reader,
}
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
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Optional private checkpoint profile; explicit offline actions only.
    Commander {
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
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        /// Explicit version1 commander login/profile authorization; source CONNECT only, never restored access.
        #[arg(long)]
        commander_service_connect_file: Option<PathBuf>,
    },
    /// Restore a trusted bundle into an empty generated target; never activates it.
    Restore {
        #[command(flatten)]
        connection: BackupConnection,
        #[arg(long)]
        bundle_dir: PathBuf,
        #[arg(long)]
        archive_dir: PathBuf,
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
        capability: Capability,
    },
}
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
    match command {
        Command::Commander { command } => crate::commander_operator::execute(db, command).await,
        Command::Migrate => {
            crate::migrate(db).await?;
            Ok(json!({"migrations":edda_catalog::migration_versions(db).await?,"status":"applied"}))
        }
        Command::RoleStatus => role_status(db).await,
        Command::Backup {
            connection,
            archive_dir,
            output_dir,
            commander_service_connect_file,
        } => {
            if commander_service_connect_file.is_some() {
                // Authorize before opening any newly selected operator document.
                crate::audit_commander_profile(db).await?;
            }
            let (local, limits) = connection.options()?;
            let options = crate::backup::BackupOptions {
                local,
                archive_dir,
                output_dir,
                limits,
            };
            if let Some(file) = commander_service_connect_file {
                crate::backup::backup_with_commander_service_connect_file(db, &options, &file).await
            } else {
                crate::backup::backup(db, &options).await
            }
        }
        Command::Restore {
            connection,
            bundle_dir,
            archive_dir,
        } => {
            let (local, limits) = connection.options()?;
            crate::backup::restore(
                db,
                &crate::backup::RestoreOptions {
                    local,
                    bundle_dir,
                    archive_dir,
                    limits,
                },
            )
            .await
        }
        Command::ResourceHost => edda_ingestion::local_resource_identity(db).await,
        Command::ResourceConfigure { policy_file } => {
            let mut raw = vec![];
            File::open(policy_file)?.take(16385).read_to_end(&mut raw)?;
            ensure!(raw.len() <= 16384, "resource policy document exceeds bound");
            edda_ingestion::configure_resource_policy(db, &serde_json::from_slice(&raw)?).await
        }
        Command::ResourceObserve => edda_ingestion::observe_resources(db).await,
        Command::ResourceStatus => edda_ingestion::resource_admission(db, 0, 0, 0).await,
        Command::ResourceReservations => edda_ingestion::resource_reservations(db).await,
        Command::ResourceRelease { reservation_id } => {
            edda_ingestion::release_resources(db, reservation_id.parse()?).await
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
            authorize_login(
                db,
                &login,
                match capability {
                    Capability::Cache => "cache",
                    Capability::Importer => "importer",
                    Capability::Reader => "reader",
                },
            )
            .await
        }
    }
}
