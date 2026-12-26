use super::*;

#[test]
fn write_timing_buckets_and_percentiles() {
	let mut histogram = Histogram::default();
	for micros in [0, 1, 2, 3, 4, 7, 8, 900] {
		histogram.add(Duration::from_micros(micros), 2, micros == 900);
	}
	assert_eq!(&histogram.histogram[..5], &[1, 1, 2, 2, 1]);
	assert_eq!(histogram.histogram[10], 1);
	assert_eq!(histogram.percentile(50), 3);
	assert_eq!(histogram.percentile(95), 900);
	assert_eq!(histogram.rows, 16);
	assert_eq!(histogram.errors, 1);
	histogram.add(Duration::from_secs(10_000), 0, false);
	assert_eq!(histogram.histogram[31], 1);
	assert_eq!(histogram.percentile(95), 10_000_000_000);
}

#[test]
fn write_timing_rollover_and_bounds() {
	let now = Instant::now();
	let mut recorder = Recorder::new(now, 119);
	assert!(recorder.advance(now + Duration::from_millis(999)).is_none());
	let phase = Phase::Apply as usize;
	for _ in 0..100_000 {
		recorder.active.phases[phase].add(Duration::from_micros(3), 1, false);
	}
	let window = recorder.advance(now + Duration::from_secs(1)).unwrap();
	assert_eq!(window.start, 60);
	assert_eq!(window.phases[phase].count, 100_000);
	assert_eq!(recorder.active.start, 120);
	assert_eq!(recorder.active.phases[phase].count, 0);
	assert!(recorder.advance(now + Duration::from_secs(600)).is_none());
	assert_eq!(std::mem::size_of::<Histogram>(), 168);
	assert!(std::mem::size_of::<Window>() <= 4608);
	let (send, _recv) = mpsc::channel(QUEUED_WINDOWS);
	for _ in 0..QUEUED_WINDOWS {
		send.try_send(Window::default()).ok().unwrap();
	}
	assert!(matches!(
		send.try_send(window),
		Err(mpsc::error::TrySendError::Full(_))
	));
}

#[test]
fn write_timing_backoff_is_capped() {
	let mut now = Instant::now();
	let mut retry = Retry::default();
	for seconds in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600, 600] {
		let due = retry.failed(now);
		assert_eq!(due, now + Duration::from_secs(seconds));
		assert!(!retry.ready(due.checked_sub(Duration::from_millis(1)).unwrap()));
		assert!(retry.ready(due));
		now = due;
	}
	assert!(Retry::default().ready(now));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL test database"]
async fn write_timing_postgres_migration_retention_and_missing_table() -> Result<()> {
	#[cfg(unix)]
	let pg = edd_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	#[cfg(unix)]
	let database = pg.create_database().await?;
	#[cfg(not(unix))]
	let database = edd_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	let identity = || Identity {
		process: "test-process".into(),
		root: "/synthetic".into(),
		source_kind: "eddn",
		fence: None,
	};
	let start = chrono::Utc::now().timestamp().div_euclid(60) * 60 - 60;
	let window = || {
		let mut window = Window {
			start,
			..Window::default()
		};
		window.phases[Phase::Apply as usize].add(Duration::from_micros(10), 1, false);
		window
	};
	let error = flush(&mut db, &identity(), &window()).await.unwrap_err();
	assert_eq!(Cause::of(&error), Some(Cause::MissingTable));
	let (send, recv) = mpsc::channel(2);
	send.try_send(window()).ok().unwrap();
	tokio::time::timeout(
		WRITE_DEADLINE,
		publish(identity(), database.options().into(), recv, Arc::default()),
	)
	.await?;
	assert!(send.is_closed());

	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy::migrate(&mut db).await?;
	let installed: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.write_timing') IS NOT NULL")
			.fetch_one(&mut db)
			.await?;
	assert!(installed);
	let (send, recv) = mpsc::channel(2);
	send.try_send(window()).ok().unwrap();
	drop(send);
	publish(identity(), database.options().into(), recv, Arc::default()).await;
	let row: (i64, i64, i64, i64, i64, Vec<i64>) = sqlx::query_as(
		"SELECT count, rows, p50_micros, p95_micros, max_micros, histogram FROM edda_galaxy.write_timing",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!((row.0, row.1, row.2, row.3, row.4), (1, 1, 10, 10, 10));
	assert_eq!(row.5.len(), 32);
	assert_eq!(row.5[4], 1);
	assert!(
		sqlx::query("UPDATE edda_galaxy.write_timing SET histogram=ARRAY[1]")
			.execute(&mut db)
			.await
			.is_err()
	);
	sqlx::query(
		"INSERT INTO edda_galaxy.write_timing
		SELECT window_start - interval '8 days', window_end - interval '8 days',
			i::text, root, source_kind, phase, count, rows, total_micros, max_micros,
			p50_micros, p95_micros, errors, histogram
		FROM edda_galaxy.write_timing CROSS JOIN generate_series(1, 501) i",
	)
	.execute(&mut db)
	.await?;
	flush(&mut db, &identity(), &window()).await?;
	let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.write_timing")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(remaining, 2);
	flush(&mut db, &identity(), &window()).await?;
	let counts: Vec<i64> = sqlx::query_scalar("SELECT count FROM edda_galaxy.write_timing")
		.fetch_all(&mut db)
		.await?;
	assert_eq!(counts, [1]);
	sqlx::query("ALTER TABLE edda_galaxy.write_timing ADD COLUMN drift text")
		.execute(&mut db)
		.await?;
	assert!(
		edd_galaxy::migrate(&mut db)
			.await
			.unwrap_err()
			.to_string()
			.contains("schema drift")
	);
	Ok(())
}
