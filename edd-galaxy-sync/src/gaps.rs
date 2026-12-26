use crate::{
	ARCHIVES, ImportInterrupted, ImportMode, ResourceGuard, StorageLimit, archive_probe,
	archive_url_in, db, download,
	import_hold::{self, Hold},
	import_signals, import_with_shutdown, maintenance,
	scope::Scope,
	storage::lock,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use edd_galaxy::{ArchiveNeeds, archive_family_needs};
use edd_galaxy_model::eddn::{self, Message};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	collections::{BTreeSet, HashSet},
	fs::{self, File},
	io::{BufRead, BufReader, ErrorKind},
	path::Path,
	pin::Pin,
};

mod turn;
use turn::ArchiveFailure;
pub(crate) use turn::Turn;

#[derive(Deserialize)]
pub(crate) struct CaptureEvent {
	at: DateTime<Utc>,
	kind: String,
	last_durable_at: Option<DateTime<Utc>>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Gap {
	from: DateTime<Utc>,
	until: Option<DateTime<Utc>>,
}

/// One capture gap and the event kind that opened it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Interruption {
	pub(crate) from: DateTime<Utc>,
	pub(crate) until: Option<DateTime<Utc>>,
	pub(crate) cause: &'static str,
}

#[derive(Default)]
struct CaptureHistory {
	gaps: Vec<Gap>,
	invalid_lines: u64,
	has_receipt_history: bool,
}

#[derive(Default)]
pub(crate) struct CaptureLog {
	pub(crate) events: Vec<CaptureEvent>,
	invalid_lines: u64,
	/// Events after `now` were left out, so a later read can differ.
	pub(crate) has_future_events: bool,
}

pub(crate) fn read_log(mut reader: impl BufRead, now: DateTime<Utc>) -> Result<CaptureLog> {
	let mut line = Vec::new();
	let mut log = CaptureLog::default();
	while reader.read_until(b'\n', &mut line)? != 0 {
		// A concurrent writer may still be appending the final record.
		if line.last() != Some(&b'\n') {
			break;
		}
		match serde_json::from_slice::<CaptureEvent>(&line) {
			Ok(event) if event.at <= now => log.events.push(event),
			Ok(_) => log.has_future_events = true,
			Err(_) => log.invalid_lines += 1,
		}
		line.clear();
	}
	Ok(log)
}

/// The first receipt, and every interruption after it in time order.
pub(crate) fn interruptions(
	mut events: Vec<CaptureEvent>,
) -> (Option<DateTime<Utc>>, Vec<Interruption>) {
	// The blocking writer can record receive-side events after processor events.
	events.sort_by_key(|event| event.at);
	let mut gaps = Vec::new();
	let mut open = None;
	let mut first_receipt = None;
	let mut last_receipt = None;
	for event in events {
		if event.kind == "capture_receipt" {
			if let Some((from, cause)) = open.take() {
				gaps.push(Interruption {
					from,
					until: Some(event.at),
					cause,
				});
			}
			first_receipt.get_or_insert(event.at);
			last_receipt = Some(event.at);
			continue;
		}
		// Legacy log entries have no durable markers to close their gaps.
		let Some(receipt) = last_receipt else {
			continue;
		};
		let cause = match event.kind.as_str() {
			"capture_start" => {
				let spool_time = event.last_durable_at.filter(|&at| at < event.at);
				let from = spool_time.map_or(receipt, |at| at.max(receipt));
				open.get_or_insert((from, "capture_start"));
				continue;
			}
			"capture_stop" => "capture_stop",
			"capture_failed" => "capture_failed",
			"reconnect" => "reconnect",
			"capture_loss" => "capture_loss",
			_ => continue,
		};
		open.get_or_insert((event.at, cause));
	}
	if let Some((from, cause)) = open {
		gaps.push(Interruption {
			from,
			until: None,
			cause,
		});
	}
	(first_receipt, gaps)
}

