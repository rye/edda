use super::*;
use edda_eddn::{
	outcomes::Standing,
	retention::{Cleanup, cleanup},
	spool::{self, Queue, Record},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn message(schema: &str, message: &Value) -> Value {
	json!({"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}"),"header":{"gameversion":"4.0"},"message":message})
}

fn spool_with(root: &Path, scope: &Scope, messages: &[Value], captured: SystemTime) -> Result<()> {
	spool::initialize(root)?;
	storage::atomic(&root.join("scope.json"), scope)?;
	let mut queue = Queue::open(root, u64::MAX, 0)?;
	for batch in messages.chunks(1_000) {
		let records = batch
			.iter()
			.map(|value| Record::encode(value, captured))
			.collect::<Result<Vec<_>>>()?;
		queue.push_batch(&records)?;
	}
	storage::atomic(&root.join("ack.json"), &(messages.len() as u64))
}

fn samples() -> Vec<Value> {
	let jump =
		|x: i64| json!({"event":"FSDJump","StarSystem":"A","SystemAddress":1,"StarPos":[x,0,0]});
	vec![
		message("journal/1", &jump(0)),
		message("journal/1", &jump(9_000)),
		message(
			"journal/1",
			&json!({"event":"FSDJump","StarSystem":"A","StarPos":[1]}),
		),
		message(
			"journal/1",
			&json!({"event":"Died","StarSystem":"A","SystemAddress":1,"StarPos":[0,0,0]}),
		),
		message("commodity/3", &json!({"systemName":"A","marketId":1})),
		message("commodity/3/test", &json!({"systemName":"A","marketId":1})),
		message("fixture/9", &json!({})),
		message("journal/1", &jump(0)),
		message("journal/1", &jump(0)),
		message("journal/1", &jump(0)),
	]
}

#[test]
fn untracked_history_is_classified_without_guessing() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	let scope = Scope::Box {
		center_ly: [0.; 3],
		half_extent_ly: 500.,
	};
	spool_with(root, &scope, &samples(), UNIX_EPOCH)?;
	// 8 was rejected, 9 was already tracked, and 10 is not acknowledged.
	let mut quarantine = edda_eddn::Quarantine::new(root);
	assert!(quarantine.store(8, b"fixture", &json!({"error":"fixture"}))?);
	storage::atomic(&root.join("ack.json"), &9u64)?;
	let queue = Reader::open(root)?;
	let mut ninth = entry(&scope, &queue.message(9)?.unwrap(), false);
	ninth.classification = Classification::Deferred;
	Ledger::open(root)?.commit(&[ninth])?;

	let dry = run(root, None, None, false)?;
	assert_eq!(
		(&dry["applied"], &dry["messages"]),
		(&json!(false), &json!(8))
	);
	let ledger = Ledger::open(root)?;
	assert_eq!(ledger.unrecorded(1, 9)?, 8);

	// Bounds, then the rest; repeating changes nothing.
	let part = run(root, Some(2), Some(3), true)?;
	assert_eq!(part["messages"], 2);
	let rest = run(root, None, None, true)?;
	assert_eq!(
		(&rest["messages"], &rest["through"]),
		(&json!(6), &json!(9))
	);
	assert_eq!(run(root, None, None, true)?["messages"], 0);

	let mut ledger = Ledger::open(root)?;
	let window = ledger.window(1, 10)?;
	let standing: Vec<_> = (1..=10).map(|n| window.standing(n)).collect();
	let (yes, held) = (Standing::Disposable, Standing::Held);
	assert_eq!(
		standing,
		[
			yes,
			yes,
			held,
			held,
			held,
			yes,
			held,
			held,
			held,
			Standing::Untracked
		]
	);
	let reasons: Vec<_> = ledger
		.held(1, 10, 10)?
		.into_iter()
		.map(|held| (held.sequence, held.classification, held.reason))
		.collect();
	let reason = |text: &str| Some(text.to_owned());
	let deferred = || "deferred_unlocated_or_ambiguous".to_owned();
	assert_eq!(
		reasons,
		[
			(3, deferred(), None),
			(4, "unsupported_event".into(), None),
			(5, deferred(), reason("outcome_unknown")),
			(7, "unsupported_schema".into(), None),
			(8, "rejected".into(), reason("quarantined")),
			(9, deferred(), Some("acknowledged_before_tracking".into())),
		]
	);
	let report = cleanup(
		root,
		&Cleanup {
			older_than_seconds: 0,
			limit: 100,
			apply: true,
			discard_held: false,
		},
	)?;
	assert_eq!((report.deleted, report.held, report.untracked), (3, 6, 0));
	Ok(())
}

