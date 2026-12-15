//! The stored findings and top statements, for people and scripts.
//!
//! `report.sql` builds the whole document, so other readers can serve the same
//! one without this code.
use super::rules::{self, Severity, duration, size};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::fmt::{self, Write};

/// Exit status when `--fail-on` finds a match. Errors exit with 1 and invalid
/// arguments with 2.
pub(crate) const FINDINGS_EXIT: u8 = 3;
/// How many window lengths old the last window may be to back an answer. A
/// collector that had to reconnect still passes; one that stopped does not.
const FRESH_WINDOWS: f64 = 6.;

#[derive(clap::Args)]
pub(crate) struct Options {
	#[arg(long, value_enum, default_value_t = Format::Text)]
	format: Format,
	/// Show and judge only this rule.
	#[arg(long, value_parser = clap::builder::PossibleValuesParser::new(rule_names()))]
	rule: Option<String>,
	/// Most findings and statements to list.
	#[arg(long, default_value_t = 20, value_parser = clap::value_parser!(i64).range(1..=500))]
	limit: i64,
	/// Hours of windows behind the statement totals.
	#[arg(long, default_value_t = 24, value_parser = clap::value_parser!(i32).range(1..=336))]
	hours: i32,
	/// Exit with status 3 when an open finding is at least this severe.
	///
	/// Exits with status 1 when no recent window, or no evaluation of a judged
	/// rule, can back the answer.
	#[arg(long, value_enum)]
	fail_on: Option<Severity>,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Format {
	Text,
	Json,
}

fn rule_names() -> Vec<&'static str> {
	[
		rules::STATEMENT_RULES,
		rules::ACTIVITY_RULES,
		rules::CATALOG_RULES,
	]
	.concat()
}

/// `report.sql`, for a reader with its own connection and error handling. It binds
/// hours (`int`), the row limit (`bigint`), a rule (`text`) and a statement id
/// (`bigint`); the last two may be NULL. It needs migration 0060.
pub const SQL: &str = include_str!("report.sql");

/// The report was printed, and it holds findings `--fail-on` asked about.
#[derive(Debug)]
pub(crate) struct FindingsPresent(u64);

impl fmt::Display for FindingsPresent {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"{} open findings at or above the --fail-on severity",
			self.0
		)
	}
}

impl std::error::Error for FindingsPresent {}

/// Prints the report, then judges it.
///
/// # Errors
/// Returns `FindingsPresent` for a `--fail-on` match, or an error if the report
/// cannot be read or judged.
pub(crate) async fn run(db: &mut PgConnection, options: &Options) -> Result<()> {
	let report = read(db, options.hours, options.limit, options.rule.as_deref()).await?;
	match options.format {
		Format::Json => println!("{report}"),
		Format::Text => print!("{}", render(&report)),
	}
	match options.fail_on {
		Some(severity) => judge(&report, severity, options.rule.as_deref()),
		None => Ok(()),
	}
}

pub(super) async fn read(
	db: &mut PgConnection,
	hours: i32,
	limit: i64,
	rule: Option<&str>,
) -> Result<Value> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql(
		"SET /* edda-performance */ TRANSACTION READ ONLY; SET LOCAL statement_timeout = '15s'; SET LOCAL lock_timeout = '2s'",
	)
	.execute(&mut *tx)
	.await?;
	if !super::migrated(&mut tx).await? {
		return Ok(json!({
			"collector": {"state": "migration_missing"}, "hours": hours, "windows": 0,
			"finding_counts": {"critical": 0, "warning": 0, "info": 0},
			"findings": [], "statements": [], "storage": null,
		}));
	}
	let report = sqlx::query_scalar(SQL)
		.bind(hours)
		.bind(limit)
		.bind(rule)
		.bind(None::<i64>)
		.fetch_one(&mut *tx)
		.await
		.map_err(|error| {
			if super::sqlstate(&error).as_deref() == Some("42501") {
				anyhow::anyhow!(
					"this login may not read the query performance tables; grant it USAGE on schema edda_galaxy and SELECT on the edda_galaxy.query_* tables"
				)
			} else {
				error.into()
			}
		})?;
	tx.rollback().await?;
	Ok(report)
}

