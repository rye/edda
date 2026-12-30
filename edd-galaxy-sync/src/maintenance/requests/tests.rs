//! Requests with a table and a clock of the test. No server.
use super::*;
use anyhow::bail;
use std::collections::VecDeque;

const BEFORE: &str = "2026-12-20T22:00:00Z";
const AFTER: &str = "2026-12-24T22:00:00Z";

fn coverage(until: &str) -> Value {
	json!({"chain":{"covered_until":until}})
}

const fn ended(name: &'static str) -> Outcome {
	Outcome { name, reason: None }
}

/// A scheduled pass that found every kind of trouble.
fn troubled(error: &str) -> Value {
	json!({
		"at": "2026-12-25T06:00:00Z",
		"error": error,
		"broken_chain": {"previous_end": BEFORE, "gap_seconds": 86_400,
			"recovery_command": "maintain --rebootstrap month --once"},
		"coverage": "partial; cycle failed, previous coverage retained",
		"archive_recovery": {"error": null,
			"failed_days": [{"day": "2026-12-01", "error": "no archive"}]},
		"retirements": [{"artifact": "old"}],
	})
}

#[test]
fn a_check_without_progress_keeps_every_scheduled_finding() {
	let scheduled = troubled("month: HTTP 503");
	let unchanged = json!({"at":"now","result":ALREADY_IMPORTED,"spansh_coverage":{}});
	let failed = json!({"at":"now","error":"day: HTTP 404","broken_chain":null,"retirements":[]});
	let error = super::super::cycle_error(&scheduled);
	for (outcome, report) in [
		("unchanged", &unchanged),
		("failed", &failed),
		("interrupted", &failed),
	] {
		let mut state = merge(
			&scheduled,
			ArtifactKind::Day,
			ended(outcome),
			report.clone(),
			coverage(BEFORE),
		);
		assert_eq!(super::super::cycle_error(&state), error, "{outcome}");
		let mut chain = coverage(BEFORE);
		super::super::keep_broken_chain(&mut chain, &state);
		assert_eq!(
			chain["broken_chain"], scheduled["broken_chain"],
			"{outcome}"
		);
		let state = state.as_object_mut().unwrap();
		let manual = state.remove("manual_request").unwrap();
		assert_eq!(state.remove("spansh_coverage"), Some(coverage(BEFORE)));
		assert_eq!(json!(state), scheduled, "{outcome}");
		assert_eq!(
			(&manual["tier"], &manual["outcome"]),
			(&json!("day"), &json!(outcome))
		);
		assert_eq!(manual["error"], report["error"]);
		assert_eq!(manual.get("broken_chain"), None);
	}
}

#[test]
fn a_manual_failure_is_not_a_failure_of_the_schedule() {
	let scheduled = json!({"at":"then","result":"no newer snapshot"});
	let report = json!({"at":"now","error":"week: HTTP 404"});
	let gap = Outcome {
		name: "failed",
		reason: Some(Reason::Gap),
	};
	let state = merge(
		&scheduled,
		ArtifactKind::Week,
		gap,
		report,
		coverage(BEFORE),
	);
	assert_eq!(super::super::cycle_error(&state), None);
	assert_eq!(state["manual_request"]["reason"], "gap");
	assert_eq!(state["result"], "no newer snapshot");
	assert_eq!(state["manual_request"]["error"], "week: HTTP 404");
}

#[test]
fn new_coverage_ends_the_break_but_not_other_errors() {
	let report = json!({"at":"now","artifact":"new","kind":"week"});
	let chain_error = format!("{}; no rolling tier bridges it", spansh_chain::BROKEN);
	for (error, kept) in [
		(chain_error.as_str(), None),
		("month: HTTP 503", Some("month: HTTP 503")),
	] {
		let scheduled = troubled(error);
		let state = merge(
			&scheduled,
			ArtifactKind::Week,
			ended("completed"),
			report.clone(),
			coverage(AFTER),
		);
		assert_eq!(state.get("broken_chain"), None);
		assert_eq!(state.get("error").and_then(Value::as_str), kept);
		assert_eq!(state["archive_recovery"], scheduled["archive_recovery"]);
		assert_eq!(state["spansh_coverage"], coverage(AFTER));
		assert_eq!(state["manual_request"]["artifact"], "new");
	}
}

#[test]
fn an_outcome_names_what_the_pass_did() {
	let skipped = json!({"result": ALREADY_IMPORTED});
	let elsewhere = json!({"kind":"week","merged_elsewhere":true});
	let imported = json!({"kind":"week","merged_elsewhere":false});
	let error = anyhow::anyhow!("week: HTTP 404");
	assert_eq!(outcome(false, None, &skipped), ended("unchanged"));
	assert_eq!(outcome(false, None, &elsewhere), ended("unchanged"));
	assert_eq!(outcome(false, None, &imported), ended("completed"));
	assert_eq!(outcome(false, Some(&error), &skipped).name, "failed");
	assert_eq!(outcome(true, Some(&error), &skipped), ended("interrupted"));
}

