//! The collector against disposable PostgreSQL clusters. They need a server
//! with the `pg_stat_statements` library, which most packages put in `contrib`.
use super::*;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use rules::{Finding, Severity};

const PRELOADED: &[&str] = &[
	"shared_preload_libraries=pg_stat_statements",
	"compute_query_id=on",
	"track_io_timing=on",
	"track_wal_io_timing=on",
	"pg_stat_statements.track=all",
	"track_activity_query_size=8kB",
];
/// The installation step of docs/QUERY-PERFORMANCE.md.
const INSTALL: &str = "CREATE EXTENSION pg_stat_statements SCHEMA public;
	REVOKE ALL ON pg_stat_statements, pg_stat_statements_info FROM PUBLIC";
const TABLES: [&str; 6] = [
	"query_statement",
	"query_component",
	"query_window",
	"query_window_summary",
	"query_finding",
	"query_collector_status",
];

async fn migrated_database(pg: &IsolatedPostgres) -> Result<(IsolatedDatabase, PgConnection)> {
	let database = pg.create_database().await?;
	let mut admin = database.connect().await?;
	edda_galaxy::migrate(&mut admin).await?;
	Ok((database, admin))
}

async fn open(options: PgConnectOptions) -> Result<Session> {
	Session::open(&options.application_name(APPLICATION_NAME), WINDOW)
		.await?
		.map_err(|blocked| anyhow::anyhow!(blocked.message()))
}

async fn connect_as(database: &IsolatedDatabase, component: &str) -> Result<PgConnection> {
	Ok(PgConnection::connect_with(&database.options().application_name(component)).await?)
}

async fn report(db: &mut PgConnection) -> Result<Value> {
	report::read(db, 24, 500, None).await
}

