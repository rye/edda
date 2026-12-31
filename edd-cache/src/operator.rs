//! The commands of `eddington catalog cache`, with which an operator manages the cache.
//!
//! Each command calls one function of this crate and reports JSON. Files with input are JSON and
//! have at most 64 KiB.
use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
	time::Duration,
};

/// Which details of a system an eviction plan removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Tier {
	/// The details of its bodies, including their materials.
	BodyDetails,
	/// Only the materials of its bodies.
	BodyMaterials,
}
impl From<Tier> for edd_catalog::retention::EvictionTier {
	fn from(value: Tier) -> Self {
		match value {
			Tier::BodyDetails => Self::BodyDetails,
			Tier::BodyMaterials => Self::BodyMaterials,
		}
	}
}
/// Manage the policy, the demands and the evictions of the detail cache.
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Create or update the database tables of the catalog, the ingestion and the cache.
	Migrate,
	/// Store a new policy. This ends all active demands.
	Configure {
		/// JSON file with the policy.
		#[arg(long)]
		policy_file: PathBuf,
		/// Revision of the policy to replace, as shown by `status`. Leave it out for the first policy.
		#[arg(long)]
		expected_revision: Option<i64>,
	},
	/// Show the policy, the use of resources and the number of demands, without positions.
	Status,
	/// List demands that ended long ago, or remove them with `--execute`.
	PruneDemands {
		/// Only demands that ended at least this long ago, from 3600 (one hour) to 2592000 (30 days).
		#[arg(long, default_value_t = 86400)]
		older_than_seconds: u32,
		/// The largest number of demands to list or remove, from 1 to 256.
		#[arg(long, default_value_t = 100)]
		limit: u32,
		/// Remove the demands instead of only listing them.
		#[arg(long)]
		execute: bool,
	},
	/// Store the commander's interest from a file, as the API server reported it.
	Interest {
		/// JSON file with the interest.
		#[arg(long)]
		projection_file: PathBuf,
	},
	/// Accept an interest from another generation of the commander's data, after a review.
	ReconcileInterest {
		/// JSON file with the new interest, the expected revisions, both generations, who decided and why.
		#[arg(long)]
		request_file: PathBuf,
	},
	/// List the last decisions about generations, newest first, without positions.
	InterestReconciliations {
		/// The largest number of decisions to list, from 1 to 100.
		#[arg(long, default_value_t = 20)]
		limit: u32,
	},
	/// Keep the details of a system and load them first, or stop doing so with `--remove`.
	Pin {
		/// Database id of the system. This is not its address in the game.
		#[arg(long)]
		system_id: i64,
		/// Remove the pin.
		#[arg(long)]
		remove: bool,
	},
	/// Do one pass of the controller now: check the demands, request work and renew the protection.
	Tick,
	/// Renew the protection and plan an eviction of some systems. Never deletes rows.
	Plan {
		/// Database id of a system. Can be given up to 100 times.
		#[arg(long, required = true, num_args = 1..=100)]
		system_id: Vec<i64>,
		/// Which details to remove.
		#[arg(long, value_enum)]
		tier: Tier,
		/// The largest number of rows that the plan can remove.
		#[arg(long, default_value_t = 10000)]
		max_rows: u32,
	},
	/// Plan an eviction of some systems, but only if the database is too large. Never deletes rows.
	WatermarkPlan {
		/// Database id of a system. Can be given up to 100 times.
		#[arg(long, required = true, num_args = 1..=100)]
		system_id: Vec<i64>,
		/// Which details to remove.
		#[arg(long, value_enum)]
		tier: Tier,
		/// The largest number of rows that the plan can remove, up to 250000.
		#[arg(long, default_value_t = 10000)]
		max_rows: u32,
	},
	/// Search for systems to evict and save a plan, if the database is too large. Never deletes rows.
	WatermarkSelect {
		/// Which details to remove.
		#[arg(long, value_enum)]
		tier: Tier,
		/// JSON file with the limits of the search.
		#[arg(long)]
		limits_file: PathBuf,
	},
	/// Carry out a saved plan, if the policy allows it and nothing has changed since.
	Execute {
		/// Id of the plan, as shown when it was made.
		#[arg(long)]
		plan_id: uuid::Uuid,
		/// Catalog generation of the plan, as shown when it was made.
		#[arg(long)]
		expected_generation: i64,
	},
}
fn read_json(path: &Path) -> Result<Value> {
	let mut raw = vec![];
	File::open(path)
		.and_then(|file| file.take(65537).read_to_end(&mut raw))
		.with_context(|| format!("cannot read {}", path.display()))?;
	ensure!(
		raw.len() <= 65536,
		"{} is larger than 64 KiB",
		path.display()
	);
	serde_json::from_slice(&raw).with_context(|| format!("{} is not valid JSON", path.display()))
}
/// Runs an operator command, and returns its report.
///
/// # Errors
/// Returns an error if the selected operation rejects its arguments or fails.
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	match command {
		Command::Migrate => {
			crate::migrate(db).await?;
			Ok(json!({"migrations":edd_catalog::migration_versions(db).await?,"status":"applied"}))
		}
		Command::Configure {
			policy_file,
			expected_revision,
		} => {
			crate::configure(
				db,
				&serde_json::from_value(read_json(&policy_file)?)?,
				expected_revision,
			)
			.await
		}
		Command::Status => crate::status(db).await,
		Command::PruneDemands {
			older_than_seconds,
			limit,
			execute,
		} => {
			let older_than = Duration::from_secs(older_than_seconds.into());
			let ids = if execute {
				crate::prune_demands(db, older_than, limit).await?
			} else {
				crate::prunable_demands(db, older_than, limit).await?
			};
			Ok(json!({
				"dry_run": !execute,
				"candidate_demand_ids": ids,
				"removed": if execute { ids.len() } else { 0 },
				"minimum_age_seconds": older_than_seconds,
				"limit": limit,
				"job_and_catalog_history_preserved": true,
			}))
		}
		Command::Interest { projection_file } => {
			crate::update_interest(db, &serde_json::from_value(read_json(&projection_file)?)?).await
		}
		Command::ReconcileInterest { request_file } => {
			crate::reconcile_interest(db, &serde_json::from_value(read_json(&request_file)?)?).await
		}
		Command::InterestReconciliations { limit } => {
			crate::interest_reconciliations(db, limit).await
		}
		Command::Pin { system_id, remove } => {
			let changed =
				crate::set_pin(db, edd_domain::SystemId::new(system_id)?, !remove).await?;
			Ok(json!({"system_id": system_id, "pinned": !remove, "changed": changed}))
		}
		Command::Tick => Ok(serde_json::to_value(crate::tick(db).await?)?),
		Command::Plan {
			system_id,
			tier,
			max_rows,
		} => {
			let systems = system_id
				.into_iter()
				.map(edd_domain::SystemId::new)
				.collect::<Result<Vec<_>>>()?;
			let plan = crate::plan_eviction(db, &systems, tier.into(), max_rows).await?;
			Ok(serde_json::to_value(plan)?)
		}
		Command::Execute {
			plan_id,
			expected_generation,
		} => Ok(serde_json::to_value(
			crate::execute_eviction(db, plan_id, expected_generation).await?,
		)?),
		Command::WatermarkPlan {
			system_id,
			tier,
			max_rows,
		} => {
			crate::plan_watermark(
				db,
				&system_id
					.into_iter()
					.map(edd_domain::SystemId::new)
					.collect::<Result<Vec<_>>>()?,
				tier.into(),
				max_rows,
			)
			.await
		}
		Command::WatermarkSelect { tier, limits_file } => {
			crate::select_watermark_plan(
				db,
				tier.into(),
				&serde_json::from_value(read_json(&limits_file)?)?,
			)
			.await
		}
	}
}
