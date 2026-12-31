//! Limits how many generations a commander has, and deletes those that are no longer
//! needed, for an operator.
//!
//! A *generation* is the state of a commander, computed with one version of the parser.
//! [`edd_commander`] explains the terms, and what each step does. There are two tasks:
//!
//! - To free the space of retired generations, call
//!   [`commander_setup_generation_lifecycle`] once, then
//!   [`commander_plan_generation_reclaim`] and
//!   [`commander_reclaim_generation_checkpoints`].
//! - To give up a generation that was not finished, also call
//!   [`commander_setup_generation_abort`] once, then [`commander_plan_generation_abort`]
//!   and [`commander_abort_building_generations`].
//!
//! The server must be stopped. The functions here are those of [`edd_commander`] with one
//! addition: they first check the roles and their rights with
//! [`audit_commander_profile`](crate::audit_commander_profile). So use these if the database
//! was set up with this crate, as it always is with the commands. [`Command`] offers them on
//! the command line, as `eddington catalog runtime commander lifecycle`.
//!
//! Each function needs a connection of the operator without an open transaction. If the
//! database holds several commanders, choose one before with
//! [`edd_commander::use_commander`].
//!
//! An [example](crate::commander_operator#example) shows the file for `--limits-file`.
use anyhow::{Result, ensure};
use clap::Subcommand;
use edd_commander::{
	GenerationAbortPlan, GenerationLifecycleStatus, GenerationPolicy, GenerationPolicyRequest,
	GenerationReclaimPlan, GenerationUsage, RebindLimits,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::PgConnection;
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
};
use uuid::Uuid;
async fn authorize(db: &mut PgConnection) -> Result<()> {
	edd_pg_session::ensure_idle_connection(db).await?;
	crate::audit_commander_profile(db).await?;
	Ok(())
}
/// Like [`edd_commander::setup_generation_lifecycle`], after an audit of the commander's
/// roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_setup_generation_lifecycle(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationPolicy> {
	authorize(db).await?;
	edd_commander::setup_generation_lifecycle(db, path, limits).await
}
/// Like [`edd_commander::generation_lifecycle_status`], after an audit of the commander's
/// roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_generation_lifecycle_status(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationLifecycleStatus> {
	authorize(db).await?;
	edd_commander::generation_lifecycle_status(db, path, limits).await
}
/// Like [`edd_commander::configure_generation_policy`], after an audit of the commander's
/// roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_configure_generation_policy(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	request: &GenerationPolicyRequest,
) -> Result<GenerationPolicy> {
	authorize(db).await?;
	edd_commander::configure_generation_policy(db, path, limits, request).await
}
/// Like [`edd_commander::plan_generation_reclaim`], after an audit of the commander's
/// roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_plan_generation_reclaim(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	ids: &[Uuid],
) -> Result<GenerationReclaimPlan> {
	authorize(db).await?;
	edd_commander::plan_generation_reclaim(db, path, limits, ids).await
}
/// Like [`edd_commander::reclaim_generation_checkpoints`], after an audit of the
/// commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_reclaim_generation_checkpoints(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationReclaimPlan,
) -> Result<Value> {
	authorize(db).await?;
	edd_commander::reclaim_generation_checkpoints(db, path, limits, plan).await
}
/// Like [`edd_commander::setup_generation_abort`], after an audit of the commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_setup_generation_abort(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationUsage> {
	authorize(db).await?;
	edd_commander::setup_generation_abort(db, path, limits).await
}
/// Like [`edd_commander::plan_generation_abort`], after an audit of the commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_plan_generation_abort(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	ids: &[Uuid],
) -> Result<GenerationAbortPlan> {
	authorize(db).await?;
	edd_commander::plan_generation_abort(db, path, limits, ids).await
}
/// Like [`edd_commander::abort_building_generations`], after an audit of the commander's
/// roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_abort_building_generations(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationAbortPlan,
) -> Result<Value> {
	authorize(db).await?;
	edd_commander::abort_building_generations(db, path, limits, plan).await
}
/// A command for the generations of a commander.
///
/// Each is for an operator, while the server is stopped.
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Prepare the database for giving up unfinished generations. Needed once, after setup.
	SetupAbortBuilds {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Plan to give up generations that were not finished. It changes nothing.
	///
	/// Save the printed plan in a file, for the abort command.
	PlanAbort {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// The ID of a generation. Repeat the option for up to three.
		#[arg(long="generation-id",required=true,num_args=1..=3)]
		generation_ids: Vec<String>,
	},
	/// Carry out a plan of plan-abort. The generations can't be continued afterwards.
	Abort {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// The file with the plan, as it was printed.
		#[arg(long)]
		plan_file: PathBuf,
	},
	/// Prepare the database for limits on generations and for freeing space. Needed once.
	Setup {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Show how many generations there are, their limits, and the fence that configure needs.
	Status {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Change how many generations there may be.
	Configure {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// JSON file with version, fence, `resident_limit` and `metadata_limit`. The fence is that of
		/// the status command, and shows that nothing has changed since.
		#[arg(long)]
		request_file: PathBuf,
	},
	/// Plan to delete the saved states of retired generations. It deletes nothing.
	///
	/// Save the printed plan in a file, for the reclaim command.
	Plan {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// The ID of a generation. Repeat the option for up to three.
		#[arg(long="generation-id",required=true,num_args=1..=3)]
		generation_ids: Vec<String>,
	},
	/// Carry out a plan of the plan command, and delete the saved states.
	Reclaim {
		/// The archive folder of the commander.
		#[arg(long)]
		archive_dir: PathBuf,
		/// JSON file with the limits for reading the archive: `max_files`, `max_records`,
		/// `max_archive_bytes` and `max_seconds`.
		#[arg(long)]
		limits_file: PathBuf,
		/// The file with the plan, as it was printed.
		#[arg(long)]
		plan_file: PathBuf,
	},
}
fn read<T: DeserializeOwned>(path: PathBuf) -> Result<T> {
	let mut bytes = Vec::new();
	File::open(path)?.take(16385).read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= 16384,
		"lifecycle operator document exceeds16KiB"
	);
	Ok(serde_json::from_slice(&bytes)?)
}
/// Runs a command for the generations of a commander, and returns its report.
///
/// `db` is a connection of the operator without an open transaction. If the database
/// holds several commanders, choose one before with [`edd_commander::use_commander`].
///
/// # Errors
///
/// Returns an error if a file in the command cannot be read, is larger than 16 KiB or has
/// the wrong content, or if the function behind the command fails.
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	// Authorize before observing any operator document or filesystem authority.
	authorize(db).await?;
	match command {
		Command::SetupAbortBuilds {
			archive_dir,
			limits_file,
		} => Ok(serde_json::to_value(
			commander_setup_generation_abort(db, &archive_dir, &read(limits_file)?).await?,
		)?),
		Command::PlanAbort {
			archive_dir,
			limits_file,
			generation_ids,
		} => {
			let ids = generation_ids
				.iter()
				.map(|id| Uuid::parse_str(id))
				.collect::<std::result::Result<Vec<_>, _>>()?;
			Ok(serde_json::to_value(
				commander_plan_generation_abort(db, &archive_dir, &read(limits_file)?, &ids)
					.await?,
			)?)
		}
		Command::Abort {
			archive_dir,
			limits_file,
			plan_file,
		} => {
			commander_abort_building_generations(
				db,
				&archive_dir,
				&read(limits_file)?,
				&read(plan_file)?,
			)
			.await
		}
		Command::Setup {
			archive_dir,
			limits_file,
		} => Ok(serde_json::to_value(
			commander_setup_generation_lifecycle(db, &archive_dir, &read(limits_file)?).await?,
		)?),
		Command::Status {
			archive_dir,
			limits_file,
		} => Ok(serde_json::to_value(
			commander_generation_lifecycle_status(db, &archive_dir, &read(limits_file)?).await?,
		)?),
		Command::Configure {
			archive_dir,
			limits_file,
			request_file,
		} => Ok(serde_json::to_value(
			commander_configure_generation_policy(
				db,
				&archive_dir,
				&read(limits_file)?,
				&read(request_file)?,
			)
			.await?,
		)?),
		Command::Plan {
			archive_dir,
			limits_file,
			generation_ids,
		} => {
			let ids = generation_ids
				.iter()
				.map(|id| Uuid::parse_str(id))
				.collect::<std::result::Result<Vec<_>, _>>()?;
			Ok(serde_json::to_value(
				commander_plan_generation_reclaim(db, &archive_dir, &read(limits_file)?, &ids)
					.await?,
			)?)
		}
		Command::Reclaim {
			archive_dir,
			limits_file,
			plan_file,
		} => {
			commander_reclaim_generation_checkpoints(
				db,
				&archive_dir,
				&read(limits_file)?,
				&read(plan_file)?,
			)
			.await
		}
	}
}
