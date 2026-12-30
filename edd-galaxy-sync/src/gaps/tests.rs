use super::*;
use CaptureEventKind::{
	CaptureFailed, CaptureLoss, CaptureReceipt, CaptureStart, CaptureStop, Reconnect,
};
use edd_galaxy::storage_limit::ResourceStop;
use sqlx::PgConnection;
use std::{
	collections::HashSet,
	io::{Read, Write},
};

fn instant(value: &str) -> DateTime<Utc> {
	value.parse().unwrap()
}

fn day(value: &str) -> NaiveDate {
	value.parse().unwrap()
}

fn capture(root: &Path, kind: CaptureEventKind, at: &str) -> Result<()> {
	capture_at(root, kind, instant(at))
}

fn capture_at(root: &Path, kind: CaptureEventKind, at: DateTime<Utc>) -> Result<()> {
	edd_eddn::spool::CaptureLock::acquire(root)?.record_event(kind, "fixture", at, None)
}

fn options() -> FillOptions {
	FillOptions {
		now: instant("2024-05-02T03:00:00Z"),
		max_days: 7,
		from: None,
		after: None,
		reserve_bytes: 0,
		max_record_bytes: 4096,
	}
}

fn probe(day: NaiveDate, family: &str) -> download::Artifact {
	archive_probe(
		day,
		format!("https://example.invalid/{family}-{day}.jsonl.bz2"),
	)
}

async fn discover_work(
	days: BTreeSet<NaiveDate>,
	before: NaiveDate,
	filled: &Receipts,
	options: &FillOptions,
	probe: impl AsyncFnMut(NaiveDate, &'static str) -> Result<Option<download::Artifact>>,
) -> Result<ArchiveWork> {
	super::discover_work(days, before, filled, options, model_reads, probe).await
}

#[tokio::test]
async fn plans_overlapping_finalized_days_and_discovers_later_gaps() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	let now = instant("2024-05-07T03:00:00Z");
	for (kind, at) in [
		(CaptureReceipt, "2024-05-01T12:00:00Z"),
		(CaptureStop, "2024-05-01T23:59:00Z"),
		(CaptureStart, "2024-05-02T00:00:00Z"),
		(CaptureReceipt, "2024-05-02T00:00:00Z"),
		(CaptureLoss, "2024-05-06T23:59:00Z"),
		(CaptureFailed, "2024-05-07T00:01:00Z"),
		(Reconnect, "2024-05-07T00:00:00Z"),
		(CaptureReceipt, "2024-05-07T00:02:00Z"),
	] {
		capture(root, kind, at)?;
	}
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(history.gaps.len(), 2);
	assert_eq!(history.gaps[0].from, instant("2024-05-01T23:59:00Z"));
	assert_eq!(history.gaps[0].until, Some(instant("2024-05-02T00:00:00Z")));
	assert_eq!(history.gaps[1].until, Some(instant("2024-05-07T00:02:00Z")));
	let days = gap_days(&history.gaps, now);
	assert_eq!(
		days,
		["2024-05-01", "2024-05-02", "2024-05-06", "2024-05-07"]
			.map(day)
			.into()
	);
	let available = async |day, family| Ok(Some(probe(day, family)));
	let work = discover_work(
		days.clone(),
		finalized_before(now),
		&Receipts::new(),
		&options(),
		available,
	)
	.await?;
	let mut expected = Vec::new();
	for family in edd_galaxy::projected_archive_families() {
		expected.extend(["2024-05-01", "2024-05-02", "2024-05-06"].map(|date| (day(date), family)));
	}
	expected.sort_unstable_by_key(|&(day, family)| {
		let by_name = ["Commodity", "Outfitting", "Outfitting3", "Shipyard"].contains(&family);
		(family.ends_with(".FCMaterials"), by_name, day, family)
	});
	assert_eq!(
		work.archives
			.iter()
			.map(|&(d, f, _)| (d, f))
			.collect::<Vec<_>>(),
		expected
	);
	let receipts = expected
		.into_iter()
		.map(|(day, family)| (day, family.into()))
		.collect();
	let work = discover_work(
		days,
		finalized_before(now),
		&receipts,
		&options(),
		available,
	)
	.await?;
	assert_eq!(work.probed, 0);

	capture(root, Reconnect, "2024-05-08T01:00:00Z")?;
	capture(root, CaptureReceipt, "2024-05-08T02:00:00Z")?;
	let early = instant("2024-05-09T01:59:59Z");
	let ready = instant("2024-05-09T02:00:00Z");
	let days = gap_days(&read_gaps(root, ready)?.unwrap().gaps, ready);
	let work = discover_work(
		days.clone(),
		finalized_before(early),
		&receipts,
		&options(),
		available,
	)
	.await?;
	assert!(
		work.archives
			.iter()
			.all(|&(d, _, _)| d == day("2024-05-07"))
	);
	let work = discover_work(
		days,
		finalized_before(ready),
		&receipts,
		&options(),
		available,
	)
	.await?;
	assert_eq!(
		work.archives
			.iter()
			.map(|&(day, _, _)| day)
			.collect::<BTreeSet<_>>(),
		[day("2024-05-07"), day("2024-05-08")].into()
	);
	Ok(())
}

