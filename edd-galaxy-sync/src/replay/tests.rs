use super::*;
use crate::{
	init, reporting,
	scope::Scope,
	typed_tests::{self, Fixture, envelope, trade},
};
use edd_eddn::spool::{Limits, Queue, Record};
use edd_test_support::IsolatedPostgres;
use std::time::SystemTime;

const COMMODITY: &str = "commodity/3";

const SYSTEMS: &str = "SELECT count(*) FROM galaxy.system";

fn jump(number: u64) -> Value {
	typed_tests::jump(number, "2026-10-31T00:00:00Z", 1_000)
}

fn push(root: &Path, messages: &[Value]) -> Result<u64> {
	let records = messages
		.iter()
		.map(|value| Record::encode(value, SystemTime::now()))
		.collect::<Result<Vec<_>>>()?;
	Queue::open(root, Limits::quota(u64::MAX))?.push_batch(&records)
}

fn spool_root() -> Result<tempfile::TempDir> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	init(root)?;
	storage::atomic(&root.join("scope.json"), &Scope::ALL)?;
	Ok(dir)
}

fn unlimited(root: &Path) -> ResourceGuard {
	ResourceGuard {
		root: root.into(),
		database_volume: None,
		reserve: 0,
		reporting: reporting::Config::default(),
		fence: None,
		hosted: false,
	}
}

fn options(arguments: &[&str]) -> Result<Options> {
	#[derive(clap::Parser)]
	struct Command {
		#[command(flatten)]
		options: Options,
	}
	Ok(<Command as clap::Parser>::try_parse_from(
		std::iter::once("replay").chain(arguments.iter().copied()),
	)?
	.options)
}

/// The ledger entry for an outcome this worker did not record itself.
fn outcome(message: &Message, classification: Classification, reason: &str) -> Result<Entry> {
	let value: Value = serde_json::from_slice(&message.payload)?;
	Ok(Entry {
		sequence: message.sequence,
		schema: value["$schemaRef"]
			.as_str()
			.map(|schema| eddn_short_schema(schema).to_owned()),
		event: value["message"]["event"].as_str().map(str::to_owned),
		classification,
		reason: (!reason.is_empty()).then(|| reason.to_owned()),
		bytes: message.payload.len() as u64,
		captured_at: message.captured_at,
		checksum: message.checksum,
	})
}

/// The messages the summary selected, by earlier outcome.
fn selected(report: &Value) -> BTreeMap<String, u64> {
	let mut counts = BTreeMap::new();
	for kind in report["kinds"].as_array().unwrap() {
		*counts
			.entry(kind["recorded_as"].as_str().unwrap().to_owned())
			.or_default() += kind["messages"].as_u64().unwrap();
	}
	counts
}

fn results(report: &Value) -> BTreeMap<String, u64> {
	let results = report["results"].as_array().unwrap().iter();
	results
		.map(|row| {
			(
				row["classification"].as_str().unwrap().to_owned(),
				row["messages"].as_u64().unwrap(),
			)
		})
		.collect()
}

fn counts<const N: usize>(pairs: [(&str, u64); N]) -> BTreeMap<String, u64> {
	pairs.map(|(name, count)| (name.to_owned(), count)).into()
}

/// Captures messages and lets a worker merge everything that waits.
async fn merge(fixture: &Fixture, messages: &[Value]) -> Result<()> {
	push(fixture.root(), messages)?;
	fixture.drain().await
}

async fn replay(fixture: &Fixture, arguments: &[&str]) -> Result<Value> {
	let summary = Box::pin(run(
		fixture.root(),
		Some(&fixture.url),
		&options(arguments)?,
		&fixture.guard,
		std::future::pending(),
	))
	.await?;
	assert!(!summary.interrupted);
	Ok(summary.report())
}

/// Records a message as an older program did that could not merge it.
fn hold(
	fixture: &Fixture,
	sequence: u64,
	classification: Classification,
	reason: &str,
) -> Result<()> {
	let message = Reader::open(fixture.root())?
		.message(sequence)?
		.context("held message")?;
	Ledger::open(fixture.root())?.commit(&[outcome(&message, classification, reason)?])
}

async fn sql(fixture: &mut Fixture, sql: &str) -> Result<()> {
	sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
		.execute(&mut fixture.db)
		.await?;
	Ok(())
}

