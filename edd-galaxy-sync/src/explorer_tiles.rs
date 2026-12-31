//! `explorer-tiles`: build one galaxy explorer tile generation from the stored
//! systems and publish it (docs/design/GALAXY-EXPLORER.md, "Build").
//!
//! Each phase resumes from `state.json` in the scratch directory.
//! Scan into address buckets, deduplicate into spatial partitions, summarize,
//! encode partition subtrees and upper levels, validate and publish, then prune.
mod builder;
mod density;
mod estimate;
mod format;
mod nodes;
mod options;
mod pacing;
mod progress;
mod publication;
mod removal;
mod scan;
mod scratch;
pub(crate) mod service;
mod state;
mod stop;
mod writing;

use crate::{
	database::{self, tiles as stored},
	guard::ResourceGuard,
	interrupt::{ImportInterrupted, finish_import, import_signals},
};
use anyhow::{Result, bail, ensure};
use builder::{build, preflight};
use edd_galaxy::explorer::{FORMAT, v3};
pub(crate) use options::Args;
use options::{Action, BuildOptions};
use serde_json::{Value, json};
pub(crate) use state::Phase;
use state::{STATE, STATE_VERSION, current_state, stored_state};
use std::{
	path::Path,
	sync::atomic::{AtomicBool, Ordering},
	time::Duration,
};
pub(crate) use stop::Stop;

async fn status(scratch: &Path, url: Option<&str>) -> Result<()> {
	let stored = stored_state(&scratch.join(STATE))?;
	let report = match stored {
		Some(stored) if stored["version"] != json!(STATE_VERSION) => {
			Some(json!({"version": stored["version"], "phase": stored["phase"]}))
		}
		Some(stored) => Some(current_state(stored)?.report()),
		None => None,
	};
	println!("{}", json!({"scratch": report}));
	if url.is_some() {
		let mut db = database::connect(url).await?;
		preflight(&mut db).await?;
		let generations: Vec<Value> = stored::list(&mut db)
			.await?
			.into_iter()
			.map(|row| {
				let manifest = &row.manifest;
				json!({"generation": row.generation.to_string(), "status": row.status, "format": row.format,
					"withdrawn": manifest["withdrawn"] == true, "started_at": row.started_at,
					"completed_at": row.completed_at, "tile_rows": row.tiles, "systems": manifest.get("systems"),
					"payload_bytes": manifest.get("payload_bytes"),
					"unscanned_check": manifest.get("unscanned_check"), "unscanned": manifest.get("unscanned")})
			})
			.collect();
		println!("{}", json!({"generations": generations}));
	}
	Ok(())
}

/// What publishes a staged build: the settings of `options`, which have to be the same
/// again. The database comes from the environment, because its URL can hold a password.
fn publish_command(
	options: &BuildOptions,
	root: &Path,
	scratch: &Path,
	guard: &ResourceGuard,
	generation: &str,
) -> String {
	let quoted = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', r"'\''"));
	let mut words = vec!["eddington galaxy --root".into(), quoted(root)];
	if let Some(volume) = &guard.database_volume {
		words.extend(["--database-volume".into(), quoted(volume)]);
	}
	words.push(format!(
		"--disk-reserve-bytes {} explorer-tiles build --format {}",
		guard.reserve, options.format
	));
	if options.format == v3::FORMAT {
		let check = options.unscanned_check.as_str();
		words.push(format!("--unscanned-check {check}"));
	}
	if options.allow_lower_format {
		words.push("--allow-lower-format".into());
	}
	words.push(format!(
		"--scratch {} --publish-generation {generation} --confirm-compatible-reader",
		quoted(scratch)
	));
	words.join(" ")
}

async fn remove_old(wanted: &[i64], delay: Duration, url: Option<&str>) -> Result<()> {
	let mut db = database::connect(url).await?;
	preflight(&mut db).await?;
	if wanted.is_empty() {
		let plan = removal::plan(&stored::list(&mut db).await?);
		println!("{plan}");
		let numbers = plan["removable"].as_array().into_iter().flatten();
		let numbers: Vec<_> = numbers
			.filter_map(|row| row["generation"].as_str())
			.collect();
		if !numbers.is_empty() {
			eprintln!(
				"Nothing was removed. To remove the generations that are listed as removable, run the command again with --generations {}",
				numbers.join(",")
			);
		}
		return Ok(());
	}
	let wanted = wanted.iter().copied().collect();
	let shutdown = import_signals()?;
	let stop = AtomicBool::new(false);
	let work = removal::remove(&mut db, &wanted, delay, &stop);
	let (interrupted, removed) = finish_import(Box::pin(work), &stop, shutdown).await?;
	println!("{}", json!({"removed": removed}));
	if interrupted && removed.len() < wanted.len() {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}

pub(crate) async fn run(
	args: &Args,
	root: &Path,
	url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	let default_scratch = root.join("explorer-tiles");
	match &args.action {
		Action::Status { scratch } => {
			status(scratch.as_deref().unwrap_or(&default_scratch), url).await
		}
		Action::RemoveOld {
			generations,
			delay_ms,
		} => remove_old(generations, Duration::from_millis(*delay_ms), url).await,
		Action::Rollback { from, to } => {
			let mut db = database::connect(url).await?;
			stored::rollback(&mut db, *from, *to).await?;
			println!(
				"{}",
				json!({"withdrawn":from.to_string(),"active":to.to_string()})
			);
			Ok(())
		}
		Action::Build(options) => {
			let volume = guard.database_volume.as_deref();
			ensure!(
				options.dry_run || volume.is_some(),
				"explorer-tiles build requires --database-volume"
			);
			let scratch = options.scratch.clone().unwrap_or(default_scratch);
			let shutdown = import_signals()?;
			let stop = AtomicBool::new(false);
			let work = build(url, options, root, &scratch, volume, guard.reserve, &stop);
			let (interrupted, outcome) = finish_import(Box::pin(work), &stop, shutdown).await?;
			let mut report = outcome.report;
			report["complete"] = json!(outcome.complete);
			println!("{report}");
			if interrupted || stop.load(Ordering::Relaxed) {
				return Err(ImportInterrupted.into());
			}
			if !outcome.complete && report["phase"] == "publish" && options.format != FORMAT {
				if let Some(warning) = report["unscanned_warning"].as_str() {
					eprintln!("warning: {warning}");
				}
				let generation = report["generation"].as_str().unwrap_or_default();
				eprintln!(
					"Staged, not published. Check the report, and that every dashboard reads format {}. Then run, with the same database:\n{}",
					options.format,
					publish_command(options, root, &scratch, guard, generation)
				);
			} else if !outcome.complete && !options.dry_run && options.limit_ranges.is_none() {
				bail!("explorer tile build stopped before completion; rerun to resume");
			}
			Ok(())
		}
	}
}

#[cfg(test)]
#[path = "explorer_tiles_tests.rs"]
pub(crate) mod tests;
