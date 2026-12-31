//! Thinning the progress records of finished and replaced imports; those of others stay.

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result, ensure};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::Value;
use sqlx::PgConnection;
use std::{collections::BTreeMap, process::Stdio, time::Duration};
use tokio::process::Command;

async fn prune(url: &str, args: &[&str]) -> Result<Value> {
	let root = tempfile::tempdir()?;
	let output = tokio::time::timeout(
		Duration::from_secs(30),
		Command::from(eddington::command("galaxy"))
			.arg("--root")
			.arg(root.path())
			.args(["--database-url", url, "import-progress", "prune"])
			.args(args)
			.env_remove("PGOPTIONS")
			.kill_on_drop(true)
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.output(),
	)
	.await??;
	ensure!(
		output.status.success(),
		"prune failed: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(serde_json::from_slice(&output.stdout)?)
}

/// Sample count, first and last observation per source.
async fn samples(db: &mut PgConnection) -> Result<BTreeMap<String, (i64, String, String)>> {
	let rows: Vec<(String, i64, String, String)> = sqlx::query_as(
		"SELECT source, count(*), min(observed_at)::text, max(observed_at)::text
		FROM edda_galaxy.import_progress GROUP BY source",
	)
	.fetch_all(db)
	.await?;
	Ok(rows
		.into_iter()
		.map(|(source, count, first, last)| (source, (count, first, last)))
		.collect())
}

fn classification(report: &Value, source: &str) -> Result<String> {
	report["sources"]
		.as_array()
		.context("sources")?
		.iter()
		.find(|entry| entry["source"] == source)
		.and_then(|entry| entry["classification"].as_str())
		.map(str::to_owned)
		.context("classified source")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "isolated PostgreSQL import progress prune fixture"]
async fn import_progress_prune_thins_finished_sources_idempotently() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let options = database.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	let url = url.as_str();

	// Four sources of 600 one-minute samples, one per classification. The
	// superseded month is listed by maintenance; the rolling day is covered.
	sqlx::raw_sql(
		"
		INSERT INTO edda_galaxy.import_progress
			(root, scope_hash, source, observed_at, ordinal, selected, outside, deferred, complete)
		SELECT 'root', 'scope', source, finish - (600 - n) * interval '1 minute',
			n * 10, n, 0, 0, done AND n = 600
		FROM (VALUES
			('complete-month', now() - interval '3 days', true),
			('abandoned-month', now() - interval '2 days', false),
			('covered-day', now() - interval '2 days', false),
			('running-full', now() - interval '1 minute', false),
			('stopped-full', now() - interval '4 days', false)
		) AS fixture(source, finish, done)
		CROSS JOIN generate_series(1, 600) AS n;
		INSERT INTO edda_galaxy.maintenance_status (phase, chain_state)
		VALUES ('idle', jsonb_build_object(
			'scope_hash', 'scope',
			'chain', jsonb_build_object('covered_until', now() - interval '1 day'),
			'generations', jsonb_build_array(
				jsonb_build_object('artifact', 'covered-day', 'kind', 'day', 'complete', false,
					'nominal_cutoff', now() - interval '3 days'),
				jsonb_build_object('artifact', 'stopped-full', 'kind', 'full', 'complete', false,
					'nominal_cutoff', now() - interval '5 days')),
			'superseded_bootstraps', jsonb_build_array('abandoned-month')));
		",
	)
	.execute(&mut db)
	.await?;
	let before = samples(&mut db).await?;

	let dry = prune(url, &["--samples", "10"]).await?;
	assert_eq!(dry["applied"], false);
	assert_eq!(samples(&mut db).await?, before, "a dry run changes nothing");
	for (source, expected) in [
		("complete-month", "complete"),
		("abandoned-month", "superseded"),
		("covered-day", "superseded"),
		("running-full", "active"),
		("stopped-full", "stopped"),
	] {
		assert_eq!(classification(&dry, source)?, expected, "{source}");
	}
	let eligible = dry["eligible"].as_i64().context("eligible")?;
	assert!(eligible > 3 * 570, "{dry}");

	// A bounded run deletes at most its limit; the next finishes the work.
	let bounded = prune(url, &["--samples", "10", "--limit", "100", "--apply"]).await?;
	assert_eq!(bounded["deleted"], 100);
	let finished = prune(url, &["--samples", "10", "--apply"]).await?;
	assert_eq!(
		finished["deleted"].as_i64(),
		Some(eligible - 100),
		"{finished}"
	);
	let after = samples(&mut db).await?;
	for source in ["complete-month", "abandoned-month", "covered-day"] {
		let (count, first, last) = &after[source];
		assert!((2..=12).contains(count), "{source} kept {count}");
		assert_eq!((first, last), (&before[source].1, &before[source].2));
	}
	for source in ["running-full", "stopped-full"] {
		assert_eq!(after[source], before[source], "{source} is untouched");
	}

	let again = prune(url, &["--samples", "10", "--apply"]).await?;
	assert_eq!(again["deleted"], 0);
	assert_eq!(samples(&mut db).await?, after, "a second run is a no-op");
	let dry_again = prune(url, &["--samples", "10"]).await?;
	assert_eq!(dry_again["eligible"], 0);

	append_during_prune(&database, &mut db, url, after["complete-month"].0).await
}

/// A reporter appending a sample holds the source's advisory lock. Prune
/// classifies without the uncommitted sample, waits for the lock, then skips
/// the source instead of thinning it against stale bounds.
async fn append_during_prune(
	database: &IsolatedDatabase,
	db: &mut PgConnection,
	url: &str,
	retained: i64,
) -> Result<()> {
	let mut writer = database.connect().await?;
	let mut appending = sqlx::Connection::begin(&mut writer).await?;
	sqlx::raw_sql(
		"
		SELECT pg_advisory_xact_lock(hashtextextended(
			jsonb_build_array('root'::text, 'scope'::text, 'complete-month'::text)::text, 42));
		INSERT INTO edda_galaxy.import_progress
			(root, scope_hash, source, observed_at, ordinal, selected, outside, deferred, complete)
		VALUES ('root', 'scope', 'complete-month', now(), 7000, 700, 0, 0, true);
		",
	)
	.execute(&mut *appending)
	.await?;
	let pruning = tokio::spawn({
		let url = url.to_owned();
		async move { prune(&url, &["--samples", "10", "--apply"]).await }
	});
	tokio::time::timeout(Duration::from_secs(20), async {
		loop {
			let waiting: i64 = sqlx::query_scalar(
				"SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' \
				AND NOT granted",
			)
			.fetch_one(&mut *db)
			.await?;
			if waiting > 0 {
				return anyhow::Ok(());
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await
	.context("prune never waited for the reporter's lock")??;
	appending.commit().await?;
	let raced = pruning.await??;
	let entry = raced["sources"]
		.as_array()
		.context("sources")?
		.iter()
		.find(|entry| entry["source"] == "complete-month")
		.context("complete-month entry")?;
	assert_eq!(entry["skipped"], "changed", "{raced}");
	assert_eq!(entry["delete"], 0, "{raced}");
	assert_eq!(
		samples(db).await?["complete-month"].0,
		retained + 1,
		"the appended sample and every retained sample survive"
	);
	Ok(())
}
