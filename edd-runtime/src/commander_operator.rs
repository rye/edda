//! Sets up and maintains the index of a commander's journal, for an operator.
//!
//! [`edd_commander`] explains the index, its terms, and what each step does. This module
//! has the commands for it, `eddington catalog runtime commander`, and the step that is
//! needed after a [restore](crate::backup). Stop the server before any command that
//! changes something.
//!
//! # Setting up a commander
//!
//! The archive must exist already. The server creates it with the first lines of the
//! collector, while it still works without the index.
//!
//! 1. [`Command::Configure`] stores the profile and creates the tables and roles. An
//!    [example](#example) of the file with the profile is below.
//! 2. [`Command::Bootstrap`] indexes the files of the archive.
//! 3. [`Command::NewGeneration`] begins a generation, and [`Command::Rebuild`] processes the
//!    journal with it. If the time runs out, that is an error: repeat it. A report means that
//!    the end was reached. The first commander in a database needs parser version 1, which
//!    is the default.
//! 4. [`Command::Activate`] makes the generation the active one.
//! 5. [`Command::PrepareApi`] creates the authority of the commander.
//! 6. [`Command::AuthorizeLogin`] prepares a login for each of the three capabilities.
//! 7. Write the authority and the three logins into a file, and name it in the setting
//!    `commander_sql_config` of the server. The crate `edd-ingest-api` describes the file.
//!
//! After step 5, a parser upgrade can follow at once. Use the commands `lifecycle setup`,
//! `lifecycle setup-abort-builds` and `parser setup`, and then the steps of
//! [`commander_parser`](crate::commander_parser).
//!
//! For a second commander, [`Command::SetupSeveral`] is needed once before. It needs the
//! same three setups. A commander after that can begin with the newest parser.
//!
//! # Which commander
//!
//! With one commander in the database, a command is for this one. With several,
//! [`execute`] needs the name, unless the command itself has a profile ID or an authority.
//!
//! # Example
//!
//! The file for [`Command::Configure`] has the fields of [`CommanderProfile`]. The IDs must
//! fit the archive: `collector_id` is the one in the server's settings, and `stream_id` is
//! in the file `enrollment.json` of the archive. `commander_id` is the one in the server's
//! settings, by default `local`. Make up a new UUID for `profile_id`. The limits cannot be
//! raised later.
//!
//! The file with the limits for reading an archive has the fields of
//! [`RebindLimits`](edd_commander::RebindLimits). Here they have their highest values.
//!
//! ```
//! use edd_commander::{CommanderProfile, RebindLimits};
//!
//! let profile: CommanderProfile = serde_json::from_str(r#"{
//!     "profile_id": "6f0f2d0e-3a7c-4a53-9c1b-0d5b8a1f7e42",
//!     "commander_id": "local",
//!     "collector_id": "gaming-pc",
//!     "stream_id": "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed",
//!     "max_history_records": 5000000,
//!     "max_raw_bytes": 68719476736,
//!     "max_archive_bytes": 137438953472,
//!     "max_artifacts": 1000000,
//!     "checkpoint": {
//!         "max_bytes": 1048576,
//!         "max_material_items_per_category": 1024,
//!         "max_material_name_bytes": 256,
//!         "max_exploration_systems": 4096,
//!         "max_exploration_bodies_per_system": 1024,
//!         "max_warning_codes": 64
//!     }
//! }"#)?;
//! profile.validate()?;
//!
//! let limits: RebindLimits = serde_json::from_str(r#"{
//!     "max_files": 32768,
//!     "max_records": 1000000,
//!     "max_archive_bytes": 137438953472,
//!     "max_seconds": 60
//! }"#)?;
//! limits.validate()?;
//! # Ok::<(), anyhow::Error>(())
//! ```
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
/// A command for the index of a commander's journal.
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Change the commander to a newer version of the journal parser.
	Parser {
		/// What to do.
		#[command(subcommand)]
		command: crate::commander_parser::Command,
	},
	/// Limit the number of generations, and delete those that are no longer needed.
	Lifecycle {
		/// What to do.
		#[command(subcommand)]
		command: crate::commander_lifecycle::Command,
	},
	/// Enroll a commander: store their profile, and create the tables and roles.
	///
	/// Neither the profile nor the names of the roles can be changed later. Repeat it with the
	/// same files after an update.
	Configure {
		/// JSON file with the profile, at most 16 KiB: the IDs of the commander, collector and
		/// stream, and the limits. The stream ID is in enrollment.json in the archive folder.
		#[arg(long)]
		profile_file: PathBuf,
		/// JSON file with the names of the four roles: owner, ingest, reader and interest. Without
		/// it, the roles get standard names, or names made from those of the first commander.
		#[arg(long)]
		role_file: Option<PathBuf>,
	},
	/// List the commanders in this database.
	List,
	/// Let this database hold several commanders. Stop the API and take a verified
	/// backup first.
	SetupSeveral {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Check the roles of the commander and their rights, and show how the commander is set up.
	Audit,
	/// Give a login one capability for the commander, and create the login if it is missing.
	///
	/// It gets no password. Set up its authentication and its right to connect in PostgreSQL.
	AuthorizeLogin {
		/// The name of the login. It must begin with `edda_` or `edd_`, and have only lowercase
		/// letters, digits and underscores.
		#[arg(long)]
		login: String,
		/// What the login is for.
		#[arg(long, value_enum)]
		capability: crate::CommanderCapability,
		/// The profile ID of the commander. The command fails if it is another one.
		#[arg(long)]
		expected_profile_id: String,
	},
	/// Check a login that authorize-login has prepared. It changes nothing.
	AuditLogin {
		/// The name of the login. It must begin with `edda_` or `edd_`, and have only lowercase
		/// letters, digits and underscores.
		#[arg(long)]
		login: String,
		/// What the login is for.
		#[arg(long, value_enum)]
		capability: crate::CommanderCapability,
		/// The profile ID of the commander. The command fails if it is another one.
		#[arg(long)]
		expected_profile_id: String,
	},
	/// Create the authority with which the server can add records. Do this after activate.
	///
	/// The report is the authority. The server needs it in the file that its setting
	/// `commander_sql_config` names.
	PrepareApi {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// How long it may take, in seconds: 1 to 60.
		#[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=60))]
		max_seconds: u32,
	},
	/// Give a restored copy of the archive and database an authority of its own.
	///
	/// The server refuses the copy before that. It doesn't start a service, and gives no login
	/// the right to connect. If it is interrupted, run it again.
	RebindPhysical {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the authority of the original. It is the file .commander-authority in
		/// the commander's archive folder of the backup.
		#[arg(long)]
		expected_authority_file: PathBuf,
		/// The `backup_id` of the backup. It is in manifest.json of the backup, and in its
		/// report.
		#[arg(long)]
		expected_backup_id: String,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Index all files that the archive already has. A report means that all are indexed.
	///
	/// If the time runs out, it fails, and can be repeated. It then reads all files again, but
	/// has less to write.
	Bootstrap {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// How long it may take, in seconds: 1 to 60.
		#[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=60))]
		max_seconds: u32,
	},
	/// Begin a new generation: the state of the commander, computed from the first record.
	///
	/// It isn't active. The report has its ID, for the rebuild command.
	NewGeneration {
		/// The version of the parser. The first commander of a database needs 1, the default,
		/// until "parser setup" was done. The report of that command lists the versions. After
		/// that, normally give the newest.
		#[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..=i64::from(edd_commander_state::MATERIAL_SPEND_PARSER_VERSION)))]
		parser_version: u32,
	},
	/// Process the journal with a new generation. A report means that the end was reached.
	///
	/// If the time runs out, it fails. Repeat it then, and it goes on where it stopped.
	Rebuild {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// The ID of the generation, as new-generation has printed it.
		#[arg(long)]
		generation_id: String,
		/// How long it may take, in seconds: 1 to 60.
		#[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=60))]
		max_seconds: u32,
	},
	/// Make a finished generation the active one, while setting up a commander.
	///
	/// After prepare-api, use "parser upgrade" instead. It doesn't start the server.
	Activate {
		/// The ID of the generation, as new-generation has printed it.
		#[arg(long)]
		generation_id: String,
		/// The ID of the generation that is active now. Leave it out if none is. The command fails
		/// if it is another one.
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
/// Runs a command, and returns its report.
///
/// `db` is a connection of the operator without an open transaction. `named` is the
/// commander's ID. It can be `None` if [the commander is clear](self#which-commander).
///
/// # Errors
///
/// Returns an error if the commander is not clear or not in the database, if a file in the
/// command cannot be read, is larger than 16 KiB or has the wrong content, or if the
/// function behind the command fails.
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
/// Gives a restored copy of a commander's archive and database an authority of its own.
///
/// Before that, the server refuses the copy. It is needed for each commander after a
/// [restore](crate::backup::restore).
///
/// - `path` is the restored archive folder.
/// - `expected` is the authority of the original.
/// - `marker` proves that the copy comes from the backup that the operator means. Compute it
///   with [`edd_commander::restore_marker`] from the backup's ID. It must be equal to the
///   content of the file `.restore-incomplete` in the folder.
///
/// It calls [`edd_commander::perform_physical_rebind_with_hook`] after checking the roles
/// with [`audit_commander_profile`](crate::audit_commander_profile). See there for what
/// happens, and for how to go on after an interruption. If the database holds several
/// commanders, choose one before with [`edd_commander::use_commander`].
///
/// # Errors
///
/// Returns an error if the check of the roles fails, if `expected` belongs to another
/// commander, or for the reasons of that function.
pub async fn rebind_commander_physical(
	db: &mut PgConnection,
	path: &Path,
	expected: &edd_commander::ApiAuthority,
	marker: &[u8],
	limits: &edd_commander::RebindLimits,
) -> Result<edd_commander::RebindOutcome> {
	rebind_commander_physical_with_hook(db, path, expected, marker, limits, |_| Ok(())).await
}
/// Like [`rebind_commander_physical`], but calls `hook` after each stage.
///
/// This is for tests of a crash. If `hook` returns an error, the call stops there.
///
/// # Errors
///
/// Returns an error if `hook` does, or for the same reasons as
/// `rebind_commander_physical`.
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
