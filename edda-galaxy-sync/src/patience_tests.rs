//! The worker and the budget monitor against storage that refuses them.
use super::*;
use edda_eddn::retry::Gate;
use std::{collections::HashMap, sync::Mutex};

#[test]
fn the_worker_reads_listener_status_with_and_without_storage_fields() -> Result<()> {
	let d = tempfile::tempdir()?;
	let path = d.path().join("listener.json");
	let old = json!({"connected":true,"channel_depth_bytes":0,"dropped":0,"updated_at":"2026-10-31T00:00:00Z"});
	let mut new = old.clone();
	for (field, value) in [
		("queue_bytes", json!(10)),
		("spool_bytes", json!(5)),
		("storage_retries", json!(3)),
		("storage_retrying_since", Value::Null),
		("last_storage_error", json!("committing a batch: busy")),
		("last_storage_error_at", json!("2026-10-31T00:00:00Z")),
	] {
		new[field] = value;
	}
	for status in [old, new] {
		atomic(&path, &status)?;
		assert_eq!(eddn_status::read_listener(&path), Some(status));
	}
	Ok(())
}

#[test]
fn budget_inputs_fail_for_now_and_refusals_are_final() {
	for error in [
		anyhow::Error::from(std::io::Error::from_raw_os_error(libc::EPERM)).context("statvfs"),
		std::io::Error::new(std::io::ErrorKind::TimedOut, "audit").into(),
		sqlx::Error::Io(std::io::ErrorKind::ConnectionRefused.into()).into(),
	] {
		assert!(budget::unreadable_for_now(&error), "{error:#}");
	}
	for error in [
		anyhow::anyhow!("RESOURCE STOP: combined storage budget refused"),
		sqlx::Error::RowNotFound.into(),
		std::io::Error::from(std::io::ErrorKind::NotFound).into(),
	] {
		assert!(!budget::unreadable_for_now(&error), "{error:#}");
	}
}

/// Capture admitted by a disk floor whose volume cannot be inspected for a
/// while. A privileged user is never refused, which weakens the test only.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_free_space_check_does_not_end_capture_but_a_low_floor_does() -> Result<()> {
	use std::os::unix::fs::PermissionsExt;
	let d = tempfile::tempdir()?;
	let root = d.path().join("spool");
	let closed = d.path().join("closed");
	let volume = closed.join("volume");
	fs::create_dir_all(&root)?;
	fs::create_dir_all(&volume)?;
	let floor = |reserve: u64| {
		atomic(
			&root.join(CONFIG_FILE),
			&json!({"ceiling_bytes":null,"disk_floor":{"database_volume":volume,"reserve_bytes":reserve}}),
		)
	};
	let mode = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode));
	floor(1)?;
	// Refused at start-up and again while capture runs.
	mode(0)?;
	let reader = async {
		mode(0)?;
		tokio::time::sleep(Duration::from_millis(300)).await;
		mode(0o700)?;
		tokio::time::sleep(Duration::from_millis(300)).await;
		floor(u64::MAX)?;
		std::future::pending::<Result<()>>().await
	};
	let capture = budgeted_capture(
		&root,
		None,
		Duration::from_millis(10),
		Duration::from_secs(60),
		reader,
	);
	let reopen = async {
		tokio::time::sleep(Duration::from_millis(200)).await;
		mode(0o700)
	};
	let (result, reopened) = tokio::time::timeout(Duration::from_secs(30), async {
		tokio::join!(capture, reopen)
	})
	.await?;
	reopened?;
	let error = format!("{:#}", result.unwrap_err());
	assert!(error.contains("RESOURCE STOP"), "{error}");
	Ok(())
}

