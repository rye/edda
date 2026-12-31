use crate::{
	archives::order_archives,
	artifact_kind::ArtifactKind,
	download::{self, Artifact},
	guard::ResourceGuard,
	import::{ImportMode, import_with_shutdown},
	interrupt::{ImportInterrupted, import_signals},
	spansh_chain::MonthMode,
};
use anyhow::{Result, ensure};
use edd_eddn::storage::{atomic, load, lock};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub(crate) struct Args {
	/// List of archives, as written by `discover-archives`.
	#[arg(long)]
	manifests: PathBuf,
	/// Start of the range, such as 2026-01-02T00:00:00Z. Archives that begin earlier are
	/// refused.
	#[arg(long)]
	from: chrono::DateTime<chrono::Utc>,
	/// End of the range, at most 31 days after its start. Archives that end later are
	/// refused.
	#[arg(long)]
	until: chrono::DateTime<chrono::Utc>,
	/// Free bytes that a download leaves on the volume of the root.
	#[arg(long, default_value_t = 10_737_418_240)]
	reserve_bytes: u64,
	/// Longest message to accept, in bytes, up to 256 MiB.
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
		"--until must be after --from, and at most 31 days later"
	);
	// Exclusive lock proves a capture process currently owns the queue.
	ensure!(
		lock(root, "capture.lock").is_err() && root.join("listener.json").exists(),
		"start `eddington galaxy listen` on this root first, so that no messages are missed after the archives end"
	);
	let mut list: Vec<Artifact> = load(&args.manifests)?;
	order_archives(&mut list)?;
	ensure!(!list.is_empty(), "the list has no archives");
	for a in &list {
		ensure!(
			a.kind == ArtifactKind::Archive
				&& a.coverage_start >= args.from
				&& a.coverage_end <= args.until,
			"the list has an entry that is no archive, or is outside --from and --until"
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
						rows.iter().all(|a| {
							plan["artifacts"]
								.as_array()
								.is_some_and(|new| new.contains(a))
						})
					})
			},
			"this root has already begun a catch-up with another range, or with archives that this list lacks; it can do only one"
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

/// Imports the artifacts in order. A signal ends it with an error if some are left.
async fn catch_up_artifacts(
	artifacts: &[Artifact],
	mut import: impl AsyncFnMut(&Artifact) -> Result<bool>,
) -> Result<()> {
	for (index, artifact) in artifacts.iter().enumerate() {
		let stopped_after_completion = import(artifact).await?;
		if stopped_after_completion && index + 1 < artifacts.len() {
			return Err(ImportInterrupted.into());
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::encoding::Encoding;
	use crate::interrupt::import_interrupted;

	#[tokio::test]
	async fn catch_up_requires_the_full_list_after_a_signal() {
		let artifact = Artifact {
			url: "https://example.invalid/archive.bz2".into(),
			bytes: 1,
			sha256: None,
			etag: "\"test\"".into(),
			encoding: Encoding::Bzip2,
			kind: ArtifactKind::Archive,
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(1),
		};
		let artifacts = [artifact.clone(), artifact.clone(), artifact];
		for signal_after in [Some(1), Some(2), Some(3), None] {
			let mut completed = 0;
			let result = catch_up_artifacts(&artifacts, async |_| {
				completed += 1;
				Ok(signal_after == Some(completed))
			})
			.await;
			assert_eq!(completed, signal_after.unwrap_or(3));
			if completed < artifacts.len() {
				assert!(result.as_ref().is_err_and(import_interrupted));
			} else {
				result.unwrap();
			}
		}
	}
}
