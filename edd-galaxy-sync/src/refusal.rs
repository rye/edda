//! Messages whose own data the database refuses. Reading such a message again
//! gives the same answer, so the worker holds it and continues.
//!
//! One faulty constraint or index would refuse good messages in the same way.
//! [`crate::checkpoint::Worker`] therefore records nothing of a run of refusals
//! until the database accepts a message, and stops at [`MAX_RUN`].
use crate::{database, guard::ResourceGuard, parser, projection};
use anyhow::{Result, ensure};
use edd_eddn::storage::{atomic, lock};
use edd_galaxy::storage_limit::StorageLimit;
use serde_json::{Value, json};
use std::{fs, path::Path};

/// Refusals without an accepted message in between that stop the worker, a replay
/// or an import.
/// Nothing of the run is recorded by then, so a larger bound costs only reading
/// the run again, while a small one lets a burst from one faulty sender stop
/// projection. At a feed rate of 25 messages a second this is four seconds.
pub(crate) const MAX_RUN: u32 = 100;
/// Outcomes held back for an undecided run, and records of an import that its
/// checkpoint leaves out for one. A narrow scope can go without an
/// accepted message for hours, and the ACK must not wait that long.
pub(crate) const MAX_HELD_BACK: usize = 10_000;

/// Whether a worker report says that the database refused the message.
pub(crate) fn is_refused(report: &Value) -> bool {
	report["sqlstate"].is_string()
}

/// Whether a worker report says that the database accepted the data of the
/// message. Messages that are not merged say nothing about the database.
pub(crate) fn is_accepted(report: &Value) -> bool {
	report["report"]["report"]["ignored"] == false
}

/// Merges the messages under `rejected` in a sync root, and marks those that went in.
pub(crate) async fn retry_rejected(
	root: &Path,
	url: Option<&str>,
	max: usize,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit = StorageLimit::load(root)?;
	parser::check_record_bound(max)?;
	let _guard = lock(root, "worker.lock")?;
	let mut writer = projection::writer(database::connect(url).await?).await?;
	for e in fs::read_dir(root.join("rejected"))? {
		let p = e?.path();
		if p.extension().is_none_or(|x| x != "zlib") || p.with_extension("projected.json").exists()
		{
			continue;
		}
		ensure!(p.metadata()?.len() <= max as u64, "compressed record bound");
		let v = match edd_eddn::decompress(&fs::read(&p)?, max) {
			Ok(v) => v,
			Err(e) => {
				eprintln!("still rejected {}: {e:#}", p.display());
				continue;
			}
		};
		guard.check(&limit)?;
		let outcomes = writer
			.each(&[serde_json::to_vec(&v)?], edd_galaxy_model::eddn::read)
			.await?
			.1;
		let (outcome, reason) = projection::classify(&outcomes[0]);
		if outcome.held() {
			let reason = reason.unwrap_or(outcome.as_str());
			eprintln!("still rejected {}: {reason}", p.display());
			continue;
		}
		atomic(
			&p.with_extension("projected.json"),
			&json!({"schema":v["$schemaRef"],
				"report":{"report":{"classification":outcome.as_str(),"reason":reason}}}),
		)?;
	}
	Ok(())
}

#[cfg(test)]
mod tests;