/// Refuses chosen steps the first few times they are reached.
fn refusing(steps: &[(Step, u64)]) -> (Gate, Arc<Mutex<HashMap<Step, u64>>>) {
	let left: Arc<Mutex<HashMap<_, _>>> = Arc::new(Mutex::new(steps.iter().copied().collect()));
	let shared = left.clone();
	let gate = Gate::new(move |step| {
		if let Some(left) = shared.lock().unwrap().get_mut(&step)
			&& *left > 0
		{
			*left -= 1;
			return Err(std::io::ErrorKind::PermissionDenied.into());
		}
		Ok(())
	});
	(gate, left)
}

/// Owns its disposable database lifecycle; never reads `DATABASE_URL`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one owned database walks transient and lasting refusals"
)]
async fn worker_resumes_after_refusals_and_never_acknowledges_past_one() -> Result<()> {
	let pg = edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let database = pg.create_database().await?;
	let mut conn = database.connect().await?;
	let mut socket_url = reqwest::Url::parse("postgresql:///postgres")?;
	socket_url.set_path(database.name());
	socket_url
		.query_pairs_mut()
		.append_pair(
			"host",
			pg.socket_dir().to_str().context("fixture socket path")?,
		)
		.append_pair("port", &database.options().get_port().to_string())
		.append_pair("user", database.options().get_username());
	let url = Some(socket_url.to_string());
	edda_galaxy::migrate(&mut conn).await?;
	let d = tempfile::tempdir()?;
	let root = d.path();
	init(root)?;
	configure_scope(root, scope::Scope::All { all: true })?;
	let baseline = root.join("baseline.part");
	fs::write(&baseline, [])?;
	budget::configure(
		root,
		&budget::tests::anchor(1),
		vec![],
		0,
		Some(baseline),
		StorageLimit::default(),
	)?;
	let push = |range: std::ops::RangeInclusive<u32>| -> Result<()> {
		let mut queue = spool::Queue::open(root, u64::MAX, 0)?;
		for n in range {
			// The third message is rejected after its transaction started.
			let at = if n == 3 {
				"invalid".into()
			} else {
				format!("2026-10-31T00:00:{n:02}Z")
			};
			queue.push_batch(&[spool::Record::encode(
				&json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0"},"message":{"event":"FSDJump","timestamp":at,"StarSystem":format!("Fixture {n}"),"SystemAddress":n,"StarPos":[n,0,0]}}),
				std::time::SystemTime::now(),
			)?])?;
		}
		Ok(())
	};
	push(1..=6)?;
	let guard = ResourceGuard {
		no_skip_replays: false,
		root: root.into(),
		database_volume: None,
		reserve: 0,
		reporting: reporting::Config::new(None, None),
		fence: None,
		hosted: false,
	};
	let policy = checkpoint::Policy {
		records: 2,
		interval: Duration::from_secs(3_600),
	};
	let run = |gate: Gate, limit: Duration| {
		let mut patience = Patience::new(limit, std::future::pending());
		patience.gate = gate;
		worker(
			root,
			url.as_deref(),
			true,
			None,
			policy,
			None,
			&guard,
			patience,
		)
	};
	let evidence = sqlx::query_as::<_, (String, i64)>(
		"SELECT to_char(observed_at AT TIME ZONE 'UTC', 'SS'), refs
		FROM edda_galaxy.evidence ORDER BY observed_at",
	);

	let (gate, left) = refusing(&[
		(Step::Read, 3),
		(Step::Rejected, 3),
		(Step::Outcomes, 3),
		(Step::Ack, 3),
	]);
	run(gate, Duration::from_secs(60)).await?;
	assert!(left.lock().unwrap().values().all(|left| *left == 0));
	assert_eq!(storage::ack(root)?, 6);
	let rows = evidence.fetch_all(&mut conn).await?;
	assert_eq!(
		rows.iter().map(|(at, _)| at.as_str()).collect::<Vec<_>>(),
		["01", "02", "04", "05", "06"]
	);
	let ledger = edda_eddn::outcomes::Ledger::open(root)?;
	assert_eq!(ledger.unrecorded(1, 6)?, 0);
	assert_eq!(ledger.totals()?.counts["rejected"], 1);
	assert!(matches!(
		spool::Reader::open(root)?.summary(6)?,
		spool::QueueSummary::Sqlite {
			quarantine_records: 1,
			..
		}
	));

	// A lasting refusal stops the worker without acknowledging anything, and
	// keeps no transaction open meanwhile.
	push(7..=9)?;
	for step in [Step::Read, Step::Outcomes, Step::Ack] {
		let (gate, left) = refusing(&[(step, u64::MAX)]);
		let mut transactions = 0;
		let watch = async {
			loop {
				if left.lock().unwrap()[&step] < u64::MAX {
					transactions += sqlx::query_scalar::<_, i64>(
						"SELECT count(*) FROM pg_stat_activity
						WHERE pid <> pg_backend_pid() AND xact_start IS NOT NULL
							AND backend_type = 'client backend'",
					)
					.fetch_one(&mut conn)
					.await
					.expect("inspect transactions");
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
		};
		let error = tokio::select! {
			result = run(gate, Duration::from_secs(1)) => result.unwrap_err(),
			() = watch => unreachable!(),
		};
		assert!(format!("{error:#}").contains("kept failing"), "{error:#}");
		assert_eq!(transactions, 0, "{step:?}");
		assert_eq!(storage::ack(root)?, 6, "{step:?}");
		// The worker lock is free again.
		drop(lock(root, "worker.lock")?);
	}
	run(Gate::default(), Duration::from_secs(60)).await?;
	assert_eq!(storage::ack(root)?, 9);
	assert_eq!(ledger.unrecorded(1, 9)?, 0);

	// Without its executable, a refused worker finishes or drops the work at
	// hand and ends, however long it may wait otherwise.
	push(10..=12)?;
	for (refusals, ack) in [(u64::MAX, 9), (2, 11)] {
		let (gate, left) = refusing(&[(Step::Ack, refusals)]);
		let mut patience = Patience::new(Duration::from_hours(1), std::future::pending())
			.looking_for_executable(|| true);
		patience.gate = gate;
		let started = Instant::now();
		let error = worker(
			root,
			url.as_deref(),
			true,
			None,
			policy,
			None,
			&guard,
			patience,
		)
		.await
		.unwrap_err();
		assert!(format!("{error:#}").contains("running executable was removed"));
		assert!(started.elapsed() < Duration::from_secs(10));
		assert_eq!(storage::ack(root)?, ack);
		assert_eq!(ledger.unrecorded(1, ack)?, 0);
		assert_eq!(left.lock().unwrap()[&Step::Ack] == 0, refusals == 2);
	}
	run(Gate::default(), Duration::from_secs(60)).await?;
	assert_eq!(storage::ack(root)?, 12);
	assert_eq!(ledger.unrecorded(1, 12)?, 0);

	let held = lock(root, "worker.lock")?;
	let started = Instant::now();
	let error = run(Gate::default(), Duration::from_secs(60))
		.await
		.unwrap_err();
	assert!(format!("{error:#}").contains("held by another process"));
	assert!(started.elapsed() < Duration::from_secs(10));
	drop(held);

	// A write lock of this process that its connections cannot release ends
	// even an idle worker, long before capture gives up.
	let spool::Reader::Sqlite(stuck) = spool::Reader::open(root)? else {
		unreachable!()
	};
	stuck.execute_batch("BEGIN IMMEDIATE")?;
	let started = Instant::now();
	let error = worker(
		root,
		url.as_deref(),
		false,
		None,
		policy,
		Some(retention::Policy {
			age_seconds: retention::DEFAULT_AGE_SECONDS,
			quota_bytes: 1_000_000,
		}),
		&guard,
		Patience::new(Duration::from_hours(1), std::future::pending()),
	)
	.await
	.unwrap_err();
	assert!(format!("{error:#}").contains("holds a lock on the queue"));
	assert!(started.elapsed() < Duration::from_secs(10));
	Ok(())
}