/// Runs `sql` and takes a session sample once it is seen running.
async fn sampled(session: &mut Session, worker: &mut PgConnection, sql: &str) -> Result<()> {
	let (_, sampled) = tokio::join!(worker.execute(sqlx::AssertSqlSafe(sql)), async {
		tokio::time::sleep(Duration::from_millis(400)).await;
		session
			.activity
			.sample(&mut session.db, &mut session.originals)
			.await
	});
	sampled
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one window proves attribution, privacy, plans and the report together"
)]
async fn a_window_is_attributed_scrubbed_planned_and_reported() -> Result<()> {
	const SLOW: &str = "SELECT count(*), pg_sleep(1.1) FROM public.item
		WHERE world = 'live' AND name = 'planted-one' -- planted-two";
	const CANCELLED: &str = "SELECT pg_sleep(60), 'planted-three', $$planted-four$$ AS cancelled";
	let mut pg = IsolatedPostgres::start_with_settings(PRELOADED).await?;
	let (database, mut admin) = migrated_database(&pg).await?;
	admin.execute(INSTALL).await?;
	admin
		.execute(
			"CREATE TABLE public.item(id int PRIMARY KEY, world text NOT NULL, name text NOT NULL);
			INSERT INTO public.item SELECT n, CASE WHEN n % 100 = 0 THEN 'live' ELSE 'legacy' END, 'name' || n
				FROM generate_series(1, 20000) n;
			CREATE INDEX item_live ON public.item (name) WHERE world = 'live';
			ANALYZE public.item;
			CREATE ROLE report_reader LOGIN;
			GRANT USAGE ON SCHEMA edda_galaxy TO report_reader",
		)
		.await?;
	for table in TABLES {
		admin
			.execute(sqlx::AssertSqlSafe(format!(
				"GRANT SELECT ON edda_galaxy.{table} TO report_reader"
			)))
			.await?;
	}

	let mut session = open(database.options()).await?;
	assert_eq!(session.round(None).await?, Value::Null);
	assert_eq!(report(&mut admin).await?["collector"]["state"], "starting");
	let mut worker = connect_as(&database, "edda-fixture-worker").await?;
	for _ in 0..3 {
		sampled(&mut session, &mut worker, SLOW).await?;
	}
	// No other session can plan this one, and the failure must stay out of the log.
	worker
		.execute("CREATE TEMPORARY TABLE work(name text)")
		.await?;
	sampled(
		&mut session,
		&mut worker,
		"SELECT pg_sleep(0.8) AS unplannable, (SELECT count(*) FROM pg_temp.work WHERE name = 'planted-six')",
	)
	.await?;
	worker.execute("SET statement_timeout = '900ms'").await?;
	sampled(&mut session, &mut worker, CANCELLED).await?;
	let mut shell = connect_as(&database, "psql").await?;
	sampled(
		&mut session,
		&mut shell,
		"SELECT 'planted-five', pg_sleep(0.8) AS shell",
	)
	.await?;
	// The rule needs five seconds, which the fixture does not spend.
	let originals = &session.originals;
	let (_, cancelled) = session
		.activity
		.queries
		.iter_mut()
		.find(|(id, _)| {
			originals
				.get(**id)
				.is_some_and(|original| original.text == CANCELLED)
		})
		.context("cancelled statement not sampled")?;
	assert_eq!(cancelled.running_samples, 1);
	assert!(cancelled.longest_running_ms >= 300.);
	cancelled.longest_running_ms = 40_000.;
	cancelled.executing_ms = 40_000.;
	let summary = session.round(None).await?;
	assert_eq!(summary["collected"], true, "{summary}");
	assert_eq!(summary["state"], "collecting");

	// The report needs the Edda tables only.
	let mut reader =
		PgConnection::connect_with(&database.options().username("report_reader")).await?;
	let report = report(&mut reader).await?;
	let statement = |text: &str| {
		report["statements"]
			.as_array()
			.into_iter()
			.flatten()
			.find(|statement| {
				let own = statement["collector"] == json!(false);
				own && statement["text"]
					.as_str()
					.is_some_and(|known| known.contains(text))
			})
			.with_context(|| format!("no statement with {text:?} in {report:#}"))
	};
	let slow = statement("public.item WHERE")?;
	assert_eq!(slow["calls"], 3);
	assert_eq!(slow["components"], json!(["edda-fixture-worker"]));
	assert_eq!(slow["ad_hoc"], false);
	assert!(slow["max_ms"].as_f64().unwrap() >= 1_100.);
	let plan = slow["plan"].to_string();
	assert!(plan.contains("item_live"), "{slow:#}");
	assert!(!plan.contains("Seq Scan"), "{plan}");

	let unplannable = statement("AS unplannable")?;
	assert_eq!(
		unplannable["plan_note"],
		"No plan: the server could not plan the statement (SQLSTATE 42P01)."
	);
	// The worker's own cancelled statement shows that failures are logged.
	let log = std::fs::read_to_string(pg.root().join("postgres.log"))?;
	assert!(log.contains("planted-three"));
	assert!(!log.contains("planted-six"), "{log}");

	let cancelled = statement("AS cancelled")?;
	assert_eq!(cancelled["calls"], 0);
	assert_eq!(cancelled["mean_ms"], Value::Null);
	let shell = statement("AS shell")?;
	assert_eq!(shell["components"], json!(["psql"]));
	assert_eq!(shell["ad_hoc"], true);
	assert_eq!(shell["plan"], Value::Null);

	let finding = |rule: &str, id: &Value| {
		report["findings"]
			.as_array()
			.into_iter()
			.flatten()
			.find(|finding| {
				finding["rule"] == rule
					&& finding["subject"]
						.as_str()
						.is_some_and(|subject| subject.contains(id.as_str().unwrap()))
			})
			.with_context(|| format!("no {rule} for {id} in {report:#}"))
	};
	assert_eq!(
		finding("slow_statement", &slow["query_id"])?["severity"],
		"warning"
	);
	let incomplete = finding("incomplete_statement", &cancelled["query_id"])?;
	assert_eq!(incomplete["statement"], cancelled["text"]);
	assert_eq!(report["windows"], 1);
	assert_eq!(report["storage"]["samples"], 6);

	// No literal a session sent may reach a table, in text, plans or evidence.
	for table in TABLES {
		let leaked: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT count(*) FROM edda_galaxy.{table} t WHERE t::text LIKE '%planted%'"
		)))
		.fetch_one(&mut admin)
		.await?;
		assert_eq!(leaked, 0, "{table}");
	}

	// The collector's statements are recorded as its own and never reported.
	session.round(None).await?;
	let own: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy.query_statement s JOIN edda_galaxy.query_window USING (query_id)
		WHERE s.collector",
	)
	.fetch_one(&mut admin)
	.await?;
	assert!(own > 0);
	let unmarked: Vec<String> = sqlx::query_scalar(
		"SELECT text FROM edda_galaxy.query_statement JOIN edda_galaxy.query_component USING (query_id)
		WHERE component = 'edda-performance' AND NOT collector",
	)
	.fetch_all(&mut admin)
	.await?;
	assert_eq!(unmarked, [] as [String; 0]);
	let judged: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy.query_finding f JOIN edda_galaxy.query_statement s
			ON f.subject LIKE '%' || s.query_id || '%' WHERE s.collector",
	)
	.fetch_one(&mut admin)
	.await?;
	assert_eq!(judged, 0);
	pg.stop().await
}

