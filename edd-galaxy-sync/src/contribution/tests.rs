use super::*;
use crate::{
	artifact_kind::ArtifactKind,
	encoding::Encoding,
	import::{ImportMode, import_with_shutdown},
	init,
	scope::configure_scope,
	spansh_chain::{MonthMode, MonthObservations},
	typed_tests::{Fixture, address, fail_at, jump, record, recover, trade},
};
use anyhow::Context;
use edd_eddn::storage::atomic;
use edd_galaxy_store::Changes;
use edd_test_support::IsolatedPostgres;
use std::fs;

fn at(text: &str) -> Time {
	format!("2026-01-{text}:00Z").parse().unwrap()
}

/// The lines of `capture-events.jsonl`, as the listener writes them.
fn log(events: &[(&str, &str)]) -> Vec<u8> {
	let line = |(time, kind): &(&str, &str)| format!("{}\n", json!({"at": at(time), "kind": kind}));
	events.iter().map(line).collect::<String>().into_bytes()
}

fn known(events: &[(&str, &str)], alive: Option<&str>) -> Option<Capture> {
	Capture::from_log(&log(events), alive.map(at), at("20T00:00")).unwrap()
}

#[test]
fn a_window_without_interruptions_is_not_one_without_evidence() {
	let (start, end) = (at("10T22:00"), at("11T22:00"));
	let nothing = json!({"evidence": "none", "evidence_from": null, "evidence_until": null,
		"interruptions": null});
	assert_eq!(capture_in(None, start, end), nothing);
	// Only a receipt says that capture worked.
	assert!(known(&[("09T00:00", "capture_start")], Some("12T00:00")).is_none());
	// It began after the window, or nothing is known after an earlier receipt.
	let receipt = |time| known(&[(time, "capture_receipt")], None);
	assert_eq!(
		capture_in(receipt("12T00:00").as_ref(), start, end),
		nothing
	);
	assert_eq!(
		capture_in(receipt("09T00:00").as_ref(), start, end),
		nothing
	);

	let alive = known(&[("09T00:00", "capture_receipt")], Some("12T00:00"));
	let found = capture_in(alive.as_ref(), start, end);
	assert_eq!(found["evidence"], "complete");
	assert_eq!(
		found["interruptions"],
		json!({"count": 0, "overlap_seconds": 0, "newest": []})
	);
}

#[test]
fn only_the_part_of_an_interruption_in_the_window_counts() {
	let (start, end) = (at("10T22:00"), at("11T22:00"));
	let events = [
		("09T00:00", "capture_receipt"),
		("09T01:00", "reconnect"),
		("09T02:00", "capture_receipt"),
		("10T21:00", "capture_stop"),
		("10T23:00", "capture_receipt"),
		("11T10:00", "reconnect"),
		("11T10:05", "capture_receipt"),
		("11T21:30", "capture_failed"),
		("12T01:00", "capture_receipt"),
	];
	let found = capture_in(known(&events, None).as_ref(), start, end);
	assert_eq!(found["evidence"], "complete");
	assert_eq!(found["interruptions"]["count"], 3);
	assert_eq!(found["interruptions"]["overlap_seconds"], 95 * 60);
	assert_eq!(found["interruptions"]["newest"][0]["cause"], "capture_stop");

	// The last one goes on, and that is known until now.
	let found = capture_in(known(&events[..8], None).as_ref(), start, end);
	assert_eq!(found["evidence"], "complete");
	assert_eq!(found["interruptions"]["overlap_seconds"], 95 * 60);
	assert_eq!(found["interruptions"]["newest"][2]["until"], json!(null));
}

#[test]
fn a_window_that_is_known_in_part_says_so() {
	let (start, end) = (at("10T22:00"), at("11T22:00"));
	let late = known(&[("11T00:00", "capture_receipt")], Some("12T00:00"));
	let found = capture_in(late.as_ref(), start, end);
	assert_eq!(found["evidence"], "partial");
	assert_eq!(found["evidence_from"], json!(at("11T00:00")));
	assert_eq!(found["evidence_until"], json!(end));

	// Nobody knows how the listener went on.
	let silent = known(&[("09T00:00", "capture_receipt")], Some("11T12:00"));
	let found = capture_in(silent.as_ref(), start, end);
	assert_eq!(found["evidence"], "partial");
	assert_eq!(found["evidence_until"], json!(at("11T12:00")));

	let mut events = log(&[("09T00:00", "capture_receipt")]);
	events.extend(b"{\"at\": 5}\n{\"at\"");
	let damaged = Capture::from_log(&events, Some(at("12T00:00")), at("20T00:00")).unwrap();
	let found = capture_in(damaged.as_ref(), start, end);
	assert_eq!(found["evidence"], "partial");
	// Somebody may still be writing the last line.
	assert_eq!(found["invalid_capture_event_lines"], 1);
}

