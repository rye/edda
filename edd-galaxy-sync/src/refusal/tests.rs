use super::*;
use crate::{
	Ledger, checkpoint, database,
	patience::Patience,
	retry_rejected, spool, storage,
	typed_tests::{Fixture, envelope, jump},
};
use anyhow::Result;
use edd_eddn::{
	outcomes::{Classification, Entry},
	retry::{Gate, Step},
};
use edd_test_support::IsolatedPostgres;
use serde_json::json;
use std::{
	fs,
	io::Write,
	sync::{
		Arc,
		atomic::{AtomicU32, Ordering::Relaxed},
	},
	time::{Duration, SystemTime},
};

const SYSTEMS: &str = "SELECT count(*) FROM galaxy.system";

fn good(number: u64) -> Value {
	jump(number, "2026-12-10T12:00:00Z", 1_000)
}

/// What [`refuse`] makes the database refuse.
fn poison(number: u64) -> Value {
	jump(number, "2026-12-10T12:00:00Z", 13)
}

/// Stands in for data that the reader lets through and the database does not.
async fn refuse(fixture: &mut Fixture) -> Result<()> {
	sql(
		fixture,
		"ALTER TABLE galaxy.system ADD CONSTRAINT refuse CHECK (population IS DISTINCT FROM 13)",
	)
	.await
}

async fn sql(fixture: &mut Fixture, sql: &str) -> Result<()> {
	sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
		.execute(&mut fixture.db)
		.await?;
	Ok(())
}

fn capture(fixture: &Fixture, messages: &[Value]) -> Result<()> {
	let records = messages
		.iter()
		.map(|message| spool::Record::encode(message, SystemTime::now()))
		.collect::<Result<Vec<_>>>()?;
	spool::Queue::open(fixture.root(), u64::MAX, 0)?.push_batch(&records)?;
	Ok(())
}

fn held(fixture: &Fixture) -> Result<Vec<(u64, String, String)>> {
	Ok(Ledger::open(fixture.root())?
		.held(1, i64::MAX as u64, 1_000)?
		.into_iter()
		.map(|held| {
			(
				held.sequence,
				held.classification,
				held.reason.unwrap_or_default(),
			)
		})
		.collect())
}