fn judge(report: &Value, severity: Severity, rule: Option<&str>) -> Result<()> {
	let counts = &report["finding_counts"];
	let count = |name: &str| counts[name].as_u64().context("finding counts missing");
	let mut matching = count("critical")?;
	if severity <= Severity::Warning {
		matching += count("warning")?;
	}
	if severity <= Severity::Info {
		matching += count("info")?;
	}
	if matching > 0 {
		return Err(FindingsPresent(matching).into());
	}
	// No findings means nothing when nothing was measured.
	let state = report["collector"]["state"].as_str().unwrap_or_default();
	ensure!(
		matches!(state, "collecting" | "starting"),
		"cannot judge findings: {}",
		explain_state(state)
	);
	let collector = &report["collector"];
	let window = collector["window_seconds"].as_f64().unwrap_or_default();
	ensure!(
		collector["last_window_age_seconds"]
			.as_f64()
			.is_some_and(|age| age <= window * FRESH_WINDOWS),
		"cannot judge findings: no window ended recently"
	);
	let skipped: Vec<_> = collector["skipped_rules"]
		.as_array()
		.into_iter()
		.flatten()
		.filter_map(Value::as_str)
		.filter(|skipped| rule.is_none_or(|rule| rule == *skipped))
		.collect();
	ensure!(
		skipped.is_empty(),
		"cannot judge findings: the last window did not evaluate {}",
		skipped.join(", ")
	);
	Ok(())
}

fn explain_state(state: &str) -> &'static str {
	match state {
		"migration_missing" => {
			"the query performance tables do not exist; run edda-galaxy-sync migrate (migration 0060)"
		}
		"never_ran" => {
			"the collector has not run; start maintain or run edda-galaxy-sync performance collect"
		}
		"starting" => "the collector has its reference point and is measuring its first window",
		"collecting" => "collecting",
		"extension_missing" => "the pg_stat_statements extension is not installed in this database",
		"extension_outdated" => "the installed pg_stat_statements version is too old",
		"not_preloaded" => "pg_stat_statements is not in shared_preload_libraries",
		"permission_denied" => "the collector's login may not read pg_stat_statements",
		_ => "the collector reported an unknown state",
	}
}

fn render(report: &Value) -> String {
	let mut out = String::new();
	write_report(&mut out, report).expect("writing to a string cannot fail");
	out
}

fn write_report(out: &mut String, report: &Value) -> fmt::Result {
	let collector = &report["collector"];
	let state = collector["state"].as_str().unwrap_or("unknown");
	writeln!(out, "Collector: {state} - {}", explain_state(state))?;
	if let Some(detail) = collector["detail"].as_str() {
		writeln!(out, "  {detail}")?;
	}
	if let Some(age) = collector["last_window_age_seconds"].as_f64() {
		writeln!(
			out,
			"  Last window ended {} ago and left out {} statements.",
			duration(age * 1000.),
			collector["omitted_statements"]
		)?;
	}
	if let Some(error) = collector["last_error"].as_str() {
		writeln!(
			out,
			"  Last error: {error}, recorded {}",
			text(&collector["last_error_at"])
		)?;
	}
	if state == "migration_missing" {
		return Ok(());
	}

	let counts = &report["finding_counts"];
	writeln!(
		out,
		"\nOpen findings: {} critical, {} warning, {} info",
		counts["critical"], counts["warning"], counts["info"]
	)?;
	for finding in report["findings"].as_array().into_iter().flatten() {
		writeln!(
			out,
			"\n[{}] {} {}\n  {}\n  Next: {}\n  Since {}",
			text(&finding["severity"]),
			text(&finding["rule"]),
			text(&finding["subject"]),
			text(&finding["explanation"]),
			text(&finding["suggestion"]),
			text(&finding["first_seen"]),
		)?;
		if let Some(statement) = finding["statement"].as_str() {
			writeln!(out, "  {}", shortened(statement))?;
		}
	}

	if report["storage"]["stalled_samples"]
		.as_f64()
		.unwrap_or_default()
		> 0.
	{
		writeln!(
			out,
			"\nStorage: unrelated sessions waited together in {} of {} samples, {} in a row at most.",
			report["storage"]["stalled_samples"],
			report["storage"]["samples"],
			report["storage"]["longest_stall_samples"],
		)?;
	}
	writeln!(
		out,
		"\nTop statements of the last {} hours ({} windows)",
		report["hours"], report["windows"]
	)?;
	for statement in report["statements"].as_array().into_iter().flatten() {
		write_statement(out, statement)?;
	}
	Ok(())
}