#[test]
fn messages_abandoned_before_midnight_keep_their_day() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	let now = instant("2024-05-09T03:00:00Z");
	capture(root, CaptureReceipt, "2024-05-01T12:00:00Z")?;
	// Capture waits for storage from 23:56 on and gives up after midnight. The
	// loss carries the receive time of the first abandoned message.
	capture(root, CaptureLoss, "2024-05-01T23:56:00Z")?;
	capture(root, CaptureFailed, "2024-05-02T00:04:00Z")?;
	edd_eddn::spool::CaptureLock::acquire(root)?.record_event(
		CaptureStart,
		"fixture",
		instant("2024-05-02T00:05:00Z"),
		Some(instant("2024-05-01T23:55:59Z")),
	)?;
	capture(root, CaptureReceipt, "2024-05-02T00:05:10Z")?;
	let gaps = read_gaps(root, now)?.unwrap().gaps;
	assert_eq!(gaps.len(), 1);
	assert_eq!(gaps[0].from, instant("2024-05-01T23:56:00Z"));
	assert_eq!(
		gap_days(&gaps, now),
		["2024-05-01", "2024-05-02"].map(day).into()
	);
	Ok(())
}

#[test]
fn restart_without_stop_uses_durable_spool_tail_or_last_receipt() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	crate::init(root)?;
	let restart = instant("2024-05-08T12:00:00Z");
	let until = "2024-05-08T13:00:00Z";
	let now = instant("2024-05-09T03:00:00Z");
	capture(root, CaptureStart, "2024-05-01T11:00:00Z")?;
	capture(root, CaptureReceipt, "2024-05-01T12:00:00Z")?;
	capture(root, CaptureStart, "2024-05-08T12:00:00Z")?;
	capture(root, CaptureReceipt, until)?;
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(history.gaps[0].from, instant("2024-05-01T12:00:00Z"));
	assert_eq!(gap_days(&history.gaps, now).len(), 8);

	// Retain the exact spool evidence from when the first process was killed.
	fs::remove_file(root.join("capture-events.jsonl"))?;
	capture(root, CaptureStart, "2024-05-01T11:00:00Z")?;
	capture(root, CaptureReceipt, "2024-05-01T12:00:00Z")?;
	let tail = instant("2024-05-05T12:00:00Z");
	let mut queue = edd_eddn::spool::Queue::open(root, edd_eddn::spool::Limits::quota(10_000))?;
	queue.push_batch(&[edd_eddn::spool::Record::encode(&json!({}), tail.into())?])?;
	let stamp = queue.last_capture_before(restart)?;
	assert_eq!(stamp, Some(tail));
	drop(queue);
	edd_eddn::spool::CaptureLock::acquire(root)?.record_event(
		CaptureStart,
		"fixture",
		restart,
		stamp,
	)?;
	capture(root, CaptureReceipt, until)?;
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(
		history.gaps,
		[Gap {
			from: tail,
			until: Some(instant(until))
		}]
	);
	assert_eq!(
		gap_days(&history.gaps, now),
		["2024-05-05", "2024-05-06", "2024-05-07", "2024-05-08"]
			.map(day)
			.into()
	);
	Ok(())
}

#[tokio::test]
async fn reports_bad_lines_and_ignores_legacy_history() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	capture(root, CaptureStart, "2024-01-01T01:00:00Z")?;
	capture(root, Reconnect, "2024-02-01T01:00:00Z")?;
	let legacy = status(root, None).await?.unwrap();
	assert_eq!(legacy["archive_gaps"]["has_receipt_history"], false);
	assert_eq!(legacy["archive_gaps"]["pending_days"], json!([]));
	capture(root, CaptureReceipt, "2024-05-01T12:00:00Z")?;
	let mut log = fs::OpenOptions::new()
		.append(true)
		.open(root.join("capture-events.jsonl"))?;
	writeln!(log, "malformed event")?;
	let now = Utc::now();
	capture_at(root, CaptureLoss, now - Duration::days(1))?;
	log.write_all(b"{\"kind\":\"capture_rece")?;
	let report = status(root, None).await?.unwrap();
	let gaps = &report["archive_gaps"];
	assert_eq!(gaps["has_receipt_history"], true);
	assert_eq!(gaps["invalid_capture_event_lines"], 1);
	assert_eq!(gaps["filled_days"], json!([]));
	assert_eq!(gaps["interruptions"].as_array().unwrap().len(), 1);
	assert_eq!(gaps["interruptions"][0]["until"], Value::Null);
	assert_eq!(
		gaps["pending_days"].as_array().unwrap().last().unwrap()["state"],
		"gap pending archive"
	);
	capture_at(root, CaptureReceipt, now)?;
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(history.invalid_lines, 2);
	assert_eq!(history.gaps[0].until, Some(now));
	Ok(())
}

