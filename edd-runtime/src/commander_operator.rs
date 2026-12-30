//! Explicit offline maintenance only. Default API authority remains unchanged.
use anyhow::{Result, ensure};
use clap::Subcommand;
use edd_commander::{CommanderProfile, CommanderRoles};
use edd_commander_state::REDUCER_VERSION;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
};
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
	/// List the commanders in this database.
	List,
	/// Let this database hold several commanders. Stop the API and take a verified
	/// backup first.
	SetupSeveral {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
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
		#[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..=i64::from(edd_commander_state::MATERIAL_SPEND_PARSER_VERSION)))]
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
/// Makes the connection work with the commander that the operator named. A
/// command that expects a profile or an authority names the commander too.
async fn choose(db: &mut PgConnection, named: Option<&str>, command: &Command) -> Result<()> {
	// Authorize before opening any operator document.
	crate::commander_roles::operator(db).await?;
	let expected = match command {
		// It names the commander in its profile.
		Command::Configure { .. } | Command::List => return Ok(()),
		Command::AuthorizeLogin {
			expected_profile_id,
			..
		}
		| Command::AuditLogin {
			expected_profile_id,
			..
		} => Some(uuid::Uuid::parse_str(expected_profile_id)?),
		Command::RebindPhysical {
			expected_authority_file,
			..
		} => Some(read::<edd_commander::ApiAuthority>(expected_authority_file.clone())?.profile_id),
		_ => None,
	};
	if let (None, Some(profile_id)) = (named, expected) {
		return edd_commander::use_commander(db, profile_id).await;
	}
	edd_commander::choose_commander(db, named).await?;
	Ok(())
}
async fn list(db: &mut PgConnection) -> Result<Value> {
	Ok(json!({
		"commanders": edd_commander::enrolled_commanders(db).await?,
		"several_supported": edd_commander::several_commanders(db).await?,
	}))
}
async fn setup_several(
	db: &mut PgConnection,
	archive_dir: &Path,
	limits_file: PathBuf,
) -> Result<Value> {
	crate::audit_commander_profile(db).await?;
	let limits = read(limits_file)?;
	let outcome = edd_commander::setup_several_commanders(db, archive_dir, &limits).await?;
	crate::audit_commander_profile(db).await?;
	Ok(outcome)
}
async fn configure(
	db: &mut PgConnection,
	named: Option<&str>,
	profile_file: PathBuf,
	role_file: Option<PathBuf>,
) -> Result<Value> {
	let profile: CommanderProfile = read(profile_file)?;
	ensure!(
		named.is_none_or(|named| named == profile.commander_id.as_str()),
		"--commander differs from the commander in the profile file"
	);
	let roles: CommanderRoles = if let Some(file) = role_file {
		read(file)?
	} else {
		crate::default_commander_roles(db, profile.profile_id).await?
	};
	crate::configure_commander_profile(db, &profile, &roles).await
}
/// Runs one operation for the commander with the ID `named`. The name can be
/// left out if the database holds one commander.
///
/// # Errors
/// Returns an error if the commander is not clear, or if the selected operation
/// rejects its arguments or fails.
pub async fn execute(
	db: &mut PgConnection,
	named: Option<&str>,
	command: Command,
) -> Result<Value> {
	choose(db, named, &command).await?;
	match command {
		Command::List => list(db).await,
		Command::SetupSeveral {
			archive_dir,
			limits_file,
		} => setup_several(db, &archive_dir, limits_file).await,
		Command::Parser { command } => crate::commander_parser::execute(db, command).await,
		Command::Lifecycle { command } => crate::commander_lifecycle::execute(db, command).await,
		Command::Configure {
			profile_file,
			role_file,
		} => configure(db, named, profile_file, role_file).await,
		Command::Audit => Ok(serde_json::to_value(
			crate::audit_commander_profile(db).await?,
		)?),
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
				edd_commander::prepare_api(db, &archive_dir, max_seconds).await?,
			)?)
		}
		Command::RebindPhysical {
			archive_dir,
			expected_authority_file,
			expected_backup_id,
			limits_file,
		} => {
			let expected: edd_commander::ApiAuthority = read(expected_authority_file)?;
			let limits: edd_commander::RebindLimits = read(limits_file)?;
			let id = uuid::Uuid::parse_str(&expected_backup_id)?;
			let marker = edd_commander::restore_marker(id);
			Ok(serde_json::to_value(
				rebind_commander_physical(db, &archive_dir, &expected, marker.as_bytes(), &limits)
					.await?,
			)?)
		}
		Command::Bootstrap {
			archive_dir,
			max_seconds,
		} => edd_commander::bootstrap_archive(db, &archive_dir, max_seconds).await,
		Command::NewGeneration { parser_version } => {
			let id = edd_commander::new_generation(db, parser_version, REDUCER_VERSION).await?;
			Ok(json!({"generation_id":id,"state":"building","default_api_activated":false}))
		}
		Command::Rebuild {
			archive_dir,
			generation_id,
			max_seconds,
		} => {
			edd_commander::replay_generation(db, &archive_dir, generation_id.parse()?, max_seconds)
				.await
		}
		Command::Activate {
			generation_id,
			expected_active,
		} => {
			edd_commander::activate_runtime_generation(
				db,
				generation_id.parse()?,
				expected_active.map(|id| id.parse()).transpose()?,
			)
			.await
		}
	}
}
/// Binds the commander's database to the archive that was restored with it from a backup.
///
/// # Errors
/// Returns an error if rebind evidence, authority checks, or the database transaction fail.
pub async fn rebind_commander_physical(
	db: &mut PgConnection,
	path: &Path,
	expected: &edd_commander::ApiAuthority,
	marker: &[u8],
	limits: &edd_commander::RebindLimits,
) -> Result<edd_commander::RebindOutcome> {
	rebind_commander_physical_with_hook(db, path, expected, marker, limits, |_| Ok(())).await
}
/// Like [`rebind_commander_physical`], with a hook after each stage.
///
/// # Errors
/// Returns an error if rebind evidence, authority checks, the hook, or the database
/// transaction fail.
pub async fn rebind_commander_physical_with_hook<F>(
	db: &mut PgConnection,
	path: &Path,
	expected: &edd_commander::ApiAuthority,
	marker: &[u8],
	limits: &edd_commander::RebindLimits,
	hook: F,
) -> Result<edd_commander::RebindOutcome>
where
	F: FnMut(edd_commander::RebindStage) -> Result<()>,
{
	edd_pg_session::ensure_idle_connection(db).await?;
	let status = crate::audit_commander_profile(db).await?;
	ensure!(
		status.profile_id == expected.profile_id,
		"physical rebind profile differs from audited authority"
	);
	edd_commander::perform_physical_rebind_with_hook(db, path, expected, marker, limits, hook).await
}