fn write_statement(out: &mut String, statement: &Value) -> fmt::Result {
	let ms = |name: &str| {
		statement[name]
			.as_f64()
			.map_or_else(|| "unknown".to_owned(), duration)
	};
	write!(
		out,
		"\n{}  {} total, {} calls, {} mean, {} max",
		text(&statement["query_id"]),
		ms("total_ms"),
		statement["calls"],
		ms("mean_ms"),
		ms("max_ms"),
	)?;
	if let Some(share) = statement["share"].as_f64() {
		write!(out, ", {:.0}% of recorded time", share * 100.)?;
	} else {
		write!(out, ", inside another statement")?;
	}
	writeln!(out)?;
	let components: Vec<_> = statement["components"]
		.as_array()
		.into_iter()
		.flatten()
		.map(text)
		.collect();
	let origin = if components.is_empty() {
		"not seen in a session sample".to_owned()
	} else if statement["ad_hoc"] == json!(true) {
		format!("ad hoc: {}", components.join(", "))
	} else {
		components.join(", ")
	};
	write!(
		out,
		"  {origin}; {} reading storage, {} of temporary files",
		ms("read_ms"),
		size(statement["temp_written_bytes"].as_f64().unwrap_or_default()),
	)?;
	if statement["collector"] == json!(true) {
		write!(out, "; the collector's own")?;
	}
	if let Some(longest) = statement["longest_running_ms"].as_f64() {
		write!(out, "; seen running for {}", duration(longest))?;
	}
	writeln!(out, "\n  {}", shortened(text(&statement["text"])))?;
	if statement["plan"].is_object() {
		writeln!(out, "  Estimated generic plan, not a measurement:")?;
		write_plan(out, &statement["plan"], 2)?;
	} else if let Some(note) = statement["plan_note"].as_str() {
		writeln!(out, "  {note}")?;
	}
	Ok(())
}

fn write_plan(out: &mut String, plan: &Value, depth: usize) -> fmt::Result {
	write!(out, "{}{}", "  ".repeat(depth), text(&plan["node"]))?;
	if let Some(index) = plan["index"].as_str() {
		write!(out, " using {index}")?;
	}
	if let Some(relation) = plan["relation"].as_str() {
		write!(out, " on {relation}")?;
	}
	writeln!(out, " (about {} rows)", plan["rows"])?;
	for child in plan["plans"].as_array().into_iter().flatten() {
		write_plan(out, child, depth + 1)?;
	}
	Ok(())
}

fn shortened(statement: &str) -> String {
	let mut summary: String = statement.chars().take(200).collect();
	if summary.len() < statement.len() {
		summary.push_str("...");
	}
	summary
}