async fn forget_systems(fixture: &mut Fixture) -> Result<()> {
	sql(fixture, "TRUNCATE galaxy.system CASCADE").await
}

/// Lets the database refuse systems without people, except for one.
async fn refuse(fixture: &mut Fixture, except: u64) -> Result<()> {
	let address = typed_tests::address(except);
	sql(
		fixture,
		&format!(
			"ALTER TABLE galaxy.system ADD CONSTRAINT refuse
			CHECK (population > 0 OR address = {address})"
		),
	)
	.await
}

fn empty(number: u64) -> Value {
	typed_tests::jump(number, "2026-10-31T00:00:00Z", 0)
}

#[test]
fn filters_accept_every_spelling_and_only_held_outcomes() -> Result<()> {
	let filter = Filter::new(&options(&[
		"--schema",
		"https://eddn.edcd.io/schemas/journal/1#",
		"--schema",
		"navroute/1",
		"--event",
		"Scan",
		"--classification",
		"unsupported_event",
	])?);
	assert!(filter.accepts(Some("journal/1"), Some("Scan")));
	assert!(!filter.accepts(Some("navroute/1"), None));
	assert!(!filter.accepts(None, Some("Scan")));
	let mut held = Held {
		sequence: 1,
		schema: Some("journal/1".into()),
		event: Some("Scan".into()),
		classification: Classification::UnsupportedEvent,
		reason: None,
	};
	assert!(filter.accepts_held(&held));
	held.classification = Classification::Rejected;
	assert!(!filter.accepts_held(&held));
	for refused in [
		&["--classification", "applied"][..],
		&["--limit", "0"],
		&["--classification", "rejected", "--include-projected"],
		&["--errors", "--apply"],
		&["--errors", "--classification", "rejected"],
	] {
		assert!(options(refused).is_err(), "{refused:?}");
	}
	Ok(())
}