#[test]
fn a_failure_is_told_apart_by_a_code() {
	let http = || anyhow::anyhow!("HTTP 404 of https://user@host.invalid/week.gz");
	for (error, code) in [
		(Reason::Gap.into(), "gap"),
		(http().context(Reason::CheckFailed), "check_failed"),
		(
			http().context("probe").context(Reason::DownloadFailed),
			"download_failed",
		),
		(
			anyhow::Error::from(NoRoom("disk reserve reached")).context(Reason::DownloadFailed),
			"no_space",
		),
		(
			ResourceStop::new("/private has 1 free bytes").into(),
			"no_space",
		),
		(http(), "import_failed"),
	] {
		let reason = outcome(false, Some(&error), &Value::Null).reason;
		assert_eq!(reason.map(Reason::code), Some(code), "{error:#}");
	}
}

enum Step {
	Fail,
	Hang,
	Lost,
	Nothing,
	Day,
}

/// Plays one step for each call. Without a step, there is no request.
#[derive(Default)]
struct Script {
	steps: VecDeque<Step>,
	calls: Vec<String>,
	/// How many times the table is not there, or not granted.
	missing: usize,
}

impl Script {
	async fn play(&mut self, call: String) -> Result<Option<ArtifactKind>> {
		self.calls.push(call);
		match self.steps.pop_front().unwrap_or(Step::Nothing) {
			Step::Fail => bail!("connection reset"),
			Step::Hang => std::future::pending().await,
			Step::Lost => Err(Fenced.into()),
			Step::Nothing => Ok(None),
			Step::Day => Ok(Some(ArtifactKind::Day)),
		}
	}
}

impl Table for Script {
	async fn available(&mut self) -> Result<bool> {
		self.play("available".into()).await?;
		let missing = self.missing > 0;
		self.missing = self.missing.saturating_sub(1);
		Ok(!missing)
	}

	async fn interrupt(&mut self) -> Result<()> {
		self.play("interrupt".into()).await.map(|_| ())
	}

	async fn take(&mut self) -> Result<Option<ArtifactKind>> {
		self.play("take".into()).await
	}

	async fn finish(&mut self, tier: ArtifactKind, outcome: Outcome) -> Result<()> {
		self.play(format!("{tier} {}", outcome.name))
			.await
			.map(|_| ())
	}

	fn disconnect(&mut self) {
		self.calls.push("disconnect".into());
	}
}

fn script(steps: impl Into<VecDeque<Step>>) -> Requests<Script> {
	Requests::new(Script {
		steps: steps.into(),
		..Script::default()
	})
}

fn in_minutes(minutes: i64) -> DateTime<Utc> {
	Utc::now() + chrono::TimeDelta::minutes(minutes)
}

