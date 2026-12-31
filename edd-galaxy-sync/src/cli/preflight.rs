use crate::{
	database::{self, sizes},
	scope,
};
use anyhow::{Result, ensure};
use edd_galaxy::storage_limit::StorageLimit;
use serde_json::json;
use std::{fs, path::Path};

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Bytes that the planned work will need on the volume of the root.
	#[arg(long)]
	required_bytes: u64,
	/// Free bytes that have to remain afterwards.
	#[arg(long, default_value_t = 10_737_418_240)]
	reserve_bytes: u64,
}

pub(super) async fn run(args: &Args, root: &Path, database_url: Option<&str>) -> Result<()> {
	let scope = scope::Scope::load_optional(root)?;
	let limit = StorageLimit::load(root)?;
	let free = fs2::available_space(root)?;
	let memory = std::process::Command::new("sysctl")
		.args(["-n", "hw.memsize"])
		.output()
		.ok()
		.filter(|o| o.status.success())
		.and_then(|o| String::from_utf8(o.stdout).ok())
		.and_then(|s| s.trim().parse::<u64>().ok());
	println!(
		"{}",
		json!({"physical_memory_bytes":memory,"linux_meminfo":fs::read_to_string("/proc/meminfo").ok(),"measured_at":chrono::Utc::now()})
	);
	if database_url.is_some() {
		let bytes = sizes::database(&mut database::connect(database_url).await?).await?;
		println!("{}", json!({"postgres_database_bytes":bytes}));
	}

	let floor = limit.check_floor(root);
	println!(
		"{}",
		json!({"scoped":scope.is_some(),"free_bytes":free,"required_bytes":args.required_bytes,"reserve_bytes":args.reserve_bytes,"admitted":free>=args.required_bytes.saturating_add(args.reserve_bytes)&&floor.is_ok(),"budget_mode":limit.mode(),"hard_budget_bytes":limit.ceiling_bytes,"database_capacity":"measure PostgreSQL volume separately; expansion depends on data/indexes"})
	);
	floor?;
	ensure!(
		free >= args.required_bytes.saturating_add(args.reserve_bytes),
		"the volume of the root has {free} bytes free, which is less than --required-bytes and --reserve-bytes together"
	);
	Ok(())
}