/// Autovacuum cannot reach a temporary table, so nobody can act on a finding.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
async fn temporary_tables_are_left_out() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (database, mut admin) = migrated_database(&pg).await?;
	admin
		.execute(
			"CREATE TABLE public.kept(n int) WITH (autovacuum_enabled = off);
			CREATE TEMPORARY TABLE stage(n int);
			CREATE INDEX kept_n ON public.kept (n);
			CREATE INDEX stage_n ON stage (n);
			INSERT INTO public.kept SELECT generate_series(1, 60000);
			INSERT INTO stage SELECT generate_series(1, 60000);
			SELECT pg_stat_force_next_flush()",
		)
		.await?;
	let mut session = open(database.options()).await?;
	// The first round only sets the reference point.
	session.round(None).await?;
	session.round(None).await?;
	let found = report(&mut admin).await?;
	let stale: Vec<_> = found["findings"]
		.as_array()
		.into_iter()
		.flatten()
		.filter(|finding| finding["rule"] == "stale_statistics")
		.map(|finding| finding["subject"].as_str().unwrap_or_default())
		.collect();
	assert_eq!(stale, ["public.kept"]);
	let unused: Vec<_> = unused_indexes(&mut admin, 0)
		.await?
		.into_iter()
		.map(|index| index.name)
		.filter(|name| !name.starts_with("edda_galaxy."))
		.collect();
	assert_eq!(unused, ["public.kept_n"]);
	session.db.close().await?;
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
async fn collection_degrades_without_the_library() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut admin = database.connect().await?;
	assert_eq!(
		Session::open(&database.options(), WINDOW).await?.err(),
		Some(Blocked::Migration)
	);
	assert_eq!(
		report(&mut admin).await?["collector"]["state"],
		"migration_missing"
	);
	edda_galaxy::migrate(&mut admin).await?;
	assert_eq!(report(&mut admin).await?["collector"]["state"], "never_ran");

	let mut session = open(database.options()).await?;
	// One collector per database.
	assert_eq!(
		Session::open(&database.options(), WINDOW).await?.err(),
		Some(Blocked::Busy)
	);
	// Tables are still checked: the second index only repeats the first.
	admin
		.execute(
			"CREATE TABLE public.item(a int, b int, c int);
			INSERT INTO public.item SELECT n, n, n FROM generate_series(1, 100000) n;
			CREATE INDEX item_wide ON public.item (a, b);
			CREATE INDEX item_narrow ON public.item (a);
			CREATE INDEX item_partial ON public.item (a) WHERE b > 50000;
			CREATE INDEX item_descending ON public.item (a DESC);
			CREATE UNIQUE INDEX item_unique ON public.item (a);
			CREATE INDEX item_sum ON public.item ((a + b));
			CREATE INDEX item_sum_wide ON public.item ((a + b), c);
			CREATE INDEX item_coarse ON public.item USING brin (a, b) WITH (pages_per_range = 128);
			CREATE INDEX item_fine ON public.item USING brin (a) WITH (pages_per_range = 1);
			CREATE INDEX item_product_wide ON public.item ((a * 2), c);
			CREATE TABLE public.part(a int, b int) PARTITION BY RANGE (a);
			CREATE TABLE public.part_one PARTITION OF public.part FOR VALUES FROM (0) TO (200000);
			INSERT INTO public.part SELECT n, n FROM generate_series(1, 100000) n;
			CREATE INDEX part_narrow ON public.part (a);
			CREATE INDEX part_wide ON public.part (a, b);
			ANALYZE public.item, public.part",
		)
		.await?;
	session.round(None).await?;
	// A table lock is what the collector is there to report, so none of its own
	// queries may wait for one.
	let mut blocker = database.connect().await?;
	blocker
		.execute("BEGIN; LOCK TABLE public.item IN ACCESS EXCLUSIVE MODE")
		.await?;
	let summary = session.round(None).await?;
	let detail = summary["detail"].as_str().unwrap_or_default();
	assert!(!detail.contains("Not evaluated"), "{summary}");
	blocker.close().await?;
	let found = report(&mut admin).await?;
	assert_eq!(found["collector"]["state"], "extension_missing");
	let mut redundant: Vec<_> = found["findings"]
		.as_array()
		.into_iter()
		.flatten()
		.filter(|finding| finding["rule"] == "redundant_index")
		.map(|finding| finding["subject"].as_str().unwrap_or_default())
		.filter(|name| name.starts_with("public."))
		.collect();
	redundant.sort_unstable();
	assert_eq!(redundant, ["public.item_narrow", "public.item_sum"]);
	// Below the size the rule reports, a finer block range is still not covered.
	let any_size = redundant_indexes(&mut admin, 0).await?;
	assert!(
		any_size
			.iter()
			.any(|index| index.name == "public.item_narrow")
	);
	assert!(!any_size.iter().any(|index| index.name.contains("fine")));
	let unused: Vec<_> = unused_indexes(&mut admin, 1024 * 1024)
		.await?
		.into_iter()
		.map(|index| index.name)
		.filter(|name| name.starts_with("public."))
		.collect();
	assert_eq!(unused.len(), 7, "{unused:?}");
	assert!(!unused.iter().any(|name| name.contains("part_one")));
	assert!(!unused.contains(&"public.item_unique".to_owned()));

	admin.execute(INSTALL).await?;
	let summary = session.round(Some("a previous failure")).await?;
	assert_eq!(summary["state"], "not_preloaded");
	let found = report(&mut admin).await?;
	assert_eq!(found["collector"]["last_error"], "a previous failure");
	assert!(
		found["collector"]["detail"]
			.as_str()
			.unwrap()
			.contains("shared_preload_libraries")
	);
	session.db.close().await?;

	// The documented rollback leaves a history that migrates again.
	let guide = include_str!("../../../docs/QUERY-PERFORMANCE.md");
	let rollback = guide
		.rsplit_once("```sql")
		.and_then(|(_, sql)| sql.split_once("```"))
		.context("rollback statements")?
		.0;
	admin.execute(rollback).await?;
	assert!(!migrated(&mut admin).await?);
	edda_galaxy::migrate(&mut admin).await?;
	assert!(migrated(&mut admin).await?);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
