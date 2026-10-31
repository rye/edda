//! Explicit offline maintenance only. Default API authority remains unchanged.
use anyhow::{Result, ensure};
use clap::Subcommand;
use edda_commander::{CommanderProfile, CommanderRoles};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs::File, io::Read, path::PathBuf};
#[derive(Debug, Subcommand)]
pub enum Command {
    Parser {
        #[command(subcommand)]
        command: crate::commander_parser::Command,
    },
    /// Explicit bounded policy and retired-checkpoint reclamation workflow.
    Lifecycle {
        #[command(subcommand)]
        command: crate::commander_lifecycle::Command,
    },
    Configure {
        #[arg(long)]
        profile_file: PathBuf,
        #[arg(long)]
        role_file: Option<PathBuf>,
    },
    Audit,
    /// Enroll one SQL login; authentication and CONNECT remain separately managed.
    AuthorizeLogin {
        #[arg(long)]
        login: String,
        #[arg(long, value_enum)]
        capability: crate::CommanderCapability,
        #[arg(long)]
        expected_profile_id: String,
    },
    /// Audit existing enrollment without changing a role, grant, password or CONNECT.
    AuditLogin {
        #[arg(long)]
        login: String,
        #[arg(long, value_enum)]
        capability: crate::CommanderCapability,
        #[arg(long)]
        expected_profile_id: String,
    },
    /// Explicitly prepare a legacy archive for the optional SQL API backend.
    PrepareApi {
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=60))]
        max_seconds: u32,
    },
    /// Explicit quarantined restore step. Never grants CONNECT or starts services.
    RebindPhysical {
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long)]
        expected_authority_file: PathBuf,
        #[arg(long)]
        expected_backup_id: String,
        #[arg(long)]
        limits_file: PathBuf,
    },
    Bootstrap {
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=60))]
        max_seconds: u32,
    },
    /// Record the current binary's supported versions in a new inactive generation.
    NewGeneration {
        #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..=3))]
        parser_version: u32,
    },
    Rebuild {
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long)]
        generation_id: String,
        #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=60))]
        max_seconds: u32,
    },
    /// SQL profile activation only; never starts/reconfigures the default API.
    Activate {
        #[arg(long)]
        generation_id: String,
        #[arg(long)]
        expected_active: Option<String>,
    },
}
fn read<T: DeserializeOwned>(path: PathBuf) -> Result<T> {
    let mut bytes = vec![];
    File::open(path)?.take(16385).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16384,
        "commander configuration document exceeds16KiB"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
    match command {
        Command::Parser { command } => crate::commander_parser::execute(db, command).await,
        Command::Lifecycle { command } => crate::commander_lifecycle::execute(db, command).await,
        Command::Configure {
            profile_file,
            role_file,
        } => {
            let profile: CommanderProfile = read(profile_file)?;
            let roles: CommanderRoles = if let Some(file) = role_file {
                read(file)?
            } else {
                CommanderRoles::default()
            };
            crate::configure_commander_profile(db, &profile, &roles).await
        }
        Command::Audit => crate::audit_commander_profile(db).await,
        Command::AuditLogin {
            login,
            capability,
            expected_profile_id,
        } => {
            crate::audit_commander_login(
                db,
                &login,
                capability,
                uuid::Uuid::parse_str(&expected_profile_id)?,
            )
            .await
        }
        Command::AuthorizeLogin {
            login,
            capability,
            expected_profile_id,
        } => {
            crate::authorize_commander_login(
                db,
                &login,
                capability,
                uuid::Uuid::parse_str(&expected_profile_id)?,
            )
            .await
        }
        Command::PrepareApi {
            archive_dir,
            max_seconds,
        } => {
            crate::audit_commander_profile(db).await?;
            Ok(serde_json::to_value(
                edda_commander::prepare_api(db, &archive_dir, max_seconds).await?,
            )?)
        }
        Command::RebindPhysical {
            archive_dir,
            expected_authority_file,
            expected_backup_id,
            limits_file,
        } => {
            let expected: edda_commander::ApiAuthority = read(expected_authority_file)?;
            let limits: edda_commander::RebindLimits = read(limits_file)?;
            let id = uuid::Uuid::parse_str(&expected_backup_id)?;
            let marker = format!("edda-restore-v1:{id}\n");
            Ok(serde_json::to_value(
                rebind_commander_physical(db, &archive_dir, &expected, marker.as_bytes(), &limits)
                    .await?,
            )?)
        }
        Command::Bootstrap {
            archive_dir,
            max_seconds,
        } => edda_commander::bootstrap_archive(db, &archive_dir, max_seconds).await,
        Command::NewGeneration { parser_version } => {
            let id =
                edda_commander::new_generation(db, parser_version, edda_commander::REDUCER_VERSION)
                    .await?;
            Ok(json!({"generation_id":id,"state":"building","default_api_activated":false}))
        }
        Command::Rebuild {
            archive_dir,
            generation_id,
            max_seconds,
        } => {
            edda_commander::replay_generation(db, &archive_dir, generation_id.parse()?, max_seconds)
                .await
        }
        Command::Activate {
            generation_id,
            expected_active,
        } => {
            edda_commander::activate_runtime_generation(
                db,
                generation_id.parse()?,
                expected_active.map(|id| id.parse()).transpose()?,
            )
            .await
        }
    }
}
pub async fn rebind_commander_physical(
    db: &mut PgConnection,
    path: &std::path::Path,
    expected: &edda_commander::ApiAuthority,
    marker: &[u8],
    limits: &edda_commander::RebindLimits,
) -> Result<edda_commander::RebindOutcome> {
    rebind_commander_physical_with_hook(db, path, expected, marker, limits, |_| Ok(())).await
}
pub async fn rebind_commander_physical_with_hook<F>(
    db: &mut PgConnection,
    path: &std::path::Path,
    expected: &edda_commander::ApiAuthority,
    marker: &[u8],
    limits: &edda_commander::RebindLimits,
    hook: F,
) -> Result<edda_commander::RebindOutcome>
where
    F: FnMut(edda_commander::RebindStage) -> Result<()>,
{
    edda_pg_session::ensure_idle_connection(db).await?;
    let status = crate::audit_commander_profile(db).await?;
    ensure!(
        status["profile_id"] == expected.profile_id.to_string(),
        "physical rebind profile differs from audited authority"
    );
    edda_commander::perform_physical_rebind_with_hook(db, path, expected, marker, limits, hook)
        .await
}