#[tokio::test]
async fn dry_runs_are_bounded_and_resumable_without_a_database() -> Result<()> {
	let dir = spool_root()?;
	let root = dir.path();
	let guard = &unlimited(root);
	let messages: Vec<_> = (1..=9)
		.map(|n| {
			if n % 3 == 0 {
				jump(1)
			} else {
				trade(1, "2026-10-31T00:00:00Z", 1)
			}
		})
		.collect();
	push(root, &messages)?;
	// 1–4 are held, 5 and 6 projected, 7 and 8 untracked, 9 not acknowledged.
	storage::atomic(&root.join("ack.json"), &8u64)?;
	let queue = Reader::open(root)?;
	let mut ledger = Ledger::open(root)?;
	for sequence in 1..=6 {
		let message = queue.message(sequence)?.unwrap();
		let classification = if sequence <= 4 {
			Classification::Deferred
		} else {
			Classification::Applied
		};
		ledger.commit(&[outcome(&message, classification, "")?])?;
	}
	rusqlite::Connection::open(root.join("queue.sqlite"))?
		.execute("DELETE FROM messages WHERE sequence = 1", [])?;
	let totals = ledger.totals()?;
	let dry = async |arguments: &[&str]| -> Result<Value> {
		Ok(run(
			root,
			None,
			&options(arguments)?,
			guard,
			std::future::pending(),
		)
		.await?
		.report())
	};
	let all = dry(&[]).await?;
	assert_eq!(
		selected(&all),
		counts([("deferred_unlocated_or_ambiguous", 3)])
	);
	assert_eq!(all["next_sequence"], Value::Null);
	assert_eq!(
		(&all["oldest_sequence"], &all["through"]),
		(&json!(2), &json!(8))
	);
	let first = dry(&["--schema", COMMODITY, "--limit", "1"]).await?;
	assert_eq!(
		(&first["selected"], &first["next_sequence"]),
		(&json!(1), &json!(4))
	);
	let rest = dry(&["--schema", COMMODITY, "--limit", "1", "--from", "4"]).await?;
	assert_eq!(
		(&rest["selected"], &rest["next_sequence"]),
		(&json!(1), &Value::Null)
	);

	let retained = dry(&["--schema", COMMODITY, "--include-projected"]).await?;
	assert_eq!(
		selected(&retained),
		counts([
			("deferred_unlocated_or_ambiguous", 2),
			("projected", 1),
			("untracked", 2)
		])
	);
	let part = dry(&["--event", "FSDJump", "--include-projected", "--limit", "1"]).await?;
	assert_eq!(
		(&part["selected"], &part["next_sequence"]),
		(&json!(1), &json!(6))
	);
	// Counting changes nothing, and an interruption reports where it stopped.
	assert_eq!(ledger.totals()?, totals);
	let summary = run(
		root,
		None,
		&options(&[])?,
		guard,
		std::future::ready(Ok(())),
	)
	.await?;
	assert!(summary.interrupted);
	let report = summary.report();
	assert_eq!(
		(&report["selected"], &report["next_sequence"]),
		(&json!(0), &json!(2))
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn held_messages_are_merged_once() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let unknown = envelope("fixture/1", &json!({}));
	merge(&fixture, &[jump(1), jump(2), unknown, jump(4), jump(5)]).await?;
	for sequence in [1, 4] {
		hold(&fixture, sequence, Classification::Deferred, "")?;
	}
	hold(&fixture, 5, Classification::UnsupportedEvent, "")?;
	forget_systems(&mut fixture).await?;

	let deferred = [
		"--classification",
		"deferred_unlocated_or_ambiguous",
		"--apply",
	];
	let first = replay(&fixture, &[&deferred[..], &["--limit", "1"]].concat()).await?;
	assert_eq!(results(&first), counts([("applied", 1)]));
	assert_eq!(
		(&first["next_sequence"], &first["still_held"]),
		(&json!(4), &json!(0))
	);
	let rest = replay(&fixture, &[&deferred[..], &["--from", "4"]].concat()).await?;
	assert_eq!(results(&rest), counts([("applied", 1)]));
	assert_eq!(rest["next_sequence"], Value::Null);
	assert_eq!(fixture.count(SYSTEMS).await?, 2);

	// Without a filter the unknown message is seen and stays held.
	let all = replay(&fixture, &["--apply"]).await?;
	assert_eq!(
		results(&all),
		counts([("applied", 1), ("unsupported_schema", 1)])
	);
	assert_eq!(
		(&all["still_held"], &all["held_in_spool"]),
		(&json!(1), &json!(1))
	);
	let again = replay(&fixture, &["--apply"]).await?;
	assert_eq!(results(&again), counts([("unsupported_schema", 1)]));
	assert_eq!(fixture.count(SYSTEMS).await?, 3);

	// Every message is still counted once, and the ACK never moved.
	let after = Ledger::open(&root)?.totals()?;
	assert_eq!(after.held, 1);
	assert_eq!(after.counts.values().sum::<u64>(), 5);
	assert_eq!(after.counts["applied"], 4);
	assert_eq!(after.counts["unsupported_schema"], 1);
	assert_eq!(storage::ack(&root)?, 5);
	drop(fixture);
	pg.stop().await
}

fn held(root: &Path) -> Result<BTreeMap<u64, (String, Option<String>)>> {
	Ok(Ledger::open(root)?
		.held(1..=i64::MAX as u64, 1_000)?
		.into_iter()
		.map(|held| {
			(
				held.sequence,
				(held.classification.as_str().to_owned(), held.reason),
			)
		})
		.collect())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn replay_releases_misplaced_signals_without_storing_them() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let signals = envelope(
		"fsssignaldiscovered/1",
		&json!({
			"event": "FSSSignalDiscovered", "timestamp": "2026-10-31T00:00:00Z",
			"StarSystem": typed_tests::name(1), "SystemAddress": typed_tests::address(1),
			"StarPos": [0, 0, 0], "signals": [{"SignalName": "Relay"}],
		}),
	);
	let mut broken = signals.clone();
	broken["message"]["timestamp"] = json!("invalid");
	merge(
		&fixture,
		&[signals, broken, envelope("fixture/1", &json!({}))],
	)
	.await?;
	let before = Ledger::open(&root)?.totals()?;
	assert_eq!(before.counts["identity_conflict"], 1);
	assert_eq!(before.held, 2);
	// An older worker kept the first message as a rejection too.
	hold(&fixture, 1, Classification::Rejected, "wrong position")?;
	let args = [
		"--classification",
		"rejected",
		"--event",
		"FSSSignalDiscovered",
		"--apply",
	];
	let report = replay(&fixture, &args).await?;
	assert_eq!(
		results(&report),
		counts([("identity_conflict", 1), ("rejected", 1)])
	);
	assert_eq!(replay(&fixture, &args).await?["selected"], 1);
	let remaining = held(&root)?;
	assert_eq!(remaining.len(), 2);
	assert_eq!(remaining[&2].0, "rejected");
	assert_eq!(remaining[&3].0, "unsupported_schema");
	assert_eq!(fixture.count(SYSTEMS).await?, 0);
	assert_eq!(
		fixture
			.count("SELECT count(*) FROM galaxy.held_message")
			.await?,
		0
	);
	assert_eq!(storage::ack(&root)?, 3);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_held_message_never_replaces_newer_prices() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	// Captured long ago, so that retention may delete them once handled.
	let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
	let records = [
		jump(1),
		trade(1, "2026-10-31T01:00:00Z", 100),
		trade(1, "2026-10-31T02:00:00Z", 200),
		trade(1, "2026-10-31T01:30:00Z", 150),
		envelope("fixture/1", &json!({})),
	]
	.iter()
	.map(|value| Record::encode(value, old))
	.collect::<Result<Vec<_>>>()?;
	Queue::open(&root, Limits::quota(u64::MAX))?.push_batch(&records)?;
	fixture.drain().await?;
	for sequence in [2, 4] {
		hold(
			&fixture,
			sequence,
			Classification::Deferred,
			"outcome_unknown",
		)?;
	}
	replay(&fixture, &["--apply"]).await?;
	let price = "SELECT buy_price::bigint FROM galaxy.market";
	assert_eq!(fixture.count(price).await?, 200);
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [5]);

	// Released messages are ordinary handled ones for retention.
	let after = Ledger::open(&root)?.totals()?;
	let payload = Reader::open(&root)?.message(5)?.unwrap().payload.len() as u64;
	assert_eq!((after.held, after.held_bytes), (1, payload));
	let pass = retention::Retention::new(
		&root,
		retention::Policy {
			age_seconds: retention::DEFAULT_AGE_SECONDS,
			quota_bytes: 1_000_000_000,
		},
	)
	.pass(&|| false)?;
	assert_eq!(pass.deleted, 4);
	assert!(Reader::open(&root)?.contains(5)?);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_refused_message_stays_held_with_its_new_error_and_the_run_continues() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let mut far = jump(9);
	far["message"]["StarPos"] = json!([1e7, 0, 0]);
	refuse(&mut fixture, 0).await?;
	merge(&fixture, &[empty(1), jump(2), far, jump(4)]).await?;
	for sequence in [1, 3] {
		hold(&fixture, sequence, Classification::UnsupportedEvent, "")?;
	}
	for sequence in [2, 4] {
		hold(
			&fixture,
			sequence,
			Classification::Rejected,
			"an earlier error",
		)?;
	}
	forget_systems(&mut fixture).await?;
	let report = replay(&fixture, &["--apply"]).await?;
	assert_eq!(results(&report), counts([("applied", 2), ("rejected", 2)]));
	assert_eq!(
		(&report["undecided_refusals"], &report["still_held"]),
		(&json!(0), &json!(2))
	);
	let held = held(&root)?;
	assert_eq!(held.keys().copied().collect::<Vec<_>>(), [1, 3]);
	assert!(held.values().all(|(kind, _)| kind == "rejected"));
	assert!(held[&1].1.as_ref().unwrap().contains("refuse"));
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn an_interrupted_replay_records_its_progress_and_continues() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	merge(&fixture, &[1, 2, 3, 4].map(jump)).await?;
	for sequence in 1..=4 {
		hold(&fixture, sequence, Classification::UnsupportedEvent, "")?;
	}
	forget_systems(&mut fixture).await?;
	let first = replay(&fixture, &["--apply", "--limit", "2"]).await?;
	assert_eq!(results(&first), counts([("applied", 2)]));
	assert_eq!(first["next_sequence"], 3);
	let summary = Box::pin(run(
		&root,
		Some(&fixture.url),
		&options(&["--apply", "--from", "3"])?,
		&fixture.guard,
		std::future::ready(Ok(())),
	))
	.await?;
	assert!(summary.interrupted);
	let report = summary.report();
	assert_eq!(report["next_sequence"], 3);
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [3, 4]);

	let rest = replay(&fixture, &["--apply", "--from", "3"]).await?;
	assert_eq!(results(&rest), counts([("applied", 2)]));
	assert_eq!(held(&root)?, BTreeMap::new());
	assert_eq!(fixture.count(SYSTEMS).await?, 4);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_database_that_refuses_everything_leaves_recorded_outcomes_alone() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let count = u64::from(refusal::MAX_RUN) + 20;
	merge(&fixture, &(1..=count).map(empty).collect::<Vec<_>>()).await?;
	for sequence in 1..=count {
		hold(&fixture, sequence, Classification::Deferred, "")?;
	}
	let before = held(&root)?;
	assert_eq!(before.len() as u64, count);
	forget_systems(&mut fixture).await?;
	refuse(&mut fixture, 3).await?;
	// A short run that accepts nothing decides nothing.
	let short = replay(&fixture, &["--apply", "--limit", "2"]).await?;
	assert_eq!(short["undecided_refusals"], 2);
	assert_eq!(held(&root)?, before);
	// An accepted message decides the refusals before it, but no later ones.
	let error = replay(&fixture, &["--apply"]).await.unwrap_err();
	let error = format!("{error:#}");
	assert!(error.contains("continue with --from 4:"), "{error}");
	let again = replay(&fixture, &["--apply", "--from", "4"]).await;
	again.unwrap_err();
	let after = held(&root)?;
	for (sequence, outcome) in &after {
		assert_eq!(outcome == &before[sequence], *sequence > 3, "{sequence}");
	}

	sql(
		&mut fixture,
		"ALTER TABLE galaxy.system DROP CONSTRAINT refuse",
	)
	.await?;
	replay(&fixture, &["--apply"]).await?;
	assert_eq!(held(&root)?, BTreeMap::new());
	drop(fixture);
	pg.stop().await
}