#[expect(
	clippy::too_many_lines,
	reason = "each step widens the grants of one login"
)]
async fn an_ordinary_login_collects_what_it_is_granted() -> Result<()> {
	let mut pg = IsolatedPostgres::start_with_settings(PRELOADED).await?;
	let (database, mut admin) = migrated_database(&pg).await?;
	admin.execute(INSTALL).await?;
	admin
		.execute(
			"CREATE ROLE collector LOGIN; CREATE ROLE stranger LOGIN; CREATE ROLE writer LOGIN;
			GRANT USAGE ON SCHEMA edda_galaxy TO collector",
		)
		.await?;
	for table in TABLES {
		admin
			.execute(sqlx::AssertSqlSafe(format!(
				"GRANT SELECT, INSERT, UPDATE, DELETE ON edda_galaxy.{table} TO collector"
			)))
			.await?;
	}
	let mut stranger = PgConnection::connect_with(&database.options().username("stranger")).await?;
	let refused = report(&mut stranger).await.unwrap_err().to_string();
	assert!(refused.contains("grant it USAGE"), "{refused}");

	// Statistics about other logins need a role membership. Without it, the
	// collector says so instead of failing.
	// Long enough to rank among the statements a window keeps. The server tells
	// statements apart by their columns, not by the names of those.
	admin
		.execute("SELECT pg_sleep(0.5) AS before_the_grant, true, true")
		.await?;
	let mut session = open(database.options().username("collector")).await?;
	session.round(None).await?;
	let limited = session.round(None).await?;
	assert_eq!(limited["state"], "collecting", "{limited}");
	let detail = limited["detail"].as_str().unwrap();
	assert!(detail.contains("pg_read_all_stats"), "{detail}");
	assert!(detail.contains("pg_stat_statements_reset"), "{detail}");

	admin
		.execute(
			"GRANT pg_read_all_stats TO collector;
			GRANT EXECUTE ON FUNCTION pg_stat_statements_reset(oid, oid, bigint, boolean) TO collector;
			-- Reaching the role is not enough: its functions would run as the collector.
			GRANT writer TO collector WITH SET TRUE, INHERIT FALSE",
		)
		.await?;
	// A running collector now sees the other logins' history, which is not new.
	let full = session.round(None).await?;
	assert_eq!(full["state"], "collecting", "{full}");
	let history: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy.query_window JOIN edda_galaxy.query_statement USING (query_id)
		WHERE text LIKE '%before_the_grant%'",
	)
	.fetch_one(&mut admin)
	.await?;
	assert_eq!(history, 0);
	let mut writer = PgConnection::connect_with(
		&database
			.options()
			.username("writer")
			.application_name("edda-fixture-writer"),
	)
	.await?;
	sampled(
		&mut session,
		&mut writer,
		"SELECT pg_sleep(0.9) AS by_writer",
	)
	.await?;
	let mut own = PgConnection::connect_with(
		&database
			.options()
			.username("collector")
			.application_name("edda-fixture-own"),
	)
	.await?;
	sampled(
		&mut session,
		&mut own,
		"SELECT pg_sleep(0.9), 1 AS by_login_that_logs",
	)
	.await?;
	let full = session.round(None).await?;
	assert_eq!(full["state"], "collecting");
	assert_eq!(full["detail"], Value::Null, "{full}");
	let (components, note, longest): (Vec<String>, Option<String>, Option<f64>) = sqlx::query_as(
		"SELECT array_agg(component), max(plan_note), max(max_ms)
		FROM edda_galaxy.query_statement JOIN edda_galaxy.query_component USING (query_id)
			JOIN edda_galaxy.query_window USING (query_id)
		WHERE text LIKE '%by_writer%'",
	)
	.fetch_one(&mut admin)
	.await?;
	assert_eq!(components, ["edda-fixture-writer"]);
	assert!(note.is_some_and(|note| note.contains("another login")));
	assert!(longest.is_some_and(|ms| ms >= 900.));
	let outcome = async |db: &mut PgConnection, text: &str| -> Result<(bool, Option<String>)> {
		Ok(sqlx::query_as(
			"SELECT plan IS NOT NULL, plan_note FROM edda_galaxy.query_statement WHERE text LIKE $1",
		)
		.bind(format!("%{text}%"))
		.fetch_one(db)
		.await?)
	};
	let (planned, note) = outcome(&mut admin, "by_login_that_logs").await?;
	assert!(!planned && note.is_some_and(|note| note.contains("log_min_messages")));

	// The server can refuse a catalog query or a cleanup without costing the window.
	admin
		.execute(
			"GRANT SET ON PARAMETER log_min_messages, log_min_error_statement TO collector;
			REVOKE SELECT ON pg_catalog.pg_index FROM PUBLIC;
			REVOKE DELETE ON edda_galaxy.query_window_summary FROM collector;
			INSERT INTO edda_galaxy.query_finding (first_seen, last_seen, resolved_at, impact, rule, subject,
				severity, evidence, explanation, suggestion)
			VALUES (now() - interval '50 days', now() - interval '50 days', now() - interval '40 days',
				0, 'temp_spill', 'expired', 'info', '{}', 'x', 'x')",
		)
		.await?;
	// The collector's own login now runs what only another one had run.
	sampled(&mut session, &mut own, "SELECT pg_sleep(0.9) AS by_writer").await?;
	sampled(
		&mut session,
		&mut own,
		"SELECT pg_sleep(0.9), 1, 2 AS by_quiet_login",
	)
	.await?;
	let limited = session.round(None).await?;
	assert_eq!(limited["state"], "collecting");
	assert_eq!(
		limited["detail"],
		"Not evaluated: redundant_index, unused_index (permission denied (SQLSTATE 42501))."
	);
	assert_eq!(
		limited["cleanup_error"],
		"cleanup: permission denied (SQLSTATE 42501)"
	);
	let expired: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy.query_finding WHERE subject = 'expired'",
	)
	.fetch_one(&mut admin)
	.await?;
	assert_eq!(expired, 0, "one refused delete stopped the others");
	assert_eq!(outcome(&mut admin, "by_quiet_login").await?, (true, None));
	assert_eq!(outcome(&mut admin, "by_writer").await?, (true, None));
	let found = report(&mut admin).await?;
	assert_eq!(
		found["collector"]["skipped_rules"],
		json!(["redundant_index", "unused_index"])
	);
	assert_eq!(
		found["collector"]["last_error"],
		"cleanup: permission denied (SQLSTATE 42501)"
	);
	admin
		.execute(
			"GRANT SELECT ON pg_catalog.pg_index TO PUBLIC;
			GRANT DELETE ON edda_galaxy.query_window_summary TO collector",
		)
		.await?;
	session.db.close().await?;

	// Without the function itself there is nothing to read.
	admin
		.execute("REVOKE EXECUTE ON FUNCTION pg_stat_statements(boolean) FROM PUBLIC")
		.await?;
	let mut session = open(database.options().username("collector")).await?;
	session.round(None).await?;
	let denied = session.round(None).await?;
	assert_eq!(denied["state"], "permission_denied");
	pg.stop().await
}