fn text(value: &Value) -> &str {
	value.as_str().unwrap_or("unknown")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_shared_query_contract_names_every_rule() {
		let contract =
			edda_domain::query::PerformanceRule::ALL.map(edda_domain::query::PerformanceRule::name);
		let mut rules = rule_names();
		rules.sort_unstable();
		let mut named = contract.to_vec();
		named.sort_unstable();
		assert_eq!(named, rules);
	}

	fn report(state: &str, critical: u64, warning: u64, info: u64, windows: u64) -> Value {
		let age = (windows > 0).then_some(60);
		json!({
			"collector": {"state": state, "window_seconds": 300, "last_window_age_seconds": age},
			"hours": 24, "windows": windows,
			"finding_counts": {"critical": critical, "warning": warning, "info": info},
			"findings": [], "statements": [],
		})
	}

	#[test]
	fn fail_on_counts_findings_at_or_above_the_severity() {
		let matched = |report: &Value, severity| {
			judge(report, severity, None)
				.err()
				.and_then(|error| error.downcast::<FindingsPresent>().ok())
				.map(|found| found.0)
		};
		let mixed = report("collecting", 1, 2, 4, 1);
		assert_eq!(matched(&mixed, Severity::Critical), Some(1));
		assert_eq!(matched(&mixed, Severity::Warning), Some(3));
		assert_eq!(matched(&mixed, Severity::Info), Some(7));
		let ad_hoc = report("collecting", 0, 0, 4, 1);
		assert!(judge(&ad_hoc, Severity::Warning, None).is_ok());
	}

	#[test]
	fn fail_on_refuses_to_pass_without_measurements() {
		for (state, windows) in [
			("migration_missing", 0),
			("never_ran", 0),
			("extension_missing", 3),
			("collecting", 0),
		] {
			let error =
				judge(&report(state, 0, 0, 0, windows), Severity::Warning, None).unwrap_err();
			assert!(!error.is::<FindingsPresent>());
			assert!(error.to_string().starts_with("cannot judge findings"));
		}
		// Windows of the last day prove nothing once the collector has stopped.
		let mut stopped = report("collecting", 0, 0, 0, 200);
		stopped["collector"]["last_window_age_seconds"] = json!(1_800);
		assert!(judge(&stopped, Severity::Warning, None).is_ok());
		stopped["collector"]["last_window_age_seconds"] = json!(1_801);
		assert!(judge(&stopped, Severity::Warning, None).is_err());
		// Neither does a rule the server refused to evaluate.
		let mut partial = report("collecting", 0, 0, 0, 1);
		partial["collector"]["skipped_rules"] = json!(["regression"]);
		for (rule, judged) in [
			(None, false),
			(Some("regression"), false),
			(Some("lock_wait"), true),
		] {
			assert_eq!(
				judge(&partial, Severity::Info, rule).is_ok(),
				judged,
				"{rule:?}"
			);
		}
	}

	#[test]
	fn text_explains_a_missing_migration_and_labels_estimates() {
		let missing = render(&report("migration_missing", 0, 0, 0, 0));
		assert!(missing.contains("run edda-galaxy-sync migrate (migration 0060)"));
		assert!(!missing.contains("Open findings"));
		let mut full = report("collecting", 0, 1, 0, 1);
		full["findings"] = json!([{
			"severity": "warning", "rule": "slow_statement", "subject": "-5", "first_seen": "t",
			"explanation": "It is slow.", "suggestion": "Fix it.",
		}]);
		full["statements"] = json!([{
			"query_id": "-5", "calls": 2, "total_ms": 3000, "mean_ms": 1500, "max_ms": null,
			"share": 0.5, "components": ["psql"], "ad_hoc": true, "read_ms": 1,
			"temp_written_bytes": 0, "collector": false, "text": "SELECT ?", "longest_running_ms": null,
			"plan": {"node": "Index Scan", "index": "i", "relation": "s.t", "rows": 4},
		}]);
		let text = render(&full);
		for expected in [
			"[warning] slow_statement -5",
			"Next: Fix it.",
			"3.0 s total, 2 calls, 1.5 s mean, unknown max, 50% of recorded time",
			"ad hoc: psql",
			"Estimated generic plan, not a measurement:",
			"Index Scan using i on s.t (about 4 rows)",
		] {
			assert!(text.contains(expected), "{expected} missing from\n{text}");
		}
	}
}