#[tokio::test]
async fn unavailable_days_do_not_starve_later_downloads() -> Result<()> {
	let first = day("2024-05-01");
	let second = day("2024-05-02");
	let third = day("2024-05-03");
	let families = || edd_galaxy::projected_archive_families();
	let filled = families()
		.filter(|&f| f != "Journal.Scan")
		.map(|f| (first, f.into()))
		.chain(
			families()
				.filter(|&f| !["Journal.Docked", "Commodity"].contains(&f))
				.map(|f| (second, f.into())),
		)
		.collect();
	let work = discover_work(
		[first, second, third].into(),
		day("2024-05-04"),
		&filled,
		&FillOptions {
			max_days: 1,
			..options()
		},
		async |d, family| Ok((d == third && family != "Journal.Scan").then(|| probe(d, family))),
	)
	.await?;
	assert!(work.archives.iter().all(|&(d, _, _)| d == third));
	assert!(
		work.archives
			.iter()
			.map(|&(_, family, _)| family)
			.collect::<Vec<_>>()
			.ends_with(&[
				"Commodity",
				"Outfitting",
				"Outfitting3",
				"Shipyard",
				"CAPI.FCMaterials",
				"Journal.FCMaterials"
			])
	);
	assert_eq!(
		work.pending
			.iter()
			.map(|row| row["state"].as_str().unwrap())
			.collect::<Vec<_>>(),
		[
			"gap pending archive",
			"gap pending archive",
			"gap pending location archive",
			"gap pending archive"
		]
	);
	assert_eq!(work.probed, families().count() + 2);
	Ok(())
}

/// Receipts for every family of a day but those named.
fn filled_except(day: NaiveDate, missing: &[&str]) -> impl Iterator<Item = (NaiveDate, String)> {
	edd_galaxy::projected_archive_families()
		.filter(|family| !missing.contains(family))
		.map(move |family| (day, family.to_owned()))
}

#[tokio::test]
async fn outfitting3_is_found_for_days_filled_before_it() -> Result<()> {
	let first = day("2024-05-01");
	let second = day("2024-05-02");
	// Gap fill had completed the first day before `Outfitting3` was a family.
	// The second day also misses a file that locates systems.
	let filled: Receipts = filled_except(first, &["Outfitting3"])
		.chain(filled_except(second, &["Outfitting3", "Journal.FSDJump"]))
		.collect();
	let work = discover_work(
		[first, second].into(),
		day("2024-05-03"),
		&filled,
		&options(),
		async |d, family| Ok(Some(probe(d, family))),
	)
	.await?;
	assert_eq!(
		work.archives
			.iter()
			.map(|&(d, f, _)| (d, f))
			.collect::<Vec<_>>(),
		[
			(second, "Journal.FSDJump"),
			(first, "Outfitting3"),
			(second, "Outfitting3"),
		]
	);
	assert_eq!(work.probed, 3);
	assert_eq!(work.pending, Vec::<Value>::new());

	// Without the location file of its day, it waits for that file.
	let work = discover_work(
		[second].into(),
		day("2024-05-03"),
		&filled,
		&options(),
		async |d, family| Ok((family != "Journal.FSDJump").then(|| probe(d, family))),
	)
	.await?;
	assert!(work.archives.is_empty());
	assert_eq!(
		work.pending,
		[
			json!({"day":second,"family":"Journal.FSDJump","state":"gap pending archive"}),
			json!({"day":second,"family":"Outfitting3","state":"gap pending location archive"}),
		]
	);
	Ok(())
}

