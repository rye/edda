//! Explicit read-only public proof; migration/load/corruption fixtures live in tests.
#[path = "../tests/support/sample_check.rs"]
mod sample_check;
use anyhow::{Result, ensure};
use clap::Parser;
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(
    about = "Compare an existing public catalog with a bounded frozen public extract; SELECT-only, no migrations/imports/downloads"
)]
struct Args {
    #[arg(long)]
    live_public: bool,
    #[arg(long)]
    database: String,
    #[arg(long)]
    reader_user: String,
    #[arg(long)]
    extract_dir: PathBuf,
    #[arg(long)]
    center_file: PathBuf,
    #[arg(long, default_value_t = 150.0)]
    radius_ly: f64,
    #[arg(long, default_value = "polonium")]
    material: String,
    /// Optional create-new public result/EXPLAIN artifact; existing files are refused.
    #[arg(long)]
    output: Option<PathBuf>,
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        args.live_public,
        "public live reads require explicit --live-public; use cargo test -p edda-catalog-cli --test sample_proof -- --ignored for disposable acceptance"
    );
    let expected = sample_check::expected(
        &args.extract_dir,
        sample_check::center(&args.center_file)?,
        args.radius_ly,
        &args.material,
    )?;
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        sample_check::read_check(&args.database, &args.reader_user, &expected),
    )
    .await??;
    if let Some(path) = &args.output {
        sample_check::save_new(path, &result)?;
    }
    println!(
        "{}",
        serde_json::to_string(&sample_check::summary(&result, args.output.is_some())?)?
    );
    Ok(())
}