#[test]
fn messages_deleted_before_the_ledger_was_lost_stop_counting_as_untracked() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	spool_with(root, &Scope::All { all: true }, &samples(), UNIX_EPOCH)?;
	let execute = |sql: &str| -> Result<()> {
		Ok(rusqlite::Connection::open(root.join("queue.sqlite"))?.execute_batch(sql)?)
	};
	execute("DELETE FROM messages WHERE sequence IN (2, 3, 9, 10)")?;
	assert_eq!(run(root, None, None, false)?["already_deleted"], 4);
	let report = run(root, None, None, true)?;
	assert_eq!(
		(&report["messages"], &report["already_deleted"]),
		(&json!(6), &json!(4))
	);
	let ledger = Ledger::open(root)?;
	assert_eq!(ledger.unrecorded(1, 10)?, 0);
	assert_eq!(ledger.totals()?.counts.values().sum::<u64>(), 6);
	// A queue that ends before the ACK is another one.
	execute("UPDATE queue_meta SET next_sequence = 10")?;
	assert!(run(root, None, None, true).is_err());
	Ok(())
}

/// Every other message was deleted earlier. Recording each hole on its own
/// would keep a worker from committing its outcomes.
#[test]
fn a_fragmented_history_leaves_the_ledger_to_a_worker() -> Result<()> {
	const MESSAGES: u64 = 20_000;
	let d = tempfile::tempdir()?;
	let root = d.path();
	let messages = vec![json!({"n":1}); usize::try_from(MESSAGES)?];
	spool_with(root, &Scope::All { all: true }, &messages, UNIX_EPOCH)?;
	rusqlite::Connection::open(root.join("queue.sqlite"))?
		.execute_batch("DELETE FROM messages WHERE sequence % 2 = 0")?;
	let queue = Reader::open(root)?;
	let newest = entry(
		&Scope::All { all: true },
		&queue.message(MESSAGES - 1)?.unwrap(),
		false,
	);
	let mut worker = Ledger::open(root)?;
	let done = std::sync::atomic::AtomicBool::new(false);
	let (report, commits, longest) = std::thread::scope(|scope| -> Result<_> {
		let working = scope.spawn(|| -> Result<_> {
			let (mut commits, mut longest) = (0, Duration::ZERO);
			while !done.load(std::sync::atomic::Ordering::Relaxed) {
				let started = Instant::now();
				worker.commit(std::slice::from_ref(&newest))?;
				longest = longest.max(started.elapsed());
				commits += 1;
				std::thread::sleep(Duration::from_millis(5));
			}
			Ok((commits, longest))
		});
		let report = run(root, None, None, true);
		done.store(true, std::sync::atomic::Ordering::Relaxed);
		let (commits, longest) = working.join().unwrap()?;
		Ok((report?, commits, longest))
	})?;
	assert_eq!(report["already_deleted"], MESSAGES / 2);
	assert!(
		commits > 5 && longest < Duration::from_secs(5),
		"{commits} {longest:?}"
	);
	assert_eq!(Ledger::open(root)?.unrecorded(1, MESSAGES)?, 0);
	Ok(())
}

/// Prints the cost of a realistic history: `cargo test --release -- --ignored
/// --nocapture classify_history_cost`.
#[test]
#[ignore = "measurement over a quarter million synthetic messages"]
fn classify_history_cost() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	let padding = "x".repeat(1_700);
	let messages: Vec<_> = (0..250_000)
		.map(|n| {
			let mut value = samples()[n % 8].clone();
			value["message"]["padding"] = json!(padding);
			value
		})
		.collect();
	spool_with(
		root,
		&Scope::All { all: true },
		&messages,
		SystemTime::now(),
	)?;
	for apply in [false, true] {
		let started = Instant::now();
		let report = run(root, None, None, apply)?;
		println!("apply={apply} in {:?}: {report}", started.elapsed());
		assert_eq!(report["messages"], 250_000);
		assert!(started.elapsed() < Duration::from_secs(120));
	}
	Ok(())
}