#[test]
fn the_list_of_interruptions_is_bounded() {
	let mut events = Vec::new();
	let times: Vec<_> = (0..24).map(|hour| format!("11T{hour:02}:00")).collect();
	for (number, time) in times.iter().enumerate() {
		let kind = if number % 2 == 0 {
			"capture_receipt"
		} else {
			"reconnect"
		};
		events.push((time.as_str(), kind));
	}
	let found = capture_in(
		known(&events, None).as_ref(),
		at("11T00:00"),
		at("12T00:00"),
	);
	assert_eq!(found["interruptions"]["count"], 12);
	let newest = found["interruptions"]["newest"].as_array().unwrap();
	assert_eq!(newest.len(), INTERRUPTIONS);
	assert_eq!(newest.last().unwrap()["from"], json!(at("11T23:00")));
}

fn new_systems(count: u64) -> Contribution {
	Contribution {
		systems: Changes {
			observed: count,
			new: count,
			..Changes::default()
		},
		..Contribution::default()
	}
}

#[test]
fn records_that_nobody_measured_are_counted_apart() {
	let mut measurement = Measurement {
		compressed_bytes: 7,
		..Measurement::default()
	};
	let refused = Outcome::Refused {
		sqlstate: "54000".into(),
		error: "too long".into(),
	};
	let outcomes = [
		Outcome::Merged,
		Outcome::Merged,
		refused,
		Outcome::Unreadable("no JSON".into()),
		Outcome::Nothing("nothing in it"),
	];
	measurement.add(&outcomes, Some(new_systems(2)));
	measurement.add(&outcomes[..1], None);
	assert_eq!(
		measurement.records,
		Records {
			merged: 3,
			refused: 1,
			unreadable: 1,
			ignored: 1,
			unmeasured: 1,
		}
	);
	assert_eq!(measurement.added, new_systems(2));
	let saved = serde_json::to_vec(&measurement).unwrap();
	let loaded: Measurement = serde_json::from_slice(&saved).unwrap();
	assert_eq!(loaded, measurement);
}

fn dump(kind: ArtifactKind, day: u32) -> Artifact {
	let end = at(&format!("{day:02}T04:00"));
	Artifact {
		url: format!("https://example.invalid/{kind}.gz"),
		bytes: 1_000,
		sha256: None,
		etag: format!("\"{kind} {day}\""),
		encoding: Encoding::Gzip,
		kind,
		coverage_start: end - TimeDelta::days(1),
		coverage_end: end,
	}
}

/// Leaves a root as an import would.
fn import(root: &Path, artifact: &Artifact, mut progress: Progress) -> Result<()> {
	let intake = Scope::ALL.intake();
	progress.scope_hash.clone_from(&intake);
	spansh_chain::record(root, artifact, &progress, MonthMode::Normal)?;
	let path = format!("imports/{}-{intake}.json", artifact.id());
	atomic(&root.join(path), &progress)
}

fn complete(contribution: Option<Measurement>) -> Progress {
	Progress {
		ordinal: 5,
		complete: true,
		contribution,
		..Progress::default()
	}
}

fn root() -> Result<tempfile::TempDir> {
	let root = tempfile::tempdir()?;
	init(root.path())?;
	configure_scope(root.path())?;
	Ok(root)
}

fn generations(root: &Path) -> Result<Vec<Value>> {
	let report = report(root, at("30T00:00"))?.context("no report")?;
	let list = &report["spansh_contributions"]["generations"];
	Ok(list.as_array().context("no list")?.clone())
}

#[test]
fn a_new_import_has_no_checkpoint_yet() -> Result<()> {
	let root = root()?;
	let progress = Progress {
		scope_hash: Scope::ALL.intake(),
		..Progress::default()
	};
	spansh_chain::record(
		root.path(),
		&dump(ArtifactKind::Day, 3),
		&progress,
		MonthMode::Normal,
	)?;
	let list = generations(root.path())?;
	assert_eq!(list[0]["measurement"], "unavailable");
	assert_eq!(list[0]["reasons"], json!(["no checkpoint yet"]));
	Ok(())
}