fn read_gaps(root: &Path, now: DateTime<Utc>) -> Result<Option<CaptureHistory>> {
	let file = match File::open(root.join("capture-events.jsonl")) {
		Ok(file) => file,
		Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
		Err(error) => return Err(error.into()),
	};
	let log = read_log(BufReader::new(file), now)?;
	let (first_receipt, gaps) = interruptions(log.events);
	Ok(Some(CaptureHistory {
		gaps: gaps
			.into_iter()
			.map(|Interruption { from, until, .. }| Gap { from, until })
			.collect(),
		invalid_lines: log.invalid_lines,
		has_receipt_history: first_receipt.is_some(),
	}))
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

pub(crate) async fn status(
	root: &Path,
	connection: Option<&mut PgConnection>,
) -> Result<Option<Value>> {
	let now = Utc::now();
	let Some(history) = read_gaps(root, now)? else {
		return Ok(None);
	};
	let filled = match (connection, Scope::load_optional(root)?) {
		(Some(connection), Some(scope)) => receipts(connection, &scope.intake()).await?,
		_ => None,
	};
	let (filled_days, pending) = day_status(gap_days(&history.gaps, now), filled.as_ref(), now);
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

/// The days whose every family has a receipt, and the families that the other
/// days miss. A family added later is missing from days filled before it.
fn day_status(
	days: BTreeSet<NaiveDate>,
	filled: Option<&Receipts>,
	now: DateTime<Utc>,
) -> (Vec<NaiveDate>, Vec<Value>) {
	let mut filled_days = Vec::new();
	let mut pending = Vec::new();
	for day in days {
		let missing: Vec<_> = edd_galaxy::projected_archive_families()
			.filter(|family| !filled.is_some_and(|rows| rows.contains(&(day, (*family).into()))))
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
	(filled_days, pending)
}

pub(crate) struct FillOptions {
	/// Decides which days are over and finalized.
	pub now: DateTime<Utc>,
	pub max_days: u8,
	pub from: Option<NaiveDate>,
	/// Days up to this one come after the later ones.
	pub after: Option<NaiveDate>,
	pub reserve_bytes: u64,
	pub max_record_bytes: usize,
}

// Commodity, outfitting and shipyard messages lack coordinates, and those about
// carrier materials lack a system. These Journal families provide the positions
// and carriers needed to scope those observations.
const LOCATION_FAMILIES: &[&str] = &[
	"Journal.CarrierJump",
	"Journal.Docked",
	"Journal.FSDJump",
	"Journal.Location",
];

/// Whether the model reads the messages of a family.
fn model_reads(family: &str) -> bool {
	edd_galaxy::archive_messages(family).all(|(schema, event)| {
		// A message that it reads lacks something here, which is an error.
		let message = json!({
			"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
			"header": {"gameversion": "4.0"}, "message": {"event": event},
		});
		!matches!(
			eddn::read(message.to_string().as_bytes()),
			Ok(Message::Nothing(eddn::UNKNOWN_SCHEMA | eddn::UNKNOWN_EVENT))
		)
	})
}

#[derive(Default)]
struct ArchiveWork {
	archives: Vec<(NaiveDate, &'static str, download::Artifact)>,
	pending: Vec<Value>,
	visited: BTreeSet<NaiveDate>,
	probed: usize,
}

/// Finds the archives of the next `max_days` days that have any to import.
async fn discover_work(
	days: BTreeSet<NaiveDate>,
	before: NaiveDate,
	filled: &Receipts,
	options: &FillOptions,
	reads: impl Fn(&str) -> bool,
	mut probe: impl AsyncFnMut(NaiveDate, &'static str) -> Result<Option<download::Artifact>>,
) -> Result<ArchiveWork> {
	let mut work = ArchiveWork::default();
	let mut selected_days = 0;
	let eligible = days
		.into_iter()
		.filter(|&day| day < before && options.from.is_none_or(|from| day >= from));
	for day in Turn::order(options.after, eligible) {
		work.visited.insert(day);
		let first = work.archives.len();
		let mut missing_location = false;
		let (unlocated, located): (Vec<_>, Vec<_>) = edd_galaxy::projected_archive_families()
			.partition(|family| archive_family_needs(family) != ArchiveNeeds::Nothing);
		for family in located.into_iter().chain(unlocated) {
			if filled.contains(&(day, family.into())) {
				continue;
			}
			if archive_family_needs(family) != ArchiveNeeds::Nothing && missing_location {
				work.pending.push(
					json!({"day":day,"family":family,"state":"gap pending location archive"}),
				);
				continue;
			}
			work.probed += 1;
			if let Some(artifact) = probe(day, family).await.with_context(|| ArchiveFailure {
				action: "discover",
				day,
				family,
			})? {
				if reads(family) {
					work.archives.push((day, family, artifact));
				} else {
					work.pending.push(json!({"day":day,"family":family,
						"state":"the galaxy tables have no place for these messages"}));
				}
			} else {
				missing_location |= LOCATION_FAMILIES.contains(&family);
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
		.sort_unstable_by_key(|&(day, family, _)| (archive_family_needs(family), day, family));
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

/// Where archives come from, and the clock that makes them eligible.
#[derive(Clone)]
pub(crate) struct Source {
	pub(crate) base: String,
	pub(crate) loopback: bool,
	pub(crate) now: fn() -> DateTime<Utc>,
}

impl Default for Source {
	fn default() -> Self {
		Self {
			base: ARCHIVES.into(),
			loopback: false,
			now: Utc::now,
		}
	}
}

/// What a run did so far. A failure keeps it.
#[derive(Default)]
struct Report {
	completed: usize,
	probed: usize,
	pending: Vec<Value>,
	deferred: Vec<Value>,
	invalid_lines: u64,
	has_receipt_history: bool,
	/// Days with a gap.
	days: BTreeSet<NaiveDate>,
	/// The receipts, once they are read.
	filled: Option<Receipts>,
	/// Days whose archives were looked for.
	visited: BTreeSet<NaiveDate>,
	/// The day of the last import.
	imported: Option<NaiveDate>,
	/// What kept the remaining archives from being imported.
	hold: Option<Hold>,
}

impl Report {
	fn read_history(&mut self, root: &Path, now: DateTime<Utc>) -> Result<()> {
		let history = read_gaps(root, now)?.unwrap_or_default();
		self.days = gap_days(&history.gaps, now);
		self.invalid_lines = history.invalid_lines;
		self.has_receipt_history = history.has_receipt_history;
		Ok(())
	}

	fn value(&self) -> Value {
		json!({
			"completed_artifacts":self.completed,
			"pending_archives":self.pending,
			"probed_archives":self.probed,
			"invalid_capture_event_lines":self.invalid_lines,
			"has_receipt_history":self.has_receipt_history,
			"deferred_archives":self.deferred,
		})
	}
}

pub(crate) async fn fill(
	guard: &ResourceGuard,
	url: Option<&str>,
	options: FillOptions,
) -> Result<()> {
	let shutdown = std::pin::pin!(import_signals()?);
	let mut report = Report::default();
	fill_from(
		&Source::default(),
		guard,
		url,
		options,
		shutdown,
		&mut report,
	)
	.await?;
	println!("{}", json!({"archive_gap_fill":report.value()}));
	Ok(())
}

/// One pass of scheduled maintenance, which fills at most one importable day
/// under the lease and the import hold. The report also tells what a failed
/// pass did, and `turn` lets the next one go on with another day.
pub(crate) async fn recover(
	source: &Source,
	guard: &ResourceGuard,
	url: Option<&str>,
	(reserve_bytes, max_record_bytes): (u64, usize),
	turn: &mut Turn,
	shutdown: Shutdown<'_>,
) -> (Value, Result<()>) {
	let now = (source.now)();
	let mut report = Report::default();
	let result = async {
		let root = &guard.root;
		report.read_history(root, now)?;
		if report.days.range(..finalized_before(now)).next().is_none() {
			return Ok(());
		}
		report.hold = import_hold::current(root, Utc::now())?;
		if report.hold.is_some() {
			return Ok(());
		}
		// Without room for an import there is no reason to ask for archives.
		guard.check(&StorageLimit::load(root)?)?;
		let options = FillOptions {
			now,
			max_days: 1,
			from: None,
			after: turn.after,
			reserve_bytes,
			max_record_bytes,
		};
		fill_from(source, guard, url, options, shutdown, &mut report).await
	}
	.await;
	let mut value = report.value();
	let days = std::mem::take(&mut report.days);
	let (filled, pending) = day_status(days.clone(), report.filled.as_ref(), now);
	let filled = filled.into_iter().collect();
	turn.finish(&report, &result, &(&days - &filled));
	value["at"] = json!(now);
	value["pending_days"] = json!(pending);
	value["failed_days"] = turn.failed_days();
	value["import_hold"] = json!(report.hold);
	value["error"] = json!(result.as_ref().err().map(|error| format!("{error:#}")));
	(value, result)
}

async fn fill_from(
	source: &Source,
	guard: &ResourceGuard,
	url: Option<&str>,
	options: FillOptions,
	shutdown: Shutdown<'_>,
	report: &mut Report,
) -> Result<()> {
	fill_at(
		guard,
		url,
		options,
		async |day, family| {
			let probe = archive_probe(day, archive_url_in(&source.base, day, family));
			download::discover_if_present(probe, source.loopback).await
		},
		async |cache, artifact, reserve, shutdown| {
			let policy = (source.loopback, guard.hosted);
			download::fetch_with_policy(cache, artifact, reserve, policy, shutdown)
				.await
				.map(|_| ())
		},
		shutdown,
		report,
	)
	.await
}

pub(crate) type Shutdown<'a> = Pin<&'a mut dyn Future<Output = std::io::Result<()>>>;

/// Does `work` unless a signal, or the loss of the lease, comes first.
async fn unless_stopped<T>(
	mut shutdown: Shutdown<'_>,
	work: impl Future<Output = Result<T>>,
) -> Result<T> {
	tokio::select! {
		biased;
		signal = &mut shutdown => {
			signal?;
			Err(ImportInterrupted.into())
		}
		result = work => result,
	}
}

/// Connects, and keeps other runs for the same scope out until it disconnects.
async fn claim(url: Option<&str>, scope_hash: &str) -> Result<(PgConnection, Receipts)> {
	let mut connection = db(url).await?;
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
		.bind(format!("edda archive gaps:{scope_hash}"))
		.fetch_one(&mut connection)
		.await?;
	ensure!(locked, "another archive gap fill is running for this scope");
	let filled = receipts(&mut connection, scope_hash)
		.await?
		.context("archive receipt ledger missing; apply the galaxy migration")?;
	Ok((connection, filled))
}

async fn fill_at(
	guard: &ResourceGuard,
	url: Option<&str>,
	options: FillOptions,
	probe: impl AsyncFnMut(NaiveDate, &'static str) -> Result<Option<download::Artifact>>,
	mut fetch: impl AsyncFnMut(&Path, &download::Artifact, u64, Shutdown<'_>) -> Result<()>,
	mut shutdown: Shutdown<'_>,
	report: &mut Report,
) -> Result<()> {
	let root = &guard.root;
	let _local_lock = lock(root, "gap-fill.lock")?;
	let scope_hash = Scope::load(root)?.intake();
	report.read_history(root, options.now)?;
	let (mut connection, filled) =
		unless_stopped(shutdown.as_mut(), claim(url, &scope_hash)).await?;
	let filled = report.filled.insert(filled);
	let work = unless_stopped(
		shutdown.as_mut(),
		discover_work(
			report.days.clone(),
			finalized_before(options.now),
			filled,
			&options,
			model_reads,
			probe,
		),
	)
	.await?;
	let cache = root.join("gap-archives");
	report.probed = work.probed;
	report.pending = work.pending;
	report.visited = work.visited;
	// Only scheduled maintenance has a lease, a status row and an import hold.
	let fence = guard.fence.as_ref();
	for (day, family, artifact) in work.archives {
		let id = artifact.id();
		retain_download(&cache, Some(&id))?;
		guard.check(&StorageLimit::load(root)?)?;
		crate::budget::ensure_import(root, &artifact)?;
		unless_stopped(shutdown.as_mut(), async {
			crate::budget::Monitor::load(root)?
				.check(&mut connection)
				.await?;
			maintenance::artifact_status(url, fence, &artifact, "downloading", None).await
		})
		.await?;
		let slot = cache.join(&id);
		fs::create_dir_all(slot.join("artifacts"))?;
		fetch(&slot, &artifact, options.reserve_bytes, shutdown.as_mut())
			.await
			.with_context(|| ArchiveFailure {
				action: "download",
				day,
				family,
			})?;
		if fence.is_some() {
			report.hold = import_hold::current(root, Utc::now())?;
			if report.hold.is_some() {
				// The next pass goes on with this download.
				return Ok(());
			}
			let status = maintenance::artifact_status(url, fence, &artifact, "importing", None);
			unless_stopped(shutdown.as_mut(), status).await?;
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
			shutdown.as_mut(),
		)
		.await
		.with_context(|| ArchiveFailure {
			action: "import",
			day,
			family,
		})?;
		if interrupted {
			return Err(ImportInterrupted.into());
		}
		let mut receipt = connection.begin().await?;
		if let Some(fence) = fence {
			fence.check(&mut receipt).await?;
		}
		sqlx::query("INSERT INTO edda_galaxy.archive_receipt (scope_hash,day,family,artifact_id,duplicate_messages) VALUES ($1,$2,$3,$4,$5)")
			.bind(&scope_hash)
			.bind(day)
			.bind(family)
			.bind(id)
			.bind(i64::try_from(outcome.duplicates)?)
			.execute(&mut *receipt)
			.await?;
		receipt.commit().await?;
		report.completed += 1;
		report.imported = Some(day);
		filled.insert((day, family.into()));
		if archive_family_needs(family) != ArchiveNeeds::Nothing && outcome.deferred > 0 {
			report
				.deferred
				.push(json!({"day":day,"family":family,"deferred_messages":outcome.deferred}));
		}
		fs::remove_dir_all(slot)?;
	}
	retain_download(&cache, None)
}

#[cfg(test)]
mod tests;