fn finding(subject: &str, severity: Severity) -> Finding {
	Finding {
		rule: "dead_tuples",
		subject: subject.into(),
		severity,
		impact: 1.,
		evidence: json!({}),
		explanation: "fixture".into(),
		suggestion: "fixture".into(),
	}
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
async fn findings_resolve_and_reopen_and_old_rows_expire() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (_database, mut db) = migrated_database(&pg).await?;
	let start = DateTime::from_timestamp(1_750_000_000, 0).context("fixture time")?;
	let at = |window: i32| start + WINDOW * u32::try_from(window).unwrap();
	let holds = [finding("public.item", Severity::Warning)];
	let state = async |db: &mut PgConnection| -> Result<(bool, i32, DateTime<Utc>)> {
		Ok(sqlx::query_as(
			"SELECT resolved_at IS NULL, occurrences, first_seen FROM edda_galaxy.query_finding",
		)
		.fetch_one(db)
		.await?)
	};
	store::findings(&mut db, at(0), &holds, &["dead_tuples"]).await?;
	let quiet = i32::from(store::RESOLVE_AFTER);
	for window in 1..quiet {
		store::findings(&mut db, at(window), &[], &["dead_tuples"]).await?;
	}
	assert_eq!(state(&mut db).await?, (true, 1, at(0)));
	// A rule that could not be evaluated says nothing about its findings.
	store::findings(&mut db, at(quiet), &[], &["temp_spill"]).await?;
	assert_eq!(state(&mut db).await?, (true, 1, at(0)));
	store::findings(&mut db, at(quiet + 1), &[], &["dead_tuples"]).await?;
	assert_eq!(state(&mut db).await?, (false, 1, at(0)));
	store::findings(&mut db, at(quiet + 2), &holds, &["dead_tuples"]).await?;
	assert_eq!(state(&mut db).await?, (true, 2, at(quiet + 2)));

	db.execute(
		"INSERT INTO edda_galaxy.query_statement (query_id, first_seen, last_seen, text)
			SELECT n, now() - n * interval '1 minute' - interval '1 hour', now() - n * interval '1 minute', 'x'
			FROM generate_series(1, 5100) n;
		INSERT INTO edda_galaxy.query_statement (query_id, first_seen, last_seen, text)
			VALUES (-1, now() - interval '40 days', now() - interval '15 days', 'x');
		INSERT INTO edda_galaxy.query_component VALUES (-1, 1, now(), now(), 'edda-a');
		INSERT INTO edda_galaxy.query_window (window_start, window_end, query_id, toplevel, calls, total_ms,
				rows, shared_hit_blocks, shared_read_blocks, read_ms, temp_read_blocks, temp_written_blocks,
				wal_bytes, running_samples, lock_wait_samples)
			SELECT moment - interval '5 minutes', moment, id, true, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0
			-- The second is within the retention period but older than the newest 4,032 windows.
			FROM (VALUES (-1, now() - interval '15 days'), (1, now() - interval '13 days'),
				(1, now() - interval '1 day')) v(id, moment);
		INSERT INTO edda_galaxy.query_window_summary
				(window_start, window_end, statement_ms, samples, stalled_samples, longest_stall_samples)
			SELECT now() - n * interval '1 minute' - interval '5 minutes', now() - n * interval '1 minute', 0, 0, 0, 0
			FROM generate_series(1, 4100) n;
		INSERT INTO edda_galaxy.query_finding (first_seen, last_seen, resolved_at, impact, rule, subject,
				severity, evidence, explanation, suggestion)
			SELECT now() - interval '50 days', now() - interval '50 days', now() - days * interval '1 day',
				0, 'temp_spill', days::text, 'info', '{}', 'x', 'x'
			FROM (VALUES (29), (31)) v(days);",
	)
	.await?;
	let now = Utc::now();
	store::retain(&mut db, now, true).await?;
	let counts: (i64, i64, i64, i64, i64) = sqlx::query_as(
		"SELECT (SELECT count(*) FROM edda_galaxy.query_statement),
			(SELECT count(*) FROM edda_galaxy.query_statement WHERE query_id = -1),
			(SELECT count(*) FROM edda_galaxy.query_window),
			(SELECT count(*) FROM edda_galaxy.query_window_summary),
			(SELECT count(*) FROM edda_galaxy.query_finding WHERE rule = 'temp_spill')",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(counts, (5_000, 0, 1, 14 * 288, 1));
	drop(db);
	pg.stop().await
}

/// Nothing the collector meets may reach its host.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL query performance proof"]
async fn a_failing_collector_stays_inside_its_task() -> Result<()> {
	Collector::spawn(None).stop().await;
	Collector::spawn(Some("not a url")).stop().await;

	let mut pg = IsolatedPostgres::start_with_settings(PRELOADED).await?;
	let (database, mut admin) = migrated_database(&pg).await?;
	admin.execute(INSTALL).await?;
	let timing = Timing {
		sample: Duration::from_millis(50),
		window: Duration::from_millis(200),
	};
	let options = database.options().application_name(APPLICATION_NAME);
	let collector = Collector(Some(tokio::spawn(supervise(options, timing))));
	wait(
		&mut admin,
		"SELECT count(*) >= 2 FROM edda_galaxy.query_window_summary",
	)
	.await?;
	// Losing a table ends the session; the task waits and tries again.
	admin
		.execute("DROP TABLE edda_galaxy.query_window_summary")
		.await?;
	wait(
		&mut admin,
		"SELECT NOT EXISTS (SELECT 1 FROM pg_stat_activity WHERE application_name = 'edda-performance')",
	)
	.await?;
	assert!(
		!collector
			.0
			.as_ref()
			.context("collector task")?
			.is_finished()
	);
	let stopping = tokio::time::Instant::now();
	collector.stop().await;
	assert!(stopping.elapsed() < STOP_DEADLINE);
	pg.stop().await
}

async fn wait(db: &mut PgConnection, condition: &str) -> Result<()> {
	timeout(Duration::from_secs(20), async {
		loop {
			let row = (&mut *db).fetch_one(sqlx::AssertSqlSafe(condition)).await?;
			if row.try_get::<bool, _>(0)? {
				return Ok(());
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await
	.context("fixture condition deadline exceeded")?
}
