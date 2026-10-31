//! CLI documents and dispatch for explicit parser upgrades.
use super::*;
use anyhow::ensure;
use clap::Subcommand;
use serde::de::DeserializeOwned;
use std::{fs::File, io::Read, path::PathBuf};
#[derive(Debug, Subcommand)]
pub enum Command {
    Setup {
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long)]
        limits_file: PathBuf,
    },
    Plan {
        #[arg(long)]
        archive_dir: PathBuf,
        #[arg(long)]
        limits_file: PathBuf,
        #[arg(long)]
        generation_id: String,
    },
    Upgrade {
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
        "parser operator document exceeds16KiB"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
    authorize(db).await?;
    match command {
        Command::Setup {
            archive_dir,
            limits_file,
        } => commander_setup_parser_upgrade(db, &archive_dir, &read(limits_file)?).await,
        Command::Plan {
            archive_dir,
            limits_file,
            generation_id,
        } => Ok(serde_json::to_value(
            commander_plan_parser_upgrade(
                db,
                &archive_dir,
                &read(limits_file)?,
                Uuid::parse_str(&generation_id)?,
            )
            .await?,
        )?),
        Command::Upgrade {
            archive_dir,
            limits_file,
            plan_file,
        } => Ok(serde_json::to_value(
            commander_upgrade_parser(db, &archive_dir, &read(limits_file)?, &read(plan_file)?)
                .await?,
        )?),
    }
}
