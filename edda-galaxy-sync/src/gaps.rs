use crate::{
	ImportInterrupted, ImportMode, ResourceGuard, archive_probe, archive_url, db, download,
	import_signals, import_with_shutdown, scope::Scope, storage::lock,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	collections::{BTreeSet, HashSet},
	fs::{self, File},
	io::{BufRead, BufReader, ErrorKind},
	path::Path,
};

#[derive(Deserialize)]
struct CaptureEvent {
	at: DateTime<Utc>,
	kind: String,
	last_durable_at: Option<DateTime<Utc>>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Gap {
	from: DateTime<Utc>,
	until: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct CaptureHistory {
	gaps: Vec<Gap>,
	invalid_lines: u64,
	has_receipt_history: bool,
}

fn read_gaps(root: &Path, now: DateTime<Utc>) -> Result<Option<CaptureHistory>> {
	let file = match File::open(root.join("capture-events.jsonl")) {
		Ok(file) => file,
		Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
		Err(error) => return Err(error.into()),
	};
	let mut reader = BufReader::new(file);
	let mut line = Vec::new();
	let mut events = Vec::new();
	let mut history = CaptureHistory::default();
	while reader.read_until(b'\n', &mut line)? != 0 {
		// A concurrent writer may still be appending the final record.
		if line.last() != Some(&b'\n') {
			break;
		}
		match serde_json::from_slice::<CaptureEvent>(&line) {
			Ok(event) if event.at <= now => events.push(event),
			Ok(_) => {}
			Err(_) => history.invalid_lines += 1,
		}
		line.clear();
	}
	// The blocking writer can record receive-side events after processor events.
	events.sort_by_key(|event| event.at);
	let mut start = None;
	let mut last_receipt = None;
	for event in events {
		if event.kind == "capture_receipt" {
			if let Some(from) = start.take() {
				history.gaps.push(Gap {
					from,
					until: Some(event.at),
				});
			}
			last_receipt = Some(event.at);
			continue;
		}
		// Legacy log entries have no durable markers to close their gaps.
		let Some(receipt) = last_receipt else {
			continue;
		};
		match event.kind.as_str() {
			"capture_start" => {
				let spool_time = event.last_durable_at.filter(|&at| at < event.at);
				start.get_or_insert(spool_time.map_or(receipt, |at| at.max(receipt)));
			}
			"capture_stop" | "capture_failed" | "reconnect" | "capture_loss" => {
				start.get_or_insert(event.at);
			}
			_ => {}
		}
	}
	if let Some(from) = start {
		history.gaps.push(Gap { from, until: None });
	}
	history.has_receipt_history = last_receipt.is_some();
	Ok(Some(history))
}

const TIMESTAMP_MARGIN: Duration = Duration::minutes(3);
const FINALIZATION_GRACE: Duration = Duration::hours(2);

fn finalized_before(now: DateTime<Utc>) -> NaiveDate {
	(now - FINALIZATION_GRACE).date_naive()
}

fn gap_days(gaps: &[Gap], now: DateTime<Utc>) -> BTreeSet<NaiveDate> {
	let mut days = BTreeSet::new();
	for gap in gaps {
		let end = gap.until.unwrap_or(now);
		if gap.from >= end {
			continue;
		}
		let mut day = gap
			.from
			.checked_sub_signed(TIMESTAMP_MARGIN)
			.unwrap_or(DateTime::<Utc>::MIN_UTC)
			.date_naive();
		let end = (end + TIMESTAMP_MARGIN).min(now);
		while day.and_hms_opt(0, 0, 0).unwrap().and_utc() < end {
			days.insert(day);
			let Some(next) = day.succ_opt() else { break };
			day = next;
		}
	}
	days
}

type Receipts = HashSet<(NaiveDate, String)>;

async fn receipts(connection: &mut PgConnection, scope_hash: &str) -> Result<Option<Receipts>> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.archive_receipt') IS NOT NULL")
			.fetch_one(&mut *connection)
			.await?;
	if !exists {
		return Ok(None);
	}
	let rows =
		sqlx::query_as("SELECT day, family FROM edda_galaxy.archive_receipt WHERE scope_hash = $1")
			.bind(scope_hash)
			.fetch_all(connection)
			.await?;
	Ok(Some(rows.into_iter().collect()))
}

pub async fn status(root: &Path, connection: Option<&mut PgConnection>) -> Result<Option<Value>> {
	let now = Utc::now();
	let Some(history) = read_gaps(root, now)? else {
		return Ok(None);
	};
	let filled = match (connection, Scope::load_optional(root)?) {
		(Some(connection), Some(scope)) => receipts(connection, &scope.id()).await?,
		_ => None,
	};
	let mut filled_days = Vec::new();
	let mut pending = Vec::new();
	for day in gap_days(&history.gaps, now) {
		let missing: Vec<_> = edda_galaxy::projected_archive_families()
			.filter(|family| {
				!filled
					.as_ref()
					.is_some_and(|rows| rows.contains(&(day, (*family).into())))
			})
			.collect();
		if missing.is_empty() {
			filled_days.push(day);
		} else {
			let state = if day < finalized_before(now) && filled.is_none() {
				"receipt status unavailable"
			} else {
				"gap pending archive"
			};
			pending.push(json!({"day":day,"families":missing,"state":state}));
		}
	}
	Ok(Some(json!({"archive_gaps":{
		"interruptions": history.gaps,
		"invalid_capture_event_lines": history.invalid_lines,
		"has_receipt_history": history.has_receipt_history,
		"receipt_ledger_available": filled.is_some(),
		"filled_days": filled_days,
		"pending_days": pending,
		"coverage": "processed archive files represent partial published observations"
	}})))
}

pub struct FillOptions {
	pub max_days: u8,
	pub from: Option<NaiveDate>,
	pub reserve_bytes: u64,
	pub max_record_bytes: usize,
}

// Commodity messages lack coordinates. These Journal families provide the
// system positions needed to scope those observations.
const COMMODITY_LOCATION_FAMILIES: &[&str] = &[
	"Journal.CarrierJump",
	"Journal.Docked",
	"Journal.FSDJump",
	"Journal.Location",
];

#[derive(Default)]
struct ArchiveWork {
	archives: Vec<(NaiveDate, &'static str, download::Artifact)>,
	pending: Vec<Value>,
	probed: usize,
}

async fn discover_work(
	days: BTreeSet<NaiveDate>,
	before: NaiveDate,
	filled: &Receipts,
	options: &FillOptions,
	mut probe: impl AsyncFnMut(NaiveDate, &'static str) -> Result<Option<download::Artifact>>,
) -> Result<ArchiveWork> {
	let mut work = ArchiveWork::default();
	let mut selected_days = 0;
	for day in days {
		if day >= before {
			break;
		}
		if options.from.is_some_and(|from| day < from) {
			continue;
		}
		let first = work.archives.len();
		let mut missing_location = false;
		let families = edda_galaxy::projected_archive_families();
		for family in families
			.filter(|&family| family != "Commodity")
			.chain(["Commodity"])
		{
			if filled.contains(&(day, family.into())) {
				continue;
			}
			if family == "Commodity" && missing_location {
				work.pending.push(
					json!({"day":day,"family":family,"state":"gap pending location archive"}),
				);
				continue;
			}
			work.probed += 1;
			if let Some(artifact) = probe(day, family)
				.await
				.with_context(|| format!("discover {day} {family} archive"))?
			{
				work.archives.push((day, family, artifact));
			} else {
				missing_location |= COMMODITY_LOCATION_FAMILIES.contains(&family);
				work.pending
					.push(json!({"day":day,"family":family,"state":"gap pending archive"}));
			}
		}
		if work.archives.len() > first {
			selected_days += 1;
			if selected_days == options.max_days {
				break;
			}
		}
	}
	work.archives
		.sort_unstable_by_key(|&(day, family, _)| (family == "Commodity", day, family));
	Ok(work)
}

// This namespace belongs to fill-gaps. Keep one resumable download, including
// across a crash or a changed source pin, without removing manual imports.
fn retain_download(cache: &Path, keep: Option<&str>) -> Result<()> {
	if !cache.try_exists()? {
		return Ok(());
	}
	ensure!(
		!fs::symlink_metadata(cache)?.is_symlink(),
		"gap archive cache must be a directory"
	);
	for entry in fs::read_dir(cache)? {
		let entry = entry?;
		let name = entry.file_name();
		let name = name.to_string_lossy();
		if entry.file_type()?.is_dir()
			&& name.len() == 64
			&& name.bytes().all(|byte| byte.is_ascii_hexdigit())
			&& Some(name.as_ref()) != keep
		{
			fs::remove_dir_all(entry.path())?;
		}
	}
	Ok(())
}

pub async fn fill(guard: &ResourceGuard, url: &Option<String>, options: FillOptions) -> Result<()> {
	let report = fill_at(
		guard,
		url,
		options,
		Utc::now(),
		async |day, family| {
			download::discover_if_present(archive_probe(day, archive_url(day, family)), false).await
		},
		async |cache, artifact, reserve| {
			download::fetch(cache, artifact, reserve, false)
				.await
				.map(|_| ())
		},
	)
	.await?;
	println!("{report}");
	Ok(())
}

async fn fill_at(
	guard: &ResourceGuard,
	url: &Option<String>,
	options: FillOptions,
	now: DateTime<Utc>,
	probe: impl AsyncFnMut(NaiveDate, &'static str) -> Result<Option<download::Artifact>>,
	mut fetch: impl AsyncFnMut(&Path, &download::Artifact, u64) -> Result<()>,
) -> Result<Value> {
	let root = &guard.root;
	let _local_lock = lock(root, "gap-fill.lock")?;
	let shutdown = import_signals()?;
	tokio::pin!(shutdown);
	let scope_hash = Scope::load(root)?.id();
	let history = read_gaps(root, now)?.unwrap_or_default();
	let days = gap_days(&history.gaps, now);
	let mut connection = db(url).await?;
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
		.bind(format!("edda archive gaps:{scope_hash}"))
		.fetch_one(&mut connection)
		.await?;
	ensure!(locked, "another archive gap fill is running for this scope");
	let filled = receipts(&mut connection, &scope_hash)
		.await?
		.context("archive receipt ledger missing; apply the galaxy migration")?;
	let work = tokio::select! {
		biased;
		signal = &mut shutdown => {
			signal?;
			return Err(ImportInterrupted.into());
		}
		work = discover_work(days, finalized_before(now), &filled, &options, probe) => work?,
	};
	let cache = root.join("gap-archives");
	let count = work.archives.len();
	let mut deferred = Vec::new();
	for (day, family, artifact) in work.archives {
		let id = artifact.id();
		retain_download(&cache, Some(&id))?;
		guard.check(&crate::StorageLimit::load(root)?)?;
		crate::budget::ensure_import(root, &artifact)?;
		crate::budget::Monitor::load(root)?
			.check(&mut connection)
			.await?;
		let slot = cache.join(&id);
		fs::create_dir_all(slot.join("artifacts"))?;
		tokio::select! {
			biased;
			signal = &mut shutdown => {
				signal?;
				return Err(ImportInterrupted.into());
			}
			result = fetch(&slot, &artifact, options.reserve_bytes) => {
				result.with_context(|| format!("download {day} {family} archive"))?;
			}
		}
		let (interrupted, outcome) = import_with_shutdown(
			root,
			url,
			&artifact,
			options.max_record_bytes,
			guard,
			ImportMode::Gap {
				artifact_root: &slot,
			},
			&mut shutdown,
		)
		.await
		.with_context(|| format!("import {day} {family} archive"))?;
		if interrupted {
			return Err(ImportInterrupted.into());
		}
		sqlx::query("INSERT INTO edda_galaxy.archive_receipt (scope_hash,day,family,artifact_id,duplicate_messages) VALUES ($1,$2,$3,$4,$5)")
			.bind(&scope_hash)
			.bind(day)
			.bind(family)
			.bind(id)
			.bind(i64::try_from(outcome.duplicates)?)
			.execute(&mut connection)
			.await?;
		if family == "Commodity" && outcome.deferred > 0 {
			deferred.push(json!({"day":day,"deferred_messages":outcome.deferred}));
		}
		fs::remove_dir_all(slot)?;
	}
	retain_download(&cache, None)?;
	Ok(json!({"archive_gap_fill":{
		"completed_artifacts":count,
		"pending_archives":work.pending,
		"probed_archives":work.probed,
		"invalid_capture_event_lines":history.invalid_lines,
		"has_receipt_history":history.has_receipt_history,
		"deferred_commodity_archives":deferred,
	}}))
}

#[cfg(test)]
mod tests;
