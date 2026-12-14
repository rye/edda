//! Footfall reports from Scans the worker acknowledged before migration 0065.
use crate::{
	ResourceGuard, budget, projection_db,
	scope::{Decision, Scope, eddn_decision},
	spool, storage,
};
use anyhow::{Context, Result, ensure};
use edda_galaxy::storage_limit::StorageLimit;
use serde_json::{Value, json};
use std::path::Path;

const PAGE: usize = 256;
const PROGRESS: u64 = 50_000;

/// Read retained messages in `from..=through` and project only their footfall
/// reports. Nothing in the spool changes, so this needs no worker lock. The ACK
/// bounds the range because the worker projects every later message itself.
pub(super) async fn replay_footfall(
	root: &Path,
	url: Option<&str>,
	from: u64,
	through: Option<u64>,
	guard: &ResourceGuard,
) -> Result<Value> {
	let limit = StorageLimit::load(root)?;
	let scope = Scope::load(root).context("configure-scope required before projection")?;
	let queue = spool::Reader::open(root)?;
	let through = through.unwrap_or(u64::MAX).min(storage::ack(root)?);
	let mut connection = projection_db(url).await?;
	let installed: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.body_footfall') IS NOT NULL")
			.fetch_one(&mut connection)
			.await?;
	ensure!(
		installed,
		"body footfall table missing; run migrate (migration 0065)"
	);
	let mut budget = budget::Monitor::load(root)?;
	let mut after = from.saturating_sub(1);
	let mut first = None;
	let (mut messages, mut reports, mut rejected) = (0_u64, 0_u64, 0_u64);
	loop {
		guard.check(&limit)?;
		budget.check(&mut connection).await?;
		let page = queue.retained_after(after, through, PAGE)?;
		let Some((last, _)) = page.last() else {
			break;
		};
		let last = *last;
		first = first.or(page.first().map(|(sequence, _)| *sequence));
		for (_, payload) in &page {
			messages += 1;
			let Ok(envelope) = serde_json::from_slice::<Value>(payload) else {
				rejected += 1;
				continue;
			};
			if envelope["message"]["event"] != "Scan"
				|| eddn_decision(&mut connection, &scope, &envelope).await? != Decision::Selected
			{
				continue;
			}
			match edda_galaxy::replay_footfall(&mut connection, &envelope).await {
				Ok(reported) => reports += u64::from(reported),
				Err(error) if error.is::<sqlx::Error>() => {
					return Err(error.context(format!("replay stopped after sequence {after}")));
				}
				// The worker quarantined this message when it first read it.
				Err(_) => rejected += 1,
			}
		}
		if messages / PROGRESS > (messages - page.len() as u64) / PROGRESS {
			eprintln!("footfall replay: {messages} messages read through sequence {last}");
		}
		after = last;
	}
	Ok(json!({
		"first":first,"last":first.map(|_| after),"through":through,
		"messages":messages,"footfall_reports":reports,"rejected":rejected
	}))
}
