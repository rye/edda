//! Local operator commands. No credential provisioning or journal access.
use anyhow::{Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Debug, Clone, ValueEnum)]
pub enum Tier {
    BodyDetails,
    BodyMaterials,
}
impl From<Tier> for edda_catalog::retention::EvictionTier {
    fn from(value: Tier) -> Self {
        match value {
            Tier::BodyDetails => Self::BodyDetails,
            Tier::BodyMaterials => Self::BodyMaterials,
        }
    }
}
#[derive(Debug, Subcommand)]
pub enum Command {
    Migrate,
    Configure {
        #[arg(long)]
        policy_file: PathBuf,
        #[arg(long)]
        expected_revision: Option<i64>,
    },
    Status,
    PruneDemands {
        #[arg(long, default_value_t = 86400)]
        older_than_seconds: u32,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        execute: bool,
    },
    /// Explicitly install a minimum projection previously read from the scoped API.
    Interest {
        #[arg(long)]
        projection_file: PathBuf,
    },
    /// Explicitly adopt a reviewed replacement source generation with CAS and private audit.
    ReconcileInterest {
        #[arg(long)]
        request_file: PathBuf,
    },
    /// Bounded operator audit metadata; never prints retained location projections.
    InterestReconciliations {
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    Pin {
        #[arg(long)]
        system_id: i64,
        #[arg(long)]
        remove: bool,
    },
    Tick,
    /// Refresh guards and prepare a bounded dry-run plan. Never deletes rows.
    Plan {
        #[arg(long,required=true,num_args=1..=100)]
        system_id: Vec<i64>,
        #[arg(long, value_enum)]
        tier: Tier,
        #[arg(long, default_value_t = 10000)]
        max_rows: u32,
    },
    /// Compose observed high/low pressure with a guarded dry-run. Never executes.
    WatermarkPlan {
        #[arg(long,required=true,num_args=1..=100)]
        system_id: Vec<i64>,
        #[arg(long, value_enum)]
        tier: Tier,
        #[arg(long, default_value_t = 10000)]
        max_rows: u32,
    },
    /// Select a bounded page of eligible detail and save a dry-run plan. Never executes.
    WatermarkSelect {
        #[arg(long, value_enum)]
        tier: Tier,
        #[arg(long)]
        limits_file: PathBuf,
    },
    /// Execute only a saved unchanged plan when configured policy permits it.
    Execute {
        #[arg(long)]
        plan_id: String,
        #[arg(long)]
        expected_generation: i64,
    },
}
fn read_json(path: PathBuf) -> Result<Value> {
    let mut raw = vec![];
    File::open(path)?.take(65537).read_to_end(&mut raw)?;
    ensure!(raw.len() <= 65536, "operator document exceeds limit");
    Ok(serde_json::from_slice(&raw)?)
}
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
    match command {
        Command::Migrate => {
            crate::migrate(db).await?;
            Ok(json!({"migrations":edda_catalog::migration_versions(db).await?,"status":"applied"}))
        }
        Command::Configure {
            policy_file,
            expected_revision,
        } => {
            crate::configure(
                db,
                &serde_json::from_value(read_json(policy_file)?)?,
                expected_revision,
            )
            .await
        }
        Command::Status => crate::status(db).await,
        Command::PruneDemands {
            older_than_seconds,
            limit,
            execute,
        } => crate::prune_demands(db, older_than_seconds, limit, !execute).await,
        Command::Interest { projection_file } => {
            crate::update_interest(db, &serde_json::from_value(read_json(projection_file)?)?).await
        }
        Command::ReconcileInterest { request_file } => {
            crate::reconcile_interest(db, &serde_json::from_value(read_json(request_file)?)?).await
        }
        Command::InterestReconciliations { limit } => {
            crate::interest_reconciliations(db, limit).await
        }
        Command::Pin { system_id, remove } => {
            crate::set_pin(db, edda_domain::SystemId::new(system_id)?, !remove).await
        }
        Command::Tick => crate::tick(db).await,
        Command::Plan {
            system_id,
            tier,
            max_rows,
        } => {
            crate::plan_eviction(
                db,
                &system_id
                    .into_iter()
                    .map(edda_domain::SystemId::new)
                    .collect::<Result<Vec<_>>>()?,
                tier.into(),
                max_rows,
            )
            .await
        }
        Command::Execute {
            plan_id,
            expected_generation,
        } => crate::execute_eviction(db, &plan_id, expected_generation).await,
        Command::WatermarkPlan {
            system_id,
            tier,
            max_rows,
        } => {
            crate::plan_watermark(
                db,
                &system_id
                    .into_iter()
                    .map(edda_domain::SystemId::new)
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
                &serde_json::from_value(read_json(limits_file)?)?,
            )
            .await
        }
    }
}
