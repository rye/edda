//! Explicit, audited operator lifecycle. No default migration or service grant.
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
/// Returns an error if the lifecycle session checks or schema setup fail.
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
/// Returns an error if session checks fail or lifecycle status cannot be read.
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
/// Returns an error if session checks fail or the generation policy is rejected.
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
/// Returns an error if session checks fail or a checkpoint reclaim plan cannot be saved.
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
/// Returns an error if session checks fail or a reclaim plan fails its execution checks.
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
/// Returns an error if session checks or generation abort setup fail.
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
/// Returns an error if session checks fail or an abort plan cannot be saved.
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
/// Returns an error if session checks fail or the abort plan fails execution checks.
pub async fn commander_abort_building_generations(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationAbortPlan,
) -> Result<Value> {
	authorize(db).await?;
	edd_commander::abort_building_generations(db, path, limits, plan).await
}
#[derive(Debug, Subcommand)]
pub enum Command {
	SetupAbortBuilds {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
	},
	PlanAbort {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
		#[arg(long="generation-id",required=true,num_args=1..=3)]
		generation_ids: Vec<String>,
	},
	Abort {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
		#[arg(long)]
		plan_file: PathBuf,
	},
	Setup {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
	},
	Status {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
	},
	Configure {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
		#[arg(long)]
		request_file: PathBuf,
	},
	Plan {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
		#[arg(long="generation-id",required=true,num_args=1..=3)]
		generation_ids: Vec<String>,
	},
	Reclaim {
		#[arg(long)]
		archive_dir: PathBuf,
		#[arg(long)]
		limits_file: PathBuf,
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
/// Runs a command for the lifecycle of generations, and returns its report.
///
/// # Errors
/// Returns an error if the selected lifecycle operation rejects its arguments or fails.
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