#[tokio::test(start_paused = true)]
async fn failed_polls_are_tried_again() -> Result<()> {
	let mut requests = script([
		Step::Fail,
		Step::Hang,
		Step::Nothing,
		Step::Fail,
		Step::Nothing,
		Step::Nothing,
		Step::Day,
	]);
	assert_eq!(
		requests.wait(in_minutes(10)).await?,
		Some(ArtifactKind::Day)
	);
	assert_eq!(
		requests.table.calls,
		[
			"available",
			"disconnect",
			"available",
			"disconnect",
			"available",
			"take",
			"disconnect",
			"available",
			"take",
			"take"
		]
	);
	Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_schedule_does_not_depend_on_requests() -> Result<()> {
	let mut missing = script([]);
	missing.table.missing = usize::MAX;
	let failing = script(
		std::iter::repeat_with(|| Step::Fail)
			.take(99)
			.collect::<VecDeque<_>>(),
	);
	for mut requests in [missing, failing] {
		let start = Instant::now();
		assert_eq!(requests.wait(in_minutes(2)).await?, None);
		let waited = start.elapsed();
		assert!(waited > Duration::from_secs(115) && waited < Duration::from_secs(125));
		if requests.table.missing > 0 {
			assert_eq!(
				requests.table.calls,
				["available", "disconnect", "available", "disconnect"]
			);
		}
	}
	Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_outcome_is_recorded_before_the_next_claim() -> Result<()> {
	let mut requests = script([
		Step::Hang,
		Step::Nothing,
		Step::Fail,
		Step::Nothing,
		Step::Nothing,
		Step::Day,
	]);
	requests
		.finish(ArtifactKind::Week, ended("completed"))
		.await?;
	assert_eq!(
		requests.wait(in_minutes(10)).await?,
		Some(ArtifactKind::Day)
	);
	assert_eq!(
		requests.table.calls,
		[
			"week completed",
			"disconnect",
			"available",
			"week completed",
			"disconnect",
			"available",
			"week completed",
			"take"
		]
	);
	Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_lost_lease_ends_maintenance() {
	let taking = script([Step::Nothing, Step::Lost])
		.wait(in_minutes(10))
		.await;
	assert!(taking.unwrap_err().is::<Fenced>());
	let finishing = script([Step::Lost])
		.finish(ArtifactKind::Day, ended("failed"))
		.await;
	assert!(finishing.unwrap_err().is::<Fenced>());
	let starting = script([Step::Nothing, Step::Lost]).start().await;
	assert!(starting.unwrap_err().is::<Fenced>());
}

#[tokio::test(start_paused = true)]
async fn a_table_that_appears_later_is_used() -> Result<()> {
	let mut requests = script([Step::Nothing, Step::Nothing, Step::Nothing, Step::Day]);
	requests.table.missing = 2;
	requests.start().await?;
	assert_eq!(requests.table.calls, ["available", "disconnect"]);
	let start = Instant::now();
	assert_eq!(
		requests.wait(in_minutes(10)).await?,
		Some(ArtifactKind::Day)
	);
	assert_eq!(start.elapsed(), 2 * RECHECK);
	assert_eq!(
		requests.table.calls[2..],
		["available", "disconnect", "available", "take"]
	);
	Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_new_holder_first_settles_dead_requests_and_goes_on_without() -> Result<()> {
	for (steps, calls) in [
		(vec![], vec!["available", "interrupt"]),
		(vec![Step::Fail], vec!["available", "disconnect"]),
		(
			vec![Step::Nothing, Step::Hang],
			vec!["available", "interrupt", "disconnect"],
		),
	] {
		let mut requests = script(steps);
		requests.start().await?;
		assert_eq!(requests.table.calls, calls);
	}
	Ok(())
}

/// A status row whose first connection hangs.
struct Row<'a> {
	connection: usize,
	tries: &'a mut Vec<usize>,
	replaced: bool,
	lost: bool,
}

impl Write for Row<'_> {
	async fn write(&mut self) -> Result<()> {
		self.tries.push(self.connection);
		if self.lost {
			return Err(Fenced.into());
		}
		if self.connection == 0 {
			std::future::pending::<()>().await;
		}
		Ok(())
	}

	async fn reconnect(&mut self) -> Result<()> {
		tokio::task::yield_now().await;
		anyhow::ensure!(self.replaced, "down");
		self.connection += 1;
		Ok(())
	}
}

#[tokio::test(start_paused = true)]
async fn the_status_gets_a_new_connection_and_one_more_try() {
	for manual in [false, true] {
		for (replaced, lost, tried) in [
			(true, false, vec![0, 1]),
			(false, false, vec![0]),
			(true, true, vec![0]),
		] {
			let mut tries = Vec::new();
			let row = Row {
				connection: 0,
				tries: &mut tries,
				replaced,
				lost,
			};
			let result = write_status(manual, row).await;
			assert_eq!(tries, tried);
			if lost {
				assert!(result.unwrap_err().is::<Fenced>());
			} else {
				assert_eq!(
					result.is_ok(),
					replaced || manual,
					"only a manual pass goes on"
				);
			}
		}
	}
}

#[test]
fn only_a_real_failure_of_a_requested_dump_is_marked() {
	let failure = || anyhow::anyhow!("day: HTTP 404");
	let asked = Some(Ended::Asked);
	assert!(failed_pass(true, asked, failure()).is::<ManualPass>());
	assert!(!failed_pass(false, asked, failure()).is::<ManualPass>());
	assert!(!failed_pass(true, Some(Ended::Failed), failure()).is::<ManualPass>());
	for lease in [Fenced.into(), Lost.into()] {
		assert!(!failed_pass(true, asked, lease).is::<ManualPass>());
	}
	for clean in [
		crate::interrupt::ImportInterrupted.into(),
		ResourceStop::new("disk").into(),
	] {
		assert!(is_clean_import_stop(&failed_pass(true, asked, clean)));
	}
}

#[test]
fn a_failed_request_does_not_hide_that_live_messages_failed() {
	let manual = || {
		let error = anyhow::anyhow!("day: HTTP 404");
		Err(failed_pass(true, Some(Ended::Asked), error))
	};
	let live = || Err(anyhow::anyhow!("live messages are not merged"));
	let error = with_live(manual(), live()).unwrap_err();
	assert!(!error.is::<ManualPass>());
	assert_eq!(error.to_string(), "live messages are not merged");
	assert!(with_live(manual(), Ok(())).unwrap_err().is::<ManualPass>());
	assert!(with_live(Ok(()), live()).is_err());
	let scheduled = Err(anyhow::anyhow!("month: HTTP 503"));
	let error = with_live(scheduled, live()).unwrap_err();
	assert_eq!(error.to_string(), "month: HTTP 503");
}