#[test]
fn status_reports_days_filled_before_outfitting3_as_pending_for_it() {
	let now = instant("2024-05-04T03:00:00Z");
	let (first, second) = (day("2024-05-01"), day("2024-05-02"));
	let days = BTreeSet::from([first, second]);
	let mut filled: Receipts = filled_except(first, &["Outfitting3"]).collect();
	filled.extend(filled_except(second, &[]));
	let (filled_days, pending) = day_status(days.clone(), Some(&filled), now);
	assert_eq!(filled_days, [second]);
	assert_eq!(
		pending,
		[json!({"day":first,"families":["Outfitting3"],"state":"gap pending archive"})]
	);

	// Without the receipt ledger, every family of a finalized day is unknown.
	let (filled_days, pending) = day_status(days, None, now);
	assert_eq!(filled_days, Vec::<NaiveDate>::new());
	for row in &pending {
		assert_eq!(row["state"], "receipt status unavailable");
		let families = row["families"].as_array().unwrap();
		assert!(families.contains(&json!("Outfitting")));
		assert!(families.contains(&json!("Outfitting3")));
	}
	assert_eq!(pending.len(), 2);
}

#[test]
fn bounds_gap_download_retention_without_touching_manual_archives() -> Result<()> {
	let root = tempfile::tempdir()?;
	let cache = root.path().join("gap-archives");
	let old = "a".repeat(64);
	let current = "b".repeat(64);
	fs::create_dir_all(cache.join(&old))?;
	fs::create_dir_all(cache.join(&current))?;
	let manual = root.path().join("artifacts").join(&old);
	fs::create_dir_all(&manual)?;
	retain_download(&cache, Some(&current))?;
	assert!(!cache.join(&old).exists());
	assert!(cache.join(current).exists());
	retain_download(&cache, None)?;
	assert_eq!(fs::read_dir(cache)?.count(), 0);
	assert!(manual.exists());
	Ok(())
}

/// Whatever asks for an archive or the database in these passes fails. None of
/// these failures is about an archive, so the day keeps its turn.
async fn recover_offline(
	root: &Path,
	now: fn() -> DateTime<Utc>,
	reserve: u64,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> (Value, Result<()>) {
	let source = Source {
		base: "not a URL".into(),
		loopback: false,
		now,
	};
	let guard = ResourceGuard {
		root: root.into(),
		database_volume: None,
		reserve,
		reporting: crate::reporting::Config::default(),
		fence: None,
		hosted: true,
	};
	let url = Some("not a database");
	let shutdown = std::pin::pin!(shutdown);
	let turn = Turn {
		after: Some(day("2024-04-30")),
		..Turn::default()
	};
	let mut next = turn.clone();
	let outcome = recover(&source, &guard, url, (0, 4096), &mut next, shutdown).await;
	assert_eq!(next, turn);
	outcome
}

#[tokio::test]
async fn a_scheduled_pass_asks_for_nothing_until_a_gap_is_finalized() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let root = directory.path();
	crate::init(root)?;
	crate::scope::configure_scope(root)?;
	let early = || instant("2024-05-02T01:59:59Z");
	let ready = || instant("2024-05-02T02:00:00Z");

	let (report, result) = recover_offline(root, ready, 0, std::future::pending()).await;
	result?;
	assert_eq!(report["pending_days"], json!([]), "no capture log");
	capture(root, CaptureReceipt, "2024-05-01T02:00:00Z")?;
	let (report, result) = recover_offline(root, ready, 0, std::future::pending()).await;
	result?;
	assert_eq!(report["pending_days"], json!([]), "no interruption");

	capture(root, CaptureStop, "2024-05-01T03:00:00Z")?;
	capture(root, CaptureReceipt, "2024-05-01T09:00:00Z")?;
	let (report, result) = recover_offline(root, early, 0, std::future::pending()).await;
	result?;
	assert_eq!(report["pending_days"][0]["day"], "2024-05-01");
	assert_eq!(report["probed_archives"], 0);
	assert_eq!(report["error"], Value::Null);

	// The same gap is picked up once its day is finalized.
	let (report, result) = recover_offline(root, ready, 0, std::future::pending()).await;
	assert!(result.is_err());
	assert!(report["error"].is_string());
	assert_eq!(report["pending_days"][0]["day"], "2024-05-01");
	Ok(())
}