fn quarantined(fixture: &Fixture) -> Result<Vec<u64>> {
	let mut found: Vec<_> = spool::Reader::open(fixture.root())?
		.quarantined(1, i64::MAX as u64)?
		.into_iter()
		.collect();
	found.sort_unstable();
	Ok(found)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_refused_message_is_held_and_the_next_one_applies() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	refuse(&mut fixture).await?;
	capture(&fixture, &[good(2), poison(1), good(3)])?;
	fixture.drain().await?;
	assert_eq!(storage::ack(fixture.root())?, 3);
	let refused = held(&fixture)?;
	let [(2, classification, reason)] = refused.as_slice() else {
		anyhow::bail!("{refused:?}");
	};
	assert_eq!(classification, "rejected");
	assert!(reason.contains("refuse"), "{reason}");
	assert_eq!(quarantined(&fixture)?, [2]);
	assert_eq!(fixture.count(SYSTEMS).await?, 2);

	// A restart continues after the refused message.
	capture(&fixture, &[good(4)])?;
	fixture.drain().await?;
	assert_eq!(storage::ack(fixture.root())?, 4);
	assert_eq!(held(&fixture)?, refused);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn messages_that_cannot_be_read_do_not_stop_the_worker() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let mut unreadable = good(1);
	unreadable["message"]["StarPos"] = json!([0, 0, 5e60]);
	// A run longer than the guard allows for refusals.
	let run = MAX_RUN as usize + 1;
	let mut messages = vec![unreadable; run];
	messages.push(good(1));
	capture(&fixture, &messages)?;
	fixture.drain().await?;
	assert_eq!(storage::ack(fixture.root())?, messages.len() as u64);
	let held = held(&fixture)?;
	assert_eq!(held.len(), run);
	assert!(held.iter().all(|(_, kind, _)| kind == "rejected"));
	assert_eq!(fixture.count(SYSTEMS).await?, 1);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_fault_outside_the_message_stops_the_worker_without_recording_it() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	sql(
		&mut fixture,
		"CREATE FUNCTION public.raise_full() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN RAISE EXCEPTION 'disk full' USING ERRCODE = '53100'; END $$",
	)
	.await?;
	capture(&fixture, &[good(1)])?;
	fixture.drain().await?;
	for (number, sqlstate, before, after) in [
		(
			2,
			"42P01",
			"ALTER TABLE galaxy.system RENAME TO away",
			"ALTER TABLE galaxy.away RENAME TO system",
		),
		(
			3,
			"53100",
			"CREATE TRIGGER fault BEFORE INSERT ON galaxy.system
				FOR EACH ROW EXECUTE FUNCTION public.raise_full()",
			"DROP TRIGGER fault ON galaxy.system",
		),
	] {
		capture(&fixture, &[good(number)])?;
		sql(&mut fixture, before).await?;
		let error = fixture.drain().await.expect_err(sqlstate);
		let code = error
			.chain()
			.filter_map(|cause| cause.downcast_ref::<sqlx::Error>())
			.find_map(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code);
		assert_eq!(code.as_deref(), Some(sqlstate), "{error:#}");
		assert_eq!(storage::ack(fixture.root())?, number - 1, "{sqlstate}");
		assert_eq!(held(&fixture)?, [], "{sqlstate}");
		assert_eq!(quarantined(&fixture)?, [0_u64; 0], "{sqlstate}");

		sql(&mut fixture, after).await?;
		fixture.drain().await?;
		assert_eq!(storage::ack(fixture.root())?, number, "{sqlstate}");
	}
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_database_that_refuses_everything_stops_the_worker_before_the_run() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	refuse(&mut fixture).await?;
	let run = u64::from(MAX_RUN);
	capture(&fixture, &[good(1), good(2)])?;
	fixture.drain().await?;
	// Messages the database is not asked about do not end the run.
	let mut messages = Vec::new();
	for number in 3..run + 10 {
		messages.extend([poison(number), envelope("unheard-of/1", &json!({}))]);
	}
	let last = 2 + messages.len() as u64;
	capture(&fixture, &messages)?;
	for _ in 0..2 {
		let error = format!("{:#}", fixture.drain().await.expect_err("guard"));
		assert!(
			error.contains(&format!("refused {run} messages")),
			"{error}"
		);
		assert!(error.contains("after sequence 2."), "{error}");
		assert_eq!(storage::ack(fixture.root())?, 2);
		assert_eq!(held(&fixture)?, []);
	}
	sql(
		&mut fixture,
		"ALTER TABLE galaxy.system DROP CONSTRAINT refuse",
	)
	.await?;
	fixture.drain().await?;
	assert_eq!(storage::ack(fixture.root())?, last);
	assert!(
		held(&fixture)?
			.iter()
			.all(|(_, kind, _)| kind == "unsupported_schema")
	);
	drop(fixture);

	// Shorter runs with an accepted message in between are data faults.
	let mut fixture = Fixture::start(&pg).await?;
	refuse(&mut fixture).await?;
	let mut messages: Vec<_> = (1..run).map(poison).collect();
	messages.push(good(5_000));
	messages.extend((1..run).map(poison));
	capture(&fixture, &messages)?;
	fixture.drain().await?;
	assert_eq!(storage::ack(fixture.root())?, messages.len() as u64);
	let refused = held(&fixture)?;
	assert_eq!(refused.len(), messages.len() - 1);

	// They do not add up to a run when they are read again.
	fixture.work(Some(1), Patience::standard()).await?;
	assert_eq!(storage::ack(fixture.root())?, messages.len() as u64);
	assert_eq!(held(&fixture)?, refused);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_nested_schema_reference_does_not_reach_the_stored_report() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let fixture = Fixture::start(&pg).await?;
	let mut message = good(1);
	let nested = format!("{}1{}", "[".repeat(120), "]".repeat(120));
	message["$schemaRef"] = serde_json::from_str(&nested)?;
	capture(&fixture, &[message])?;
	fixture.drain().await?;
	let state: Value = storage::load(&fixture.root().join("worker-state.json"))?;
	assert_eq!(state["processed_through"], 1);
	assert_eq!(state["last_outcome"]["schema"], Value::Null);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn the_ack_waits_for_the_end_of_a_run_of_refusals() -> Result<()> {
	fn entry(sequence: u64) -> Entry {
		Entry {
			sequence,
			schema: None,
			event: None,
			classification: Classification::Rejected,
			reason: None,
			bytes: 1,
			captured_at: 0,
			checksum: [0; 32],
		}
	}
	let mut pg = IsolatedPostgres::start().await?;
	let fixture = Fixture::start(&pg).await?;
	let mut db = database::connect_asynchronous(Some(&fixture.url)).await?;
	let policy = checkpoint::Policy {
		records: 1,
		interval: Duration::from_secs(3_600),
	};
	let mut patience = Patience::standard();
	let mut checkpoint = checkpoint::Worker::open(fixture.root(), "scope".into(), 0, policy)?;
	let ignored = json!({"report": {"report": {"ignored": true}}});
	let refused = json!({"sqlstate": "22P05", "error": "refused"});
	let accepted = json!({"report": {"report": {"ignored": false}}});
	let mut sequence = 0;
	for (report, durable) in [
		(&ignored, 1),
		(&refused, 1),
		(&ignored, 1),
		(&refused, 1),
		(&accepted, 5),
		(&refused, 5),
	] {
		sequence += 1;
		checkpoint
			.watch_refusals(&mut db, &mut patience, report)
			.await?;
		checkpoint.completed(entry(sequence), report.clone())?;
		checkpoint.publish_if_due(&mut db, &mut patience).await?;
		// An interrupted worker publishes unconditionally.
		checkpoint.publish(&mut db, &mut patience).await?;
		assert_eq!(storage::ack(fixture.root())?, durable, "after {sequence}");
	}
	// Other messages do not hold the ACK back without end.
	for _ in 1..MAX_HELD_BACK {
		assert_eq!(checkpoint.durable(), 5);
		sequence += 1;
		checkpoint.completed(entry(sequence), ignored.clone())?;
		checkpoint.publish_if_due(&mut db, &mut patience).await?;
	}
	assert_eq!(checkpoint.durable(), sequence);
	drop(db);
	drop(fixture);
	pg.stop().await
}

/// Refuse each of `steps` `times` times, from the second refused message on.
fn refusing_in_a_run(steps: &'static [Step], times: u32) -> Gate {
	let rejected = AtomicU32::new(0);
	let left: Vec<_> = steps.iter().map(|_| AtomicU32::new(times)).collect();
	Gate::new(move |step| {
		if step == Step::Rejected {
			rejected.fetch_add(1, Relaxed);
		}
		let due = steps.iter().zip(&left).any(|(due, left)| {
			*due == step
				&& rejected.load(Relaxed) >= 2
				&& left
					.try_update(Relaxed, Relaxed, |left| left.checked_sub(1))
					.is_ok()
		});
		if due {
			return Err(std::io::ErrorKind::PermissionDenied.into());
		}
		Ok(())
	})
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn refused_storage_never_records_an_undecided_run() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	refuse(&mut fixture).await?;
	capture(&fixture, &[good(1), good(2)])?;
	fixture.drain().await?;
	// The size of the second one ends a page, so that the worker reads during the run.
	let mut large = poison(10);
	large["message"]["padding"] = json!("x".repeat(crate::PAGE_BYTES));
	capture(&fixture, &[poison(9), large])?;
	let mut rest = Some([good(5), good(6)]);
	let hour = Duration::from_hours(1);
	let second = Duration::from_secs(1);
	let forever = || std::future::pending::<std::io::Result<()>>();
	let gone = |steps, times| {
		let mut patience = Patience::new(hour, forever()).looking_for_executable(|| true);
		patience.gate = refusing_in_a_run(steps, times);
		patience
	};
	let given_up = |steps| {
		let mut patience = Patience::new(second, forever());
		patience.gate = refusing_in_a_run(steps, u32::MAX);
		patience
	};
	let shutdown = {
		let in_run = Arc::new(tokio::sync::Notify::new());
		let signal = in_run.clone();
		let mut patience = Patience::new(hour, async move {
			signal.notified().await;
			Ok(())
		});
		let gate = refusing_in_a_run(&[Step::Read], u32::MAX);
		patience.gate = Gate::new(move |step| gate.pass(step).inspect_err(|_| in_run.notify_one()));
		patience
	};
	for (what, patience, message) in [
		(
			"executable gone at the end of the queue",
			gone(&[Step::Rejected], 2),
			"executable was removed",
		),
		("read", given_up(&[Step::Read]), "kept failing"),
		(
			"executable gone",
			gone(&[Step::Read], u32::MAX),
			"executable was removed",
		),
		("shutdown", shutdown, "interrupted"),
		("ledger lookup", given_up(&[Step::Outcomes]), "kept failing"),
		("quarantine", given_up(&[Step::Rejected]), "kept failing"),
		(
			"executable gone, but stored",
			gone(&[Step::Rejected], 2),
			"executable was removed",
		),
	] {
		let error = format!("{:#}", fixture.work(None, patience).await.expect_err(what));
		assert!(error.contains(message), "{what}: {error}");
		assert_eq!(storage::ack(fixture.root())?, 2, "{what}");
		assert_eq!(held(&fixture)?, [], "{what}");
		let ledger = Ledger::open(fixture.root())?;
		assert_eq!(ledger.unrecorded(1, 2)?, 0, "{what}");
		assert_eq!(ledger.unrecorded(3, 6)?, 4, "{what}");
		if let Some(rest) = rest.take() {
			capture(&fixture, &rest)?;
		}
	}

	// Storage that works again lets the run end with the next accepted message.
	let mut patience = Patience::new(hour, forever());
	patience.gate = refusing_in_a_run(&[Step::Read, Step::Rejected, Step::Outcomes, Step::Ack], 3);
	fixture.work(None, patience).await?;
	assert_eq!(storage::ack(fixture.root())?, 6);
	assert_eq!(Ledger::open(fixture.root())?.unrecorded(1, 6)?, 0);
	let held: Vec<_> = held(&fixture)?.into_iter().map(|held| held.0).collect();
	assert_eq!(held, [3, 4]);
	assert_eq!(quarantined(&fixture)?, [3, 4]);
	assert_eq!(fixture.count(SYSTEMS).await?, 4);
	drop(fixture);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn retry_rejected_passes_over_a_file_the_database_refuses() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	refuse(&mut fixture).await?;
	let rejected = fixture.root().join("rejected");
	fs::create_dir_all(&rejected)?;
	let mut unreadable = good(3);
	unreadable["message"]["StarPos"] = json!([0, 0, 1e7]);
	let files = [
		("a", poison(1), false),
		("b", good(2), true),
		("c", unreadable, false),
		("d", good(4), true),
	];
	for (name, message, _) in &files {
		let file = fs::File::create(rejected.join(name).with_extension("zlib"))?;
		let mut encoder = flate2::write::ZlibEncoder::new(file, flate2::Compression::fast());
		encoder.write_all(&serde_json::to_vec(message)?)?;
		encoder.finish()?;
	}
	retry_rejected(fixture.root(), Some(&fixture.url), 65_536, &fixture.guard).await?;
	for (name, _, projected) in files {
		let receipt = rejected.join(name).with_extension("projected.json");
		assert_eq!(receipt.exists(), projected, "{name}");
	}
	drop(fixture);
	pg.stop().await
}
