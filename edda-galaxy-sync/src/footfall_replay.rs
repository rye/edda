//! Footfall evidence that the worker handled before it projected it: Scan reports
//! from the spool, and bodies with stored exobiology scans.
use crate::{
	ResourceGuard, budget, checkpoint, projection_db,
	scope::{Decision, Scope, eddn_decision},
	spool, storage,
};
use anyhow::{Context, Result, ensure};
use edda_galaxy::{
	organic::{self, BodyKey},
	storage_limit::StorageLimit,
};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::path::Path;

const PAGE: usize = 256;
const PROGRESS: u64 = 50_000;
/// Bodies marked between two checks of the storage limits.
const BODIES: u32 = 1_000;

async fn require_table(db: &mut PgConnection) -> Result<()> {
	let installed: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.body_footfall') IS NOT NULL")
			.fetch_one(db)
			.await?;
	ensure!(
		installed,
		"body footfall table missing; run migrate (migration 0065)"
	);
	Ok(())
}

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
	require_table(&mut connection).await?;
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

/// Read `--after` in the form in which the report prints `last`.
pub(super) fn body_key(text: &str) -> Result<BodyKey, String> {
	text.split_once(':')
		.and_then(|(address, body)| {
			let id = |text: &str| text.parse::<u64>().ok().map(|id| id.to_string());
			Some((id(address)?, id(body)?))
		})
		.ok_or_else(|| "expected SYSTEM_ADDRESS:BODY_ID".to_owned())
}

/// Mark the bodies of stored exobiology scans as footfalled, at most `limit` of
/// them. This reads no captured message, so it needs neither the spool nor a lock.
pub(super) async fn replay_organic_footfall(
	root: &Path,
	url: Option<&str>,
	mut after: Option<BodyKey>,
	limit: u64,
	guard: &ResourceGuard,
) -> Result<Value> {
	let storage_limit = StorageLimit::load(root)?;
	let mut connection = projection_db(url).await?;
	require_table(&mut connection).await?;
	ensure!(
		organic::installed(&mut connection).await?,
		"{}",
		organic::MISSING
	);
	let mut budget = budget::Monitor::load(root)?;
	let (mut bodies, mut marked) = (0_u64, 0_u64);
	let mut complete = false;
	while !complete && bodies < limit {
		guard.check(&storage_limit)?;
		budget.check(&mut connection).await?;
		let wanted = u32::try_from(limit - bodies).map_or(BODIES, |left| left.min(BODIES));
		let page = organic::mark_footfalls(&mut connection, after.as_ref(), wanted)
			.await
			.with_context(|| format!("stopped; continue with --after {}", name(after.as_ref())))?;
		// A position that is reported must survive a crash of the database server.
		let _flushed = checkpoint::flush_wal(&mut connection).await?;
		complete = page.bodies < u64::from(wanted);
		if (bodies + page.bodies) / PROGRESS > bodies / PROGRESS {
			eprintln!(
				"footfall replay: {} bodies read through {}",
				bodies + page.bodies,
				name(page.last.as_ref())
			);
		}
		bodies += page.bodies;
		marked += page.marked;
		after = page.last.or(after);
	}
	Ok(json!({
		"bodies":bodies,"marked":marked,"last":after.as_ref().map(|key| name(Some(key))),
		"complete":complete
	}))
}

/// `0:0` comes before every body that a scan can name.
fn name(key: Option<&BodyKey>) -> String {
	key.map_or_else(
		|| "0:0".to_owned(),
		|(address, body)| format!("{address}:{body}"),
	)
}

#[cfg(test)]
mod tests;