#[tokio::test]
async fn a_scheduled_pass_honors_the_hold_the_storage_guard_and_shutdown() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let root = directory.path();
	crate::init(root)?;
	crate::scope::configure_scope(root)?;
	for (kind, at) in [
		(CaptureReceipt, "2024-05-01T02:00:00Z"),
		(CaptureStop, "2024-05-01T03:00:00Z"),
		(CaptureReceipt, "2024-05-01T09:00:00Z"),
	] {
		capture(root, kind, at)?;
	}
	let now = || instant("2024-05-02T03:00:00Z");

	let (report, result) = recover_offline(root, now, u64::MAX, std::future::pending()).await;
	assert!(crate::interrupt::is_clean_import_stop(&result.unwrap_err()));
	assert_eq!(report["probed_archives"], 0);

	let (_, result) = recover_offline(root, now, 0, std::future::ready(Ok(()))).await;
	assert!(crate::interrupt::import_interrupted(&result.unwrap_err()));
	let lost = std::future::ready(Err(std::io::Error::other("lease lost")));
	let (report, result) = recover_offline(root, now, 0, lost).await;
	assert!(!crate::interrupt::import_interrupted(&result.unwrap_err()));
	assert_eq!(report["error"], "lease lost");

	let hold = Hold {
		reason: "compare first".into(),
		since: Utc::now(),
		until: Utc::now() + Duration::hours(1),
	};
	edd_eddn::storage::atomic(&root.join("import-hold.json"), &hold)?;
	let (report, result) = recover_offline(root, now, 0, std::future::pending()).await;
	result?;
	assert_eq!(report["import_hold"]["reason"], "compare first");
	assert_eq!(report["pending_days"][0]["day"], "2024-05-01");
	Ok(())
}

#[tokio::test]
async fn a_scheduled_pass_takes_the_oldest_importable_day() -> Result<()> {
	let days = ["2024-05-01", "2024-05-02", "2024-05-03"].map(day);
	let one_day = FillOptions {
		max_days: 1,
		..options()
	};
	let mut filled = Receipts::new();
	for expected in days {
		let work = discover_work(
			days.into(),
			day("2024-05-04"),
			&filled,
			&one_day,
			async |day, family| Ok(Some(probe(day, family))),
		)
		.await?;
		assert!(work.archives.iter().all(|&(day, _, _)| day == expected));
		assert_eq!(work.probed, work.archives.len());
		filled.extend(work.archives.iter().map(|&(d, f, _)| (d, f.to_owned())));
	}
	let work = discover_work(
		days.into(),
		day("2024-05-04"),
		&filled,
		&one_day,
		async |_, _| anyhow::bail!("nothing is left to ask for"),
	)
	.await?;
	assert!(work.archives.is_empty());
	Ok(())
}

/// Scheduled passes over days whose archives are all there. An import succeeds
/// unless `broken` says otherwise.
struct Passes {
	days: BTreeSet<NaiveDate>,
	turn: Turn,
	filled: Receipts,
	imported: Vec<NaiveDate>,
}

impl Passes {
	fn over(days: impl IntoIterator<Item = NaiveDate>) -> Self {
		Self {
			days: days.into_iter().collect(),
			turn: Turn::default(),
			filled: Receipts::new(),
			imported: Vec::new(),
		}
	}