#[tokio::test]
async fn stored_errors_are_listed_safely_without_a_database() -> Result<()> {
	let dir = spool_root()?;
	let root = dir.path();
	push(
		root,
		&[
			jump(1),
			trade(2, "2026-10-31T00:00:00Z", 1),
			jump(3),
			jump(4),
		],
	)?;
	storage::atomic(&root.join("ack.json"), &4u64)?;
	let queue = Reader::open(root)?;
	let mut ledger = Ledger::open(root)?;
	let hostile = "bad name \u{202e}txt\u{200b} é";
	for (sequence, classification, reason) in [
		(1, Classification::Rejected, hostile),
		(2, Classification::Rejected, "second"),
		(3, Classification::Deferred, ""),
		(4, Classification::Rejected, "fourth"),
	] {
		let message = queue.message(sequence)?.unwrap();
		ledger.commit(&[outcome(&message, classification, reason)?])?;
	}
	let list = async |arguments: &[&str]| -> Result<Value> {
		let options = options(&[&["--errors"], arguments].concat())?;
		let guard = unlimited(root);
		let run = run(root, None, &options, &guard, std::future::pending());
		Ok(run.await?.report())
	};
	let all = list(&[]).await?;
	let errors = all["errors"].as_array().unwrap();
	assert_eq!(errors.len(), 3);
	assert_eq!(
		(
			&errors[0]["sequence"],
			&errors[0]["schema"],
			&errors[0]["event"]
		),
		(&json!(1), &json!("journal/1"), &json!("FSDJump"))
	);
	assert_eq!(errors[0]["error"], "bad name \\u{202e}txt\\u{200b} é");
	assert!(errors[0]["captured_at"].is_string());
	assert_eq!(
		printable("\u{1b}[2J\u{9b}31m\n\0é"),
		"\\u{1b}[2J\\u{9b}31m\\u{a}\\u{0}é"
	);
	let jumps = list(&["--event", "FSDJump", "--from", "2"]).await?;
	assert_eq!(jumps["errors"].as_array().unwrap().len(), 1);
	assert_eq!(jumps["errors"][0]["error"], "fourth");
	let first = list(&["--limit", "1"]).await?;
	assert_eq!(
		(
			first["errors"].as_array().unwrap().len(),
			&first["next_sequence"]
		),
		(1, &json!(2))
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn merged_messages_can_be_merged_again() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let trade = trade(1, "2026-10-31T00:00:00Z", 100);
	merge(&fixture, &[jump(1), trade, jump(3)]).await?;
	// The first round repeats recorded messages, the second ones that an
	// earlier worker acknowledged without a ledger.
	for recorded in ["projected", "untracked"] {
		forget_systems(&mut fixture).await?;
		if recorded == "untracked" {
			for suffix in ["", "-wal", "-shm"] {
				let _absent =
					std::fs::remove_file(root.join(format!("{}{suffix}", outcomes::FILE)));
			}
		}
		assert_eq!(
			replay(&fixture, &["--event", "FSDJump"]).await?["selected"],
			0
		);
		let report = replay(
			&fixture,
			&["--event", "FSDJump", "--include-projected", "--apply"],
		)
		.await?;
		assert_eq!(selected(&report), counts([(recorded, 2)]));
		assert_eq!(results(&report), counts([("applied", 2)]));
		assert_eq!(report["oldest_sequence"], 1);
		assert!(report["oldest_at"].is_string());
		assert_eq!(fixture.count(SYSTEMS).await?, 2);
	}
	let ledger = Ledger::open(&root)?;
	assert_eq!((ledger.unrecorded(1..=3)?, ledger.totals()?.held), (1, 0));
	assert!(!root.join("replay.json").exists());
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn replay_runs_beside_a_worker_and_retention() -> Result<()> {
	const HELD: u64 = 150;
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let jumps = |hour: u32| -> Vec<_> {
		let at = format!("2026-10-31T{hour:02}:00:00Z");
		(1..=HELD)
			.map(|number| typed_tests::jump(number, &at, i64::from(hour)))
			.collect()
	};
	merge(&fixture, &jumps(1)).await?;
	for sequence in 1..=HELD {
		hold(&fixture, sequence, Classification::Deferred, "")?;
	}
	// The worker writes the same systems while the replay does.
	push(&root, &jumps(2))?;
	let retention = retention::Retention::new(
		&root,
		retention::Policy {
			age_seconds: retention::DEFAULT_AGE_SECONDS,
			quota_bytes: 1_000_000_000,
		},
	)
	.spawn()?;
	let shared = &fixture;
	let replayed = std::thread::scope(|scope| -> Result<Value> {
		let runtime = || {
			tokio::runtime::Builder::new_current_thread()
				.enable_all()
				.build()
		};
		let drained = scope.spawn(move || runtime()?.block_on(shared.drain()));
		let replayed = scope.spawn(move || runtime()?.block_on(replay(shared, &["--apply"])));
		drained.join().unwrap()?;
		replayed.join().unwrap()
	})?;
	drop(retention);
	assert_eq!(
		(&replayed["projected"], &replayed["still_held"]),
		(&json!(HELD), &json!(0))
	);
	let total = 2 * HELD;
	assert_eq!(storage::ack(&root)?, total);
	let ledger = Ledger::open(&root)?;
	let totals = ledger.totals()?;
	assert_eq!((totals.held, totals.held_bytes), (0, 0));
	assert_eq!(totals.counts.values().sum::<u64>(), total);
	assert_eq!(ledger.unrecorded(1..=total)?, 0);
	let newest = "SELECT count(*) FROM galaxy.system WHERE population = 2";
	assert_eq!(fixture.count(newest).await?, i64::try_from(HELD)?);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_worker_publishes_its_outcome_totals() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let unknown = || envelope("fixture/1", &json!({}));
	merge(&fixture, &[jump(1), unknown(), jump(1)]).await?;
	let mut invalid = jump(1);
	invalid["message"]["timestamp"] = json!("private invalid time");
	merge(&fixture, &[unknown(), invalid]).await?;
	let recent = "SELECT count(*) FROM edda_galaxy.eddn_recent_outcome";
	assert_eq!(fixture.count(recent).await?, 5);
	let outcomes: Value = sqlx::query_scalar("SELECT outcomes FROM edda_galaxy.eddn_worker_status")
		.fetch_one(&mut fixture.db)
		.await?;
	assert_eq!(outcomes["version"], 1);
	assert_eq!(
		(
			&outcomes["held"],
			&outcomes["untracked"],
			&outcomes["tracked_from"]
		),
		(&json!(3), &json!(0), &json!(1))
	);
	assert_eq!(outcomes["counts"].as_object().unwrap().len(), 10);
	assert_eq!(outcomes["counts"]["unsupported_schema"], 2);
	assert_eq!(outcomes["counts"]["test_message"], 0);
	assert_eq!(outcomes["rejections"]["held"], 1);
	let rejection = &outcomes["rejections"]["sample"][0];
	assert_eq!(rejection["sequence"], "5");
	assert_eq!(rejection["reason"], "invalid_time");
	assert!(!outcomes.to_string().contains("private invalid time"));
	let kinds = outcomes["kinds"].as_array().unwrap();
	assert_eq!(kinds[0]["schema"], "fixture/1");
	assert_eq!(
		(&kinds[0]["held"], &kinds[0]["last_sequence"]),
		(&json!(2), &json!(4))
	);
	let spool = &outcomes["spool"];
	assert_eq!(
		(&spool["oldest_sequence"], &spool["quota_bytes"]),
		(&json!(1), &Value::Null)
	);
	assert!(spool["oldest_at"].is_string());
	assert!(spool["file_bytes"].as_u64() > spool["bytes"].as_u64());
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn one_replay_runs_at_a_time() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	for arguments in [&["--apply"][..], &["--apply", "--include-projected"]] {
		let fixture = Fixture::start(&pg).await?;
		let root = fixture.root().to_owned();
		merge(&fixture, &[1, 2].map(jump)).await?;
		for n in 1..=2 {
			hold(&fixture, n, Classification::UnsupportedEvent, "")?;
		}
		let mut locked = Vec::new();
		// Polled before each page, while the replay runs.
		let shutdown = std::future::poll_fn(|_| {
			locked.push(storage::lock(&root, "replay.lock").is_err());
			std::task::Poll::Pending
		});
		Box::pin(run(
			&root,
			Some(&fixture.url),
			&options(arguments)?,
			&fixture.guard,
			shutdown,
		))
		.await?;
		assert!(!locked.is_empty(), "{arguments:?}");
		assert!(locked.into_iter().all(|locked| locked), "{arguments:?}");
	}
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn refusals_that_are_already_recorded_do_not_stop_a_replay() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	refuse(&mut fixture, 0).await?;
	let bad = u64::from(refusal::MAX_RUN) + 20;
	// An accepted message now and then lets the worker record the refusals.
	let mut messages: Vec<_> = (1..=bad).map(empty).collect();
	for n in 0..3 {
		messages.insert(n * 40, jump(1_000 + n as u64));
	}
	messages.push(jump(5_000));
	merge(&fixture, &messages).await?;
	let later = messages.len() as u64;
	hold(&fixture, later, Classification::UnsupportedEvent, "")?;
	let before = held(&root)?.len();
	assert_eq!(before as u64, bad + 1);
	replay(&fixture, &["--apply"]).await?;
	let after = held(&root)?;
	assert!(!after.contains_key(&later));
	assert_eq!(after.len(), before - 1);
	drop(fixture);
	pg.stop().await
}

/// The worker settles a deferred message once it can be merged.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn the_worker_retries_deferred_messages() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	merge(&fixture, &[1, 2].map(jump)).await?;
	hold(&fixture, 1, Classification::Deferred, "")?;
	let mut retry = Retry::new();
	assert!(!retry.due(), "the first run waits for an interval");
	let connections = edd_eddn::Connections::new(&root);
	let url = Some(fixture.url.as_str());
	let held = || Ok::<_, anyhow::Error>(held(&root)?.into_keys().collect::<Vec<_>>());

	// Another replay holds the reservation: nothing changes, and the worker continues.
	let other = Reservation::acquire(&root)?;
	let again = retry.run(&connections, url, &fixture.guard, std::future::pending());
	assert!(!again.await);
	assert_eq!(held()?, [1]);
	drop(other);
	let stopped = retry.run(&connections, url, &fixture.guard, async { Ok(()) });
	assert!(stopped.await, "an interrupt ends the run");
	assert_eq!(held()?, [1]);
	let again = retry.run(&connections, url, &fixture.guard, std::future::pending());
	assert!(!again.await);
	assert_eq!(held()?, [0; 0]);
	assert_eq!(retry.from, 1, "the next run starts again at the oldest");
	assert!(!retry.due());
	drop(fixture);
	pg.stop().await
}