#[test]
fn the_report_says_what_is_not_known() -> Result<()> {
	let root = root()?;
	let root = root.path();
	assert!(report(root, at("30T00:00"))?.is_none());
	import(root, &dump(ArtifactKind::Full, 2), complete(None))?;
	assert!(report(root, at("30T00:00"))?.is_none());

	let artifact = dump(ArtifactKind::Day, 3);
	let mut measurement = Measurement::new(&artifact, 0);
	measurement.processing = Duration::from_millis(12_700);
	measurement.add(&[const { Outcome::Merged }; 5], Some(new_systems(5)));
	let mut observed = complete(Some(measurement.clone()));
	observed.observed_data_cutoff = Some(at("02T21:00"));
	observed.observation_scan_start = Some(1);
	import(root, &artifact, observed)?;
	// By an earlier version.
	import(root, &dump(ArtifactKind::Day, 4), complete(None))?;
	let elsewhere = Progress {
		merged_elsewhere: true,
		..complete(None)
	};
	import(root, &dump(ArtifactKind::Day, 5), elsewhere)?;
	let elsewhere = Progress {
		merged_elsewhere: true,
		..complete(Some(measurement.clone()))
	};
	import(root, &dump(ArtifactKind::Day, 6), elsewhere)?;
	let interrupted = Progress {
		complete: false,
		..complete(Some(measurement.clone()))
	};
	import(root, &dump(ArtifactKind::Day, 7), interrupted)?;
	let resumed = Measurement::new(&dump(ArtifactKind::Day, 8), 3);
	import(root, &dump(ArtifactKind::Day, 8), complete(Some(resumed)))?;
	import(root, &dump(ArtifactKind::Day, 9), complete(None))?;
	let damaged = format!(
		"imports/{}-{}.json",
		dump(ArtifactKind::Day, 9).id(),
		Scope::ALL.intake()
	);
	fs::write(root.join(damaged), "{")?;
	import(root, &dump(ArtifactKind::Day, 10), Progress::default())?;

	let list = generations(root)?;
	let states: Vec<_> = list
		.iter()
		.rev()
		.map(|one| {
			(
				one["measurement"].as_str().unwrap(),
				one["reasons"][0].as_str(),
				one["added"].is_null(),
			)
		})
		.collect();
	assert_eq!(
		states,
		[
			("complete", None, false),
			(
				"unavailable",
				Some("it was imported without measuring"),
				true
			),
			(
				"unavailable",
				Some("the tables had this dump before this root imported it"),
				true
			),
			(
				"partial",
				Some("the tables had the rest before this root imported it"),
				false
			),
			("partial", Some("the import is not complete"), false),
			(
				"partial",
				Some("some records may have been merged without being measured"),
				false
			),
			("unavailable", Some("its checkpoint cannot be read"), true),
			("unavailable", Some("no checkpoint yet"), true),
		]
	);

	let first = list.last().context("no generation")?;
	assert_eq!(first["tier"], "day");
	assert_eq!(first["etag"], "\"day 3\"");
	assert_eq!(first["compressed_bytes"], 1_000);
	assert_eq!(first["processing_seconds"], 12);
	assert_eq!(first["records"]["read"], 5);
	assert_eq!(first["records"]["merged"], 5);
	assert_eq!(first["added"]["systems"]["new"], 5);
	assert_eq!(first["added"]["bodies"]["observed"], 0);
	assert_eq!(
		first["window"],
		json!({"start": at("01T21:00"), "end": at("02T21:00"), "basis": "observed"})
	);
	assert_eq!(first["capture"]["evidence"], "none");
	assert_eq!(list[6]["window"]["basis"], "nominal");
	assert_eq!(list[6]["window"]["end"], json!(at("03T22:00")));
	Ok(())
}