	async fn run(
		&mut self,
		reads: impl Fn(&str) -> bool,
		probe: impl AsyncFnMut(NaiveDate, &'static str) -> Result<Option<download::Artifact>>,
		broken: impl Fn(NaiveDate, &str) -> bool,
	) -> Result<()> {
		let mut report = Report::default();
		let options = FillOptions {
			max_days: 1,
			after: self.turn.after,
			..options()
		};
		let result = async {
			let (days, before) = (self.days.clone(), day("2024-05-31"));
			let work =
				super::discover_work(days, before, &self.filled, &options, reads, probe).await?;
			let selected: BTreeSet<_> = work.archives.iter().map(|&(day, ..)| day).collect();
			assert!(selected.len() <= 1, "more than one day");
			report.visited = work.visited;
			for (day, family, _) in work.archives {
				if broken(day, family) {
					let mut text = String::new();
					crate::input::decode(&b"no archive"[..], crate::encoding::Encoding::Bzip2)
						.read_to_string(&mut text)
						.with_context(|| ArchiveFailure {
							action: "import",
							day,
							family,
						})?;
				}
				assert!(self.filled.insert((day, family.into())), "imported twice");
				report.imported = Some(day);
			}
			Ok(())
		}
		.await;
		self.imported.extend(report.imported);
		let filled = day_status(self.days.clone(), Some(&self.filled), options.now).0;
		let pending = &self.days - &filled.into_iter().collect();
		self.turn.finish(&report, &result, &pending);
		result
	}
}

#[tokio::test]
async fn a_day_that_keeps_failing_gives_way_and_is_tried_again() -> Result<()> {
	let [first, second, third] = ["2024-05-01", "2024-05-02", "2024-05-03"].map(day);
	let available = async |day, family| Ok(Some(probe(day, family)));
	let broken = |day, family: &str| day == first && family == "Journal.FSDJump";
	let mut passes = Passes::over([first, second, third]);

	let error = passes
		.run(model_reads, available, broken)
		.await
		.unwrap_err();
	assert_eq!(turn::failed_day(&error), Some(first));
	passes.run(model_reads, available, broken).await?;
	assert_eq!(passes.imported.last(), Some(&second));
	assert_eq!(passes.turn.failed_days()[0]["day"], "2024-05-01");
	passes.run(model_reads, available, broken).await?;
	assert_eq!(passes.imported.last(), Some(&third));

	// Its turn comes round again, and again while nothing else is left. The
	// archives that it already has are not imported twice.
	for _ in 0..2 {
		assert!(passes.run(model_reads, available, broken).await.is_err());
		let failed = passes.turn.failed_days();
		assert_eq!(failed.as_array().unwrap().len(), 1);
		let error = failed[0]["error"].as_str().unwrap();
		assert!(error.starts_with("import 2024-05-01 Journal.FSDJump archive: "));
	}
	passes.run(model_reads, available, |_, _| false).await?;
	assert_eq!(passes.imported.last(), Some(&first));
	assert_eq!(passes.turn.failed_days(), json!([]));
	let families = edd_galaxy::projected_archive_families().count();
	assert_eq!(passes.filled.len(), 3 * families);
	let nothing = async |_, _| anyhow::bail!("nothing is left to ask for");
	passes.run(model_reads, nothing, broken).await
}

#[tokio::test]
async fn failing_metadata_and_days_without_importable_files_give_way() -> Result<()> {
	let [first, second, third] = ["2024-05-01", "2024-05-02", "2024-05-03"].map(day);
	let mut passes = Passes::over([first, second, third]);
	// The site fails for the first day and never had the second.
	let site = async |day, family| {
		anyhow::ensure!(day != first, "metadata HTTP 503");
		Ok((day == third).then(|| probe(day, family)))
	};
	assert!(passes.run(model_reads, site, |_, _| false).await.is_err());
	passes.run(model_reads, site, |_, _| false).await?;
	assert_eq!(passes.imported, [third]);
	let failed = passes.turn.failed_days();
	assert_eq!(failed.as_array().unwrap().len(), 1);
	let error = failed[0]["error"].as_str().unwrap();
	assert!(error.starts_with("discover 2024-05-01 "), "{error}");
	assert!(error.ends_with(" archive: metadata HTTP 503"), "{error}");

	// A day with nothing but files that the tables have no place for.
	let mut passes = Passes::over([first, second]);
	passes.filled = filled_except(first, &["Outfitting3"]).collect();
	let available = async |day, family| Ok(Some(probe(day, family)));
	let reads = |family: &str| family != "Outfitting3";
	passes.run(reads, available, |_, _| false).await?;
	assert_eq!(passes.imported, [second]);
	let work = super::discover_work(
		[first].into(),
		third,
		&passes.filled,
		&options(),
		reads,
		available,
	)
	.await?;
	assert!(work.archives.is_empty());
	assert_eq!(
		work.pending,
		[json!({"day":first,"family":"Outfitting3",
			"state":"the galaxy tables have no place for these messages"})]
	);
	Ok(())
}

fn blamed(error: anyhow::Error) -> bool {
	let failure = ArchiveFailure {
		action: "download",
		day: day("2024-05-01"),
		family: "Commodity",
	};
	turn::failed_day(&error.context(failure)).is_some()
}

#[test]
fn only_a_failure_of_an_archive_costs_a_day_its_turn() {
	assert!(blamed(anyhow::anyhow!("metadata HTTP 503")));
	assert!(!blamed(ImportInterrupted.into()));
	assert!(!blamed(database::Fenced.into()));
	assert!(!blamed(download::NoRoom("disk reserve reached").into()));
	assert!(!blamed(
		anyhow::anyhow!("no room").context(ResourceStop::new("storage budget"))
	));
	assert!(!blamed(std::io::Error::from_raw_os_error(28).into()));
	let refused = std::io::Error::from(ErrorKind::ConnectionRefused);
	assert!(!blamed(sqlx::Error::Io(refused).into()));

	// Without an archive to blame, any other error keeps the turn as well.
	assert_eq!(turn::failed_day(&anyhow::anyhow!("no ledger")), None);
}

#[tokio::test]
#[ignore = "explicit loopback fixture"]
async fn a_stalled_request_costs_a_turn_but_a_refused_connection_does_not() -> Result<()> {
	let socket = tokio::net::TcpSocket::new_v4()?;
	socket.bind("127.0.0.1:0".parse()?)?;
	let url = format!("http://{}/", socket.local_addr()?);

	// Reserve the port without listening, so the connection is refused.
	let mut unreachable = probe(day("2024-05-01"), "Commodity");
	unreachable.url.clone_from(&url);
	let error = download::discover_if_present(unreachable, true).await;
	assert!(!blamed(error.unwrap_err()));

	// Let TCP connect, but never send HTTP headers. A zero-length timeout on
	// a closed port would race the connection refusal.
	let _listener = socket.listen(1)?;
	let slow = reqwest::Client::builder()
		.no_proxy()
		.read_timeout(std::time::Duration::from_secs(1))
		.build()?
		.get(url)
		.send()
		.await
		.unwrap_err();
	assert!(slow.is_timeout() && !slow.is_connect(), "{slow:?}");
	assert!(blamed(slow.into()));
	Ok(())
}

#[test]
fn a_hold_keeps_the_turn() {
	let first = day("2024-05-01");
	let mut turn = Turn::default();
	let report = Report {
		imported: Some(first),
		hold: Some(Hold {
			reason: "compare first".into(),
			since: Utc::now(),
			until: Utc::now(),
		}),
		..Report::default()
	};
	turn.finish(&report, &Ok(()), &[first].into());
	assert_eq!(turn, Turn::default());
}

#[test]
fn archives_come_from_the_public_site_unless_a_test_replaces_it() {
	let source = Source::default();
	assert!(!source.loopback);
	assert_eq!(
		archive_url_in(&source.base, day("2024-05-01"), "Commodity"),
		"https://edgalaxydata.space/EDDN/2024-05/Commodity-2024-05-01.jsonl.bz2"
	);
}

#[cfg(unix)]
mod postgres {
	use super::*;
	use bzip2::{Compression, write::BzEncoder};
	use edd_test_support::IsolatedPostgres;
	use std::{cell::RefCell, collections::HashMap};

