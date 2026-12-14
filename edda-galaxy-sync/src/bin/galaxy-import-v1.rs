#[allow(dead_code)]
#[path = "../parser.rs"]
mod parser;
#[path = "../tiered_import.rs"]
mod tiered_import;
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
#[derive(Clone, Copy, ValueEnum)]
enum World {
	Live,
	Legacy,
	Unknown,
}
#[derive(Parser)]
#[command(
	about = "Explicit headless V1 source engine; requires audited schema, verified preflight and fresh ledger; never installs or activates"
)]
struct Args {
	#[arg(long)]
	source: PathBuf,
	#[arg(long)]
	preflight_report: PathBuf,
	#[arg(long)]
	checkpoint_dir: PathBuf,
	#[arg(long)]
	ledger: PathBuf,
	#[arg(long, hide_env_values = true)]
	database_url: String,
	#[arg(long, value_enum)]
	world: World,
	#[arg(long, default_value_t = 1024)]
	batch_records: usize,
	#[arg(long, default_value_t = 8388608)]
	batch_bytes: usize,
	/// Explicitly replace conflicting rebuildable scratch only; never logged evidence.
	#[arg(long)]
	replace_scratch_lease: bool,
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
	let a = Args::parse();
	edda_pg_session::set_default_application_name("edda-galaxy-import-v1");
	let cancel = tiered_import::Cancel::default();
	let c = cancel.clone();
	let handler = tokio::spawn(async move {
		#[cfg(unix)]
		{
			let mut terminate =
				tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
			tokio::select! {r=tokio::signal::ctrl_c()=>r?,_=terminate.recv()=>{}}
		}
		#[cfg(not(unix))]
		tokio::signal::ctrl_c().await?;
		c.cancel();
		Ok::<_, std::io::Error>(())
	});
	let config = tiered_import::Config {
		source: a.source,
		report: a.preflight_report,
		checkpoint_dir: a.checkpoint_dir,
		ledger: a.ledger,
		database_url: a.database_url,
		world: match a.world {
			World::Live => edda_galaxy_contract::World::Live,
			World::Legacy => edda_galaxy_contract::World::Legacy,
			World::Unknown => edda_galaxy_contract::World::Unknown,
		},
		batch_records: a.batch_records,
		batch_bytes: a.batch_bytes,
		replace_scratch_lease: a.replace_scratch_lease,
	};
	let result = tiered_import::run(config, cancel.clone()).await;
	handler.abort();
	cancel.check()?;
	println!("{}", serde_json::to_string(&result?)?);
	Ok(())
}