#[test]
fn the_report_reads_the_capture_log_of_the_root() -> Result<()> {
	let root = root()?;
	let root = root.path();
	import(root, &dump(ArtifactKind::Day, 3), complete(None))?;
	let events = [
		("01T00:00", "capture_receipt"),
		("02T10:00", "reconnect"),
		("02T10:01", "capture_receipt"),
	];
	fs::write(root.join("capture-events.jsonl"), log(&events))?;
	let evidence = || -> Result<Value> { Ok(generations(root)?[0]["capture"].clone()) };
	let found = evidence()?;
	assert_eq!(found["evidence"], "partial");
	assert_eq!(found["evidence_until"], json!(at("02T10:01")));
	atomic(
		&root.join("listener.json"),
		&json!({"last_durable_at": at("04T00:00")}),
	)?;
	let found = evidence()?;
	assert_eq!(found["evidence"], "complete");
	assert_eq!(found["interruptions"]["overlap_seconds"], 60);
	Ok(())
}

#[test]
fn a_month_without_an_observed_start_has_no_window() -> Result<()> {
	let root = root()?;
	let progress = Progress {
		month_observations: Some(MonthObservations::default()),
		..complete(None)
	};
	import(root.path(), &dump(ArtifactKind::Month, 9), progress)?;
	let list = generations(root.path())?;
	assert_eq!(list[0]["tier"], "month");
	assert_eq!(list[0]["window"], json!(null));
	assert_eq!(list[0]["capture"], json!(null));
	Ok(())
}

#[test]
fn the_report_has_the_newest_generations() -> Result<()> {
	let root = root()?;
	for day in 1..=17 {
		for kind in [ArtifactKind::Day, ArtifactKind::Week] {
			import(root.path(), &dump(kind, day), complete(None))?;
		}
	}
	let report = report(root.path(), at("30T00:00"))?.context("no report")?;
	let report = &report["spansh_contributions"];
	assert_eq!(report["generations_truncated"], true);
	let list = report["generations"].as_array().context("no list")?;
	assert_eq!(list.len(), GENERATIONS);
	assert_eq!(list[0]["etag"], "\"week 17\"");
	assert_eq!(list[GENERATIONS - 1]["etag"], "\"day 2\"");
	Ok(())
}

const DUMPED: &str = "2026-12-10T18:00:00Z";
const EARLIER: &str = "2026-12-10T12:00:00Z";
const MARKS: &str = "SELECT count(*) FROM galaxy.source_position WHERE source LIKE 'measured %'";

fn records(count: u64) -> Vec<Value> {
	(100..100 + count)
		.map(|number| record(number, DUMPED, 1_000))
		.collect()
}