	fn archive(records: &[Value]) -> Result<Vec<u8>> {
		let mut encoder = BzEncoder::new(Vec::new(), Compression::fast());
		for record in records {
			writeln!(encoder, "{record}")?;
		}
		Ok(encoder.finish()?)
	}

	struct Fixture {
		files: HashMap<(NaiveDate, &'static str), Vec<u8>>,
		requests: RefCell<Vec<(&'static str, String)>>,
		unavailable: RefCell<HashSet<(NaiveDate, &'static str)>>,
		empty: Vec<u8>,
	}

	impl Fixture {
		fn new(files: HashMap<(NaiveDate, &'static str), Vec<u8>>) -> Result<Self> {
			Ok(Self {
				files,
				requests: RefCell::default(),
				unavailable: RefCell::default(),
				empty: archive(&[])?,
			})
		}

		fn probe(&self, day: NaiveDate, family: &'static str) -> Option<download::Artifact> {
			let mut artifact = probe(day, family);
			self.requests
				.borrow_mut()
				.push(("HEAD", artifact.url.clone()));
			if self.unavailable.borrow().contains(&(day, family)) {
				return None;
			}
			artifact.bytes = self.files.get(&(day, family)).unwrap_or(&self.empty).len() as u64;
			Some(artifact)
		}

		fn fetch(&self, root: &Path, artifact: &download::Artifact) -> Result<()> {
			let archive = root
				.join("artifacts")
				.join(format!("{}.artifact", artifact.id()));
			if archive.try_exists()? {
				return Ok(());
			}
			self.requests
				.borrow_mut()
				.push(("GET", artifact.url.clone()));
			let body = self
				.files
				.iter()
				.find_map(|(&(day, family), bytes)| {
					(probe(day, family).url == artifact.url).then_some(bytes)
				})
				.unwrap_or(&self.empty);
			let source = root.join("fixture.bz2");
			fs::write(&source, body)?;
			download::adopt(root, artifact, &source)?;
			Ok(())
		}

		fn drain_requests(&self) -> Vec<(&'static str, String)> {
			self.requests.take()
		}
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn gaps_are_filled_once_and_after_a_failure() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut galaxy = crate::typed_tests::Fixture::start(&pg).await?;
		let root = galaxy.root().to_owned();
		let first = day("2024-05-01");
		for (event, at) in [
			(CaptureReceipt, "2024-05-01T02:00:00Z"),
			(CaptureStop, "2024-05-01T03:00:00Z"),
			(CaptureReceipt, "2024-05-01T09:00:00Z"),
		] {
			capture(&root, event, at)?;
		}
		let jump = |hour: u32, population| {
			let at = format!("2024-05-01T{hour:02}:00:00Z");
			crate::typed_tests::jump(9, &at, population)
		};
		// The tables already have a newer report than one of the archive.
		galaxy.push(&jump(7, 70))?;
		galaxy.drain().await?;
		let fixture = Fixture::new(HashMap::from([
			((first, "Journal.FSDJump"), archive(&[jump(6, 60)])?),
			((first, "Journal.Location"), archive(&[jump(8, 80)])?),
		]))?;
		fixture
			.unavailable
			.borrow_mut()
			.insert((first, "Journal.Location"));
		let guard = galaxy.guard.clone();
		let url = galaxy.url.clone();
		let run = async || -> Result<Value> {
			let mut report = Report::default();
			fill_at(
				&guard,
				Some(&url),
				options(),
				async |date, family| Ok(fixture.probe(date, family)),
				async |cache, artifact, _, _| fixture.fetch(cache, artifact),
				std::pin::pin!(std::future::pending()),
				&mut report,
			)
			.await?;
			Ok(report.value())
		};
		let is_location = |pending: &&Value| pending["family"] == "Journal.Location";
		let report = run().await?;
		let pending = report["pending_archives"].as_array().context("pending")?;
		let location = pending
			.iter()
			.find(is_location)
			.context("pending archive")?;
		assert_eq!(location["state"], "gap pending archive");
		assert_eq!(galaxy.population(9).await?, 70);

		// Its messages are merged, and its receipt is not stored.
		let receipt = async |db: &mut PgConnection, change: &str| {
			let sql = format!("ALTER TABLE edda_galaxy.archive_receipt {change}");
			sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(db).await
		};
		receipt(
			&mut galaxy.db,
			"ADD CONSTRAINT refuse CHECK (family <> 'Journal.Location')",
		)
		.await?;
		fixture.unavailable.borrow_mut().clear();
		assert!(format!("{:#}", run().await.unwrap_err()).contains("archive_receipt"));
		assert_eq!(galaxy.population(9).await?, 80);
		assert_eq!(fs::read_dir(root.join("gap-archives"))?.count(), 1);
		receipt(&mut galaxy.db, "DROP CONSTRAINT refuse").await?;

		let report = run().await?;
		assert!(report["completed_artifacts"].as_u64() >= Some(1));
		for pending in report["pending_archives"].as_array().context("pending")? {
			assert_eq!(
				pending["state"],
				"the galaxy tables have no place for these messages"
			);
		}
		assert_eq!(galaxy.population(9).await?, 80);
		assert_eq!(fs::read_dir(root.join("gap-archives"))?.count(), 0);
		fixture.drain_requests();
		assert_eq!(run().await?["completed_artifacts"], 0);

		let status = status(&root, Some(&mut galaxy.db))
			.await?
			.context("status")?;
		assert_eq!(status["archive_gaps"]["pending_days"], json!([]));
		drop(galaxy);
		pg.stop().await
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn a_malformed_archive_does_not_keep_the_next_day_waiting() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut galaxy = crate::typed_tests::Fixture::start(&pg).await?;
		let root = galaxy.root().to_owned();
		let (first, second) = (day("2024-05-01"), day("2024-05-02"));
		for (event, at) in [
			(CaptureReceipt, "2024-05-01T02:00:00Z"),
			(CaptureStop, "2024-05-01T03:00:00Z"),
			(CaptureReceipt, "2024-05-02T09:00:00Z"),
		] {
			capture(&root, event, at)?;
		}
		let jump = crate::typed_tests::jump(9, "2024-05-02T06:00:00Z", 60);
		let fixture = Fixture::new(HashMap::from([
			((first, "Journal.FSDJump"), b"no archive".to_vec()),
			((second, "Journal.FSDJump"), archive(&[jump])?),
		]))?;
		let (guard, url) = (galaxy.guard.clone(), galaxy.url.clone());
		let mut turn = Turn::default();
		let mut run = async || {
			let mut report = Report::default();
			let result = fill_at(
				&guard,
				Some(&url),
				FillOptions {
					now: instant("2024-05-03T03:00:00Z"),
					max_days: 1,
					after: turn.after,
					..options()
				},
				async |date, family| Ok(fixture.probe(date, family)),
				async |cache, artifact, _, _| fixture.fetch(cache, artifact),
				std::pin::pin!(std::future::pending()),
				&mut report,
			)
			.await;
			turn.finish(&report, &result, &report.days);
			(report, result)
		};
		let families = edd_galaxy::projected_archive_families().count();

		let (before, result) = run().await;
		assert_eq!(turn::failed_day(&result.unwrap_err()), Some(first));
		let (report, result) = run().await;
		result?;
		assert_eq!(report.imported, Some(second));
		assert_eq!(report.completed, families);
		assert_eq!(galaxy.population(9).await?, 60);

		// Only the first day is left, and only what follows the malformed file.
		let (report, result) = run().await;
		assert_eq!(turn::failed_day(&result.unwrap_err()), Some(first));
		assert_eq!(report.completed, 0);
		assert_eq!(report.probed, families - before.completed);
		drop(galaxy);
		pg.stop().await
	}
}
