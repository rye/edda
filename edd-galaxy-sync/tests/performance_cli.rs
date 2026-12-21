//! Exit statuses and output of `performance report`.
#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result};
use edd_test_support::IsolatedPostgres;
use serde_json::Value;
use std::process::Output;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
async fn fail_on_separates_findings_from_missing_measurements() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &database.options().get_port().to_string())
		.append_pair("user", database.options().get_username());
	let empty = tempfile::tempdir()?;
	let report = |arguments: &[&str]| -> Result<Output> {
		Ok(eddington::command("galaxy")
			// The root does not exist: the report needs only the database.
			.arg("--root")
			.arg(empty.path().join("missing"))
			.args(["--database-url", url.as_str(), "performance", "report"])
			.args(arguments)
			.env_remove("PGOPTIONS")
			.output()?)
	};
	let status =
		|arguments: &[&str]| -> Result<Option<i32>> { Ok(report(arguments)?.status.code()) };

	// A database that was never measured can be shown but not judged.
	assert_eq!(status(&[])?, Some(0));
	assert_eq!(status(&["--fail-on", "warning"])?, Some(1));

	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	assert_eq!(status(&["--fail-on", "warning"])?, Some(1));

	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.query_collector_status
				(updated_at, last_window_start, last_window_end, window_seconds, state)
			VALUES (now(), now() - interval '5 minutes', now(), 300, 'collecting');
		INSERT INTO edda_galaxy.query_finding
				(first_seen, last_seen, impact, rule, subject, severity, evidence, explanation, suggestion)
			VALUES (now(), now(), 1, 'dead_tuples', 'public.item', 'warning', '{}', 'Many rows.', 'Vacuum.')",
	)
	.execute(&mut db)
	.await?;
	let text = report(&["--fail-on", "warning"])?;
	assert_eq!(text.status.code(), Some(3));
	let text = String::from_utf8(text.stdout)?;
	assert!(text.contains("[warning] dead_tuples public.item"), "{text}");
	assert_eq!(status(&["--fail-on", "critical"])?, Some(0));
	assert_eq!(
		status(&["--fail-on", "warning", "--rule", "lock_wait"])?,
		Some(0)
	);
	assert_eq!(status(&["--rule", "no_such_rule"])?, Some(2));

	let json = report(&["--format", "json", "--limit", "5"])?;
	assert_eq!(json.status.code(), Some(0));
	let json: Value = serde_json::from_slice(&json.stdout)?;
	assert_eq!(json["findings"][0]["rule"], "dead_tuples");
	assert_eq!(json["collector"]["state"], "collecting");
	drop(db);
	pg.stop().await
}