fn measured(fixture: &Fixture, artifact: &Artifact) -> Result<Measurement> {
	let progress = fixture.progress(artifact)?;
	progress.contribution.context("nothing was measured")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn a_dump_is_compared_with_what_messages_left() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	fixture.push(&jump(9, EARLIER, 1_000))?;
	fixture.push(&jump(10, EARLIER, 1_000))?;
	fixture.push(&jump(11, "2026-12-10T20:00:00Z", 1_000))?;
	fixture.drain().await?;
	let mut known = record(11, DUMPED, 900);
	known["bodyCount"] = json!(null);
	let dump = fixture.artifact(
		ArtifactKind::Day,
		&[
			record(9, DUMPED, 1_100),
			record(10, DUMPED, 1_000),
			known,
			record(12, DUMPED, 0),
		],
	)?;
	fixture.import(&dump).await?;

	let found = measured(&fixture, &dump)?;
	let expected = Contribution {
		systems: Changes {
			observed: 4,
			new: 1,
			changed: 1,
			changed_and_filled: 1,
			filled: 1,
			unchanged: 1,
			..Changes::default()
		},
		..Contribution::default()
	};
	assert_eq!(found.added, expected);
	assert_eq!(found.compressed_bytes, dump.bytes);
	assert!(found.processing > Duration::ZERO);
	assert_eq!(found.records.merged, 4);
	let now = Utc::now();
	let report = report(fixture.root(), now)?.context("no report")?;
	let generation = &report["spansh_contributions"]["generations"][0];
	assert_eq!(generation["measurement"], "complete");
	assert_eq!(generation["added"], json!(expected));
	assert_eq!(fixture.count(MARKS).await?, 0);

	// The same generation again adds nothing to the numbers, and neither does an
	// archive.
	fixture.import(&dump).await?;
	let archive = fixture.artifact(ArtifactKind::Archive, &[trade(9, EARLIER, 5)])?;
	fixture.import(&archive).await?;
	assert!(fixture.progress(&archive)?.contribution.is_none());
	assert_eq!(super::report(fixture.root(), now)?, Some(report));
	drop(fixture);
	pg.stop().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn a_failed_attempt_leaves_what_it_may_have_merged_unmeasured() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let dump = fixture.artifact(ArtifactKind::Day, &records(2_500))?;
	// The second part fails.
	fail_at(&mut fixture.db, 100 + 1_200).await?;
	assert!(fixture.import(&dump).await.is_err());
	let found = measured(&fixture, &dump)?;
	assert_eq!(found.added, new_systems(1_000));
	assert_eq!(found.records.unmeasured, 0);
	recover(&mut fixture.db).await?;
	fixture.import(&dump).await?;
	let found = measured(&fixture, &dump)?;
	assert_eq!(found.added, new_systems(1_500));
	assert_eq!(found.records.merged, 2_500);
	assert_eq!(found.records.unmeasured, 1_000);
	assert_eq!(doubts(&fixture.progress(&dump)?).0, "partial");
	assert_eq!(fixture.count(MARKS).await?, 0);

	// The other dump has the same systems, and one more that fails. The database
	// remembers how far it came without the checkpoint.
	let mut again = records(1_500);
	again.push(record(5_000, DUMPED, 1_000));
	let dump = fixture.artifact(ArtifactKind::Week, &again)?;
	fail_at(&mut fixture.db, 5_000).await?;
	assert!(fixture.import(&dump).await.is_err());
	assert_eq!(fixture.count(MARKS).await?, 1);
	let intake = Scope::ALL.intake();
	let path = format!("imports/{}-{intake}.json", dump.id());
	fs::remove_file(fixture.root().join(path))?;
	recover(&mut fixture.db).await?;
	fixture.import(&dump).await?;
	let found = measured(&fixture, &dump)?;
	assert_eq!(found.added, Contribution::default());
	assert_eq!(found.records.unmeasured, 1_501);
	let stored = format!(
		"SELECT count(*) FROM galaxy.system WHERE address = {}",
		address(5_000)
	);
	assert_eq!(fixture.count(&stored).await?, 1);
	drop(fixture);
	pg.stop().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn an_import_that_stops_between_parts_loses_no_numbers() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	// With the first part comes a worker that is behind, so the second one waits.
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"CREATE FUNCTION public.fall_behind() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
			INSERT INTO edda_galaxy.eddn_worker_status
				(host, root, scope_hash, ack, captured_through, started_at, updated_at)
			VALUES ('fixture', '/fixture', 'fixture', 1, 5000, now(), now() + interval '1 hour');
			RETURN NULL; END $$;
		CREATE TRIGGER fall_behind AFTER INSERT ON galaxy.system FOR EACH ROW
			WHEN (NEW.address = {}) EXECUTE FUNCTION public.fall_behind()",
		address(100)
	)))
	.execute(&mut fixture.db)
	.await?;
	let dump = fixture.artifact(ArtifactKind::Day, &records(1_500))?;
	let mut other = crate::database::connect(Some(&fixture.url)).await?;
	let shutdown = async move {
		let merged = async {
			loop {
				let count: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
					.fetch_one(&mut other)
					.await?;
				if count > 0 {
					return Ok::<_, sqlx::Error>(());
				}
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		};
		merged.await.map_err(std::io::Error::other)
	};
	let stopped = import_with_shutdown(
		fixture.root(),
		Some(&fixture.url),
		&dump,
		16_777_216,
		&fixture.guard,
		ImportMode::Local {
			month_mode: MonthMode::Bootstrap,
		},
		shutdown,
	)
	.await;
	assert!(stopped.is_err());
	let progress = fixture.progress(&dump)?;
	assert_eq!((progress.ordinal, progress.complete), (1_000, false));
	assert_eq!(doubts(&progress).0, "partial");
	assert_eq!(measured(&fixture, &dump)?.added, new_systems(1_000));

	sqlx::raw_sql(
		"DROP FUNCTION public.fall_behind() CASCADE; DELETE FROM edda_galaxy.eddn_worker_status",
	)
	.execute(&mut fixture.db)
	.await?;
	fixture.import(&dump).await?;
	let found = measured(&fixture, &dump)?;
	assert_eq!(found.added, new_systems(1_500));
	assert_eq!(found.records.unmeasured, 0);
	assert_eq!(doubts(&fixture.progress(&dump)?).0, "complete");
	drop(fixture);
	pg.stop().await?;
	Ok(())
}
