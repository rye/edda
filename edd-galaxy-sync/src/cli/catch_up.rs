use crate::{
	Artifact, ImportMode, MonthMode, ResourceGuard, atomic, catch_up_artifacts, download,
	import_signals, import_with_shutdown, load, lock, order_archives,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub(crate) struct Args {
	#[arg(long)]
	manifests: PathBuf,
	#[arg(long)]
	from: chrono::DateTime<chrono::Utc>,
	#[arg(long)]
	until: chrono::DateTime<chrono::Utc>,
	#[arg(long, default_value_t = 10_737_418_240)]
	reserve_bytes: u64,
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
}

pub(super) async fn run(
	args: &Args,
	root: &Path,
	database_url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	ensure!(
		args.from < args.until && args.until - args.from <= chrono::Duration::days(31),
		"explicit archive range must be 1..31 days"
	);
	// Exclusive lock proves a capture process currently owns the queue.
	ensure!(
		lock(root, "capture.lock").is_err() && root.join("listener.json").exists(),
		"start listener before archive catch-up"
	);
	let mut list: Vec<Artifact> = load(&args.manifests)?;
	order_archives(&mut list)?;
	ensure!(!list.is_empty(), "empty archive list");
	for a in &list {
		ensure!(
			a.kind == "archive" && a.coverage_start >= args.from && a.coverage_end <= args.until,
			"archive outside selected range"
		);
		a.validate(false)?;
	}
	let plan = json!({"from":args.from,"until":args.until,"artifacts":list});
	let ledger = root.join("catch-up-plan.json");
	if ledger.exists() {
		ensure!(
			{
				let old = load::<Value>(&ledger)?;
				old["from"] == plan["from"]
					&& old["until"] == plan["until"]
					&& old["artifacts"].as_array().is_some_and(|rows| {
						rows.iter()
							.all(|a| plan["artifacts"].as_array().unwrap().contains(a))
					})
			},
			"one-time catch-up already pinned to another range/list"
		);
	}
	atomic(&ledger, &plan)?;
	let shutdown = import_signals()?;
	tokio::pin!(shutdown);
	catch_up_artifacts(&list, async |a| {
		download::fetch(root, a, args.reserve_bytes, false, &mut shutdown).await?;
		import_with_shutdown(
			root,
			database_url,
			a,
			args.max_record_bytes,
			guard,
			ImportMode::Local {
				month_mode: MonthMode::Normal,
			},
			&mut shutdown,
		)
		.await
		.map(|(interrupted, _)| interrupted)
	})
	.await?;
	let available_until = list.iter().map(|a| a.coverage_end).max();
	let listener: Value = load(&root.join("listener.json"))?;
	let state = json!({"requested_from":args.from,"requested_until":args.until,"processed_artifacts":list.len(),"available_until":available_until,"listener":listener,"coverage":"partial selected finalized archives; unfilled range after available_until to listener start/current day; source delivery and family completeness not guaranteed"});
	atomic(&root.join("catch-up-state.json"), &state)?;
	println!("{state}");
	Ok(())
}
