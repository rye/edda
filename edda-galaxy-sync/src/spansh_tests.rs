use super::*;
use crate::{
	download::{Artifact, VerifiedArtifact},
	storage::load,
	storage_limit::StorageLimit,
};
use serde_json::{Value, json};
use sqlx::postgres::PgConnectOptions;
use std::{
	fs,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
};

// Exercise transaction faults independently of background scheduling and disk speed.
const FAULT_WINDOW: Duration = Duration::from_secs(60);

struct Fixture {
	root: PathBuf,
	options: PgConnectOptions,
	scope: Scope,
	sample_interval: Duration,
	preparation: Preparation,
	skip_replays: bool,
	bound: usize,
	artifact: &'static str,
}

impl Fixture {
	fn checkpoint(&self) -> PathBuf {
		self.root.join("progress.json")
	}

	async fn run(
		&self,
		observer: impl FnMut(Phase, u64, bool, &AtomicBool) + Send + 'static,
	) -> Result<()> {
		self.run_with_stop(Arc::new(AtomicBool::new(false)), observer)
			.await
	}

	async fn run_with_stop(
		&self,
		stop: Arc<AtomicBool>,
		mut observer: impl FnMut(Phase, u64, bool, &AtomicBool) + Send + 'static,
	) -> Result<()> {
		let signal = Arc::clone(&stop);
		self.run_observed(
			stop,
			None,
			Box::new(move |sample| {
				if let Some((phase, _, rows, error)) = sample {
					observer(phase, rows, error, &signal);
				}
			}),
		)
		.await
	}

	async fn run_observed(
		&self,
		stop: Arc<AtomicBool>,
		fence: Option<crate::maintenance::Fence>,
		observer: Observer,
	) -> Result<()> {
		let progress = if self.checkpoint().exists() {
			load(&self.checkpoint())?
		} else {
			Progress {
				scope_hash: self.scope.id(),
				..Progress::default()
			}
		};
		let mut db =
			PgConnection::connect_with(&self.options.clone().application_name(WRITER)).await?;
		let pool = prefetch_pool(self.options.clone(), self.preparation);
		let mut budget = budget::Monitor::load(&self.root)?;
		budget.sample_interval = self.sample_interval;
		let config = reporting::Config::default();
		let mut reporting = reporting::Import::open(
			&self.root,
			None,
			config.clone(),
			"fixture".into(),
			0,
			None,
			&progress,
		)
		.await;
		let handle = Handle::current();
		let root = self.root.clone();
		let scope = self.scope.clone();
		let skip_replays = self.skip_replays;
		let bound = self.bound;
		let artifact = self.artifact;
		let preparation = self.preparation;
		tokio::task::spawn_blocking(move || {
			let (observer, parser_and_readers) = crate::write_timing::share(observer);
			observe_blocking(observer, || {
				let source = VerifiedArtifact::fixture(&root.join("source.json"))?;
				let limit = StorageLimit::load(&root)?;
				Import {
					preparation,
					timing: Timing {
						group: FAULT_WINDOW,
						checkpoint: FAULT_WINDOW,
						skip_replays,
					},
					source: &source,
					encoding: "raw",
					bound,
					scope: &scope,
					stop: &stop,
					artifact,
					coverage_artifact: None,
					checkpoint: CheckpointTarget::File(&root.join("progress.json")),
					limit: &limit,
					guard: &ResourceGuard {
						no_skip_replays: false,
						root: root.clone(),
						database_volume: None,
						reserve: 0,
						reporting: config,
						fence,
						hosted: false,
					},
				}
				.run(
					&handle,
					progress,
					(&mut db, pool),
					&mut budget,
					&mut reporting,
					parser_and_readers,
				)
			})
		})
		.await?
	}
}

async fn retained_tables(db: &mut PgConnection) -> Result<Vec<Value>> {
	let mut tables = Vec::new();
	for name in [
		"system_record_chunk",
		"system_record_location",
		"entity",
		"evidence",
	] {
		tables.push(
			sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
				"SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)), '[]') FROM edda_galaxy.{name} t"
			)))
			.fetch_one(&mut *db)
			.await?,
		);
	}
	Ok(tables)
}

fn system(n: usize) -> Value {
	json!({
		"id64": n, "name": format!("Fixture {n}"),
		"coords": {"x":0,"y":0,"z":0},
		"updateTime": "2026-10-30T00:00:00Z",
	})
}

fn configure_budget(root: &Path, margin: u64) -> Result<()> {
	let source = root.join("source.json");
	let bytes = fs::metadata(&source)?.len().max(65_536);
	budget::configure(
		root,
		&Artifact {
			url: "https://example.invalid/fixture.gz".into(),
			bytes,
			sha256: None,
			etag: "\"fixture\"".into(),
			encoding: "gzip".into(),
			kind: "full".into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::Utc::now(),
		},
		vec![],
		margin,
		Some(source),
		StorageLimit::default(),
	)
}

#[test]
fn parsed_chunks_are_checkpointed_only_after_commit_and_flush() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("progress.json");
	let mut checkpoint = Checkpoint::new(Progress::default(), crate::checkpoint::INTERVAL);
	let mut chunks = Chunks::new(Progress::default());
	let mut batches = Vec::new();
	let mut emit = |batch| {
		batches.push(batch);
		Ok(())
	};
	for n in 1..=128 {
		chunks.accept(
			n,
			crate::scope::Decision::Selected,
			json!({"id64": n}),
			String::new(),
			n,
			&mut emit,
		)?;
	}
	// Parsing and a simulated failed first transaction cannot advance the file.
	checkpoint.persist(&path)?;
	assert!(!path.exists());
	let mut batches = batches.into_iter();
	checkpoint.committed(batches.next().unwrap());
	checkpoint.persist(&path)?;
	assert_eq!(load::<Progress>(&path)?.ordinal, 64);
	checkpoint.committed(batches.next().unwrap());
	// Final flush can publish a committed suffix before another interval is due.
	assert_eq!(load::<Progress>(&path)?.ordinal, 64);
	checkpoint.persist(&path)?;
	assert_eq!(load::<Progress>(&path)?.ordinal, 128);
	Ok(())
}

#[test]
fn galaxy_wide_parser_admits_distant_systems_and_defers_unlocated_ones() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let source = dir.path().join("source.json");
	fs::write(
		&source,
		br#"[{"id64":1,"name":"Unlocated","stations":[{"updateTime":"2026-12-12 21:59:00"}]},{"id64":2,"name":"Distant","coords":{"x":50000,"y":0,"z":0},"date":"2026-12-11T20:00:00Z"}]"#,
	)?;
	let source = VerifiedArtifact::fixture(&source)?;
	let stop = AtomicBool::new(false);
	let guard = ResourceGuard {
		no_skip_replays: false,
		root: dir.path().into(),
		database_volume: None,
		reserve: 0,
		reporting: reporting::Config::default(),
		fence: None,
		hosted: false,
	};
	let (send, mut recv) = mpsc::channel(2);
	Import {
		timing: Timing::default(),
		preparation: Preparation::default(),
		source: &source,
		encoding: "raw",
		bound: 1024,
		scope: &Scope::All { all: true },
		stop: &stop,
		artifact: "fixture",
		coverage_artifact: None,
		checkpoint: CheckpointTarget::File(&dir.path().join("progress.json")),
		guard: &guard,
		limit: &StorageLimit::default(),
	}
	.parse(Progress::default(), &send)?;
	drop(send);
	let batch = recv.try_recv()?;
	assert_eq!(batch.values.len(), 1);
	assert_eq!(batch.values[0]["id64"], 2);
	let receipt = dir.path().join("receipt.json");
	crate::storage::atomic(&receipt, &batch.progress)?;
	let saved: Progress = crate::storage::load(&receipt)?;
	assert_eq!(
		saved.observed_data_cutoff,
		Some("2026-12-12T21:59:00Z".parse()?)
	);
	assert_eq!(saved.observation_scan_start, Some(1));
	assert_eq!(
		(
			batch.progress.selected,
			batch.progress.outside,
			batch.progress.deferred
		),
		(1, 0, 1)
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL Spansh rejection-count checkpoint proof"]
async fn checkpoint_counts_rejected_older_dump_fields() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let root = tempfile::tempdir()?;
	let fixture = Fixture {
		root: root.path().to_path_buf(),
		options: database.options(),
		sample_interval: FAULT_WINDOW,
		preparation: Preparation::default(),
		skip_replays: true,
		bound: 1024,
		artifact: "fixture",
		scope: Scope::Box {
			center_ly: [0.; 3],
			half_extent_ly: 500.,
		},
	};
	let mut old = system(7);
	old["date"] = json!("2026-10-30T00:00:00Z");
	let mut new = old.clone();
	new["name"] = json!("New");
	new["date"] = json!("2026-11-01T00:00:00Z");
	new["updateTime"] = new["date"].clone();
	edda_galaxy::ingest_spansh_chunk(&mut db, &[new], "new-dump").await?;
	fs::write(root.path().join("source.json"), serde_json::to_vec(&[old])?)?;
	configure_budget(root.path(), 0)?;

	fixture.run(|_, _, _, _| {}).await?;
	let progress: Progress = load(&fixture.checkpoint())?;
	assert!(progress.complete);
	assert_eq!(progress.dropped_older_fields, 7);
	assert_eq!(progress.skipped_future_patches, 0);
	pg.stop().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL Spansh transaction/checkpoint proof"]
async fn group_rollback_retry_stop_and_checkpoint_replay() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	prove_group_recovery(database.connect().await?, database.options()).await?;
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit throwaway database on a running local PostgreSQL instance"]
async fn group_recovery_on_disposable_local_database() -> Result<()> {
	let database = edda_test_support::TestDatabase::create().await?;
	prove_group_recovery(database.connect().await?, database.options()).await
}

#[expect(
	clippy::too_many_lines,
	reason = "one disposable database proves rollback, retry, interruption, and replay in order"
)]
async fn prove_group_recovery(mut db: PgConnection, options: PgConnectOptions) -> Result<()> {
	edda_galaxy::migrate(&mut db).await?;
	let root = tempfile::tempdir()?;
	let mut fixture = Fixture {
		root: root.path().to_path_buf(),
		options,
		sample_interval: FAULT_WINDOW,
		preparation: Preparation::default(),
		skip_replays: true,
		bound: 1024,
		artifact: "fixture",
		scope: Scope::Box {
			center_ly: [0.; 3],
			half_extent_ly: 500.,
		},
	};
	let mut systems: Vec<_> = (1..=200).map(system).collect();
	systems[65]["date"] = json!("2198-01-01T00:00:00Z");
	systems.push(json!({"coords": {"x":501,"y":0,"z":0}}));
	systems.push(json!({}));
	fs::write(
		root.path().join("source.json"),
		serde_json::to_vec(&systems)?,
	)?;
	configure_budget(root.path(), 0)?;

	// Fail the second chunk after the first chunk has released its savepoint.
	let empty = retained_tables(&mut db).await?;
	sqlx::query("ALTER TABLE edda_galaxy.system_record_location ADD CONSTRAINT reject_fixture_address CHECK (address <> '65')")
		.execute(&mut db)
		.await?;
	let writes = Arc::new(AtomicUsize::new(0));
	let seen = Arc::clone(&writes);
	let prepared = Arc::new(AtomicUsize::new(0));
	let observed_prepare = Arc::clone(&prepared);
	let error = fixture
		.run(move |phase, _, error, _| {
			if matches!(phase, Phase::Prepare) && !error {
				observed_prepare.fetch_add(1, Ordering::Relaxed);
			}
			if matches!(phase, Phase::ChunkWrite) && !error {
				seen.fetch_add(1, Ordering::Relaxed);
			}
		})
		.await
		.unwrap_err();
	assert_eq!(
		error
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("23514")
	);
	assert_eq!(writes.load(Ordering::Relaxed), 1);
	assert_eq!(prepared.load(Ordering::Relaxed), 2);
	assert!(!fixture.checkpoint().exists());
	assert_eq!(retained_tables(&mut db).await?, empty);
	sqlx::query(
		"ALTER TABLE edda_galaxy.system_record_location DROP CONSTRAINT reject_fixture_address",
	)
	.execute(&mut db)
	.await?;

	// Signal stop while the first chunk is inside the outer transaction.
	let error = fixture
		.run(|phase, _, error, stop| {
			if matches!(phase, Phase::RecordLocation) && !error {
				stop.store(true, Ordering::Relaxed);
			}
		})
		.await
		.unwrap_err();
	assert!(crate::import_interrupted(&error));
	let stopped: Progress = load(&fixture.checkpoint())?;
	assert_eq!(
		(stopped.ordinal, stopped.selected, stopped.complete),
		(64, 64, false)
	);
	assert_eq!(
		retained_tables(&mut db).await?[1].as_array().unwrap().len(),
		64
	);

	// Use the released checkpoint layout to resume, then fail its next atomic
	// publication after the outer transaction has committed.
	let released = format!(
		r#"{{"scope_hash":"{}","selected":64,"deferred":0,"outside":0,"skipped_future_patches":0,"ordinal":64,"complete":false}}"#,
		fixture.scope.id()
	);
	fs::write(fixture.checkpoint(), &released)?;
	fs::create_dir(fixture.checkpoint().with_extension("tmp"))?;
	// PostgreSQL sequences survive rollback. Raise 40001 once on the second
	// new chunk so that the first new chunk must be replayed as well.
	sqlx::raw_sql(
		"
		CREATE SEQUENCE public.spansh_retry;
		CREATE FUNCTION public.fail_spansh_once() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN
			IF NEW.address = '129' AND nextval('public.spansh_retry') = 1 THEN
				RAISE EXCEPTION 'fixture serialization failure' USING ERRCODE = '40001';
			END IF;
			RETURN NEW;
		END $$;
		CREATE TRIGGER spansh_retry BEFORE INSERT ON edda_galaxy.system_record_location
			FOR EACH ROW EXECUTE FUNCTION public.fail_spansh_once();
	",
	)
	.execute(&mut db)
	.await?;
	let writes = Arc::new(AtomicUsize::new(0));
	let timed_rows = Arc::new(AtomicUsize::new(0));
	let seen = Arc::clone(&writes);
	let rows_seen = Arc::clone(&timed_rows);
	let error = fixture
		.run(move |phase, rows, error, _| {
			if matches!(phase, Phase::ChunkWrite) && !error {
				seen.fetch_add(1, Ordering::Relaxed);
				rows_seen.fetch_add(
					usize::try_from(rows).expect("bounded fixture row count"),
					Ordering::Relaxed,
				);
			}
		})
		.await
		.unwrap_err();
	assert!(
		error.downcast_ref::<std::io::Error>().is_some(),
		"{error:#}"
	);
	assert_eq!(writes.load(Ordering::Relaxed), 4);
	assert_eq!(timed_rows.load(Ordering::Relaxed), 136);
	assert_eq!(fs::read_to_string(fixture.checkpoint())?, released);
	let committed = retained_tables(&mut db).await?;
	assert_eq!(committed[1].as_array().unwrap().len(), 200);
	fs::remove_dir(fixture.checkpoint().with_extension("tmp"))?;

	fixture.run(|_, _, _, _| {}).await?;
	let mut resumed: Progress = load(&fixture.checkpoint())?;
	assert_eq!(
		(
			resumed.ordinal,
			resumed.selected,
			resumed.outside,
			resumed.deferred,
			resumed.skipped_future_patches,
			resumed.complete
		),
		(202, 200, 1, 1, 1, true)
	);
	assert_eq!(retained_tables(&mut db).await?, committed);

	// Expire the budget while the first chunk is writing. Its transaction
	// commits before the refused audit, and the next chunk remains unwritten.
	resumed.complete = false;
	atomic(&fixture.checkpoint(), &resumed)?;
	systems.extend((203..=400).map(system));
	fs::write(
		root.path().join("source.json"),
		serde_json::to_vec(&systems)?,
	)?;
	fixture.sample_interval = Duration::from_millis(200);
	let fixture_root = root.path().to_path_buf();
	let mut refused = false;
	let error = fixture
		.run(move |phase, _, _, _| {
			if matches!(phase, Phase::RecordLocation) && !refused {
				configure_budget(&fixture_root, u64::MAX / 2).unwrap();
				thread::sleep(Duration::from_millis(225));
				refused = true;
			}
		})
		.await
		.unwrap_err();
	assert!(is_clean_import_stop(&error), "{error:#}");
	let stopped: Progress = load(&fixture.checkpoint())?;
	assert_eq!(
		(
			stopped.ordinal,
			stopped.selected,
			stopped.skipped_future_patches
		),
		(266, 264, 1)
	);
	assert_eq!(
		retained_tables(&mut db).await?[1].as_array().unwrap().len(),
		264
	);

	// A malformed tail still lets the writer drain the complete queued chunks.
	configure_budget(root.path(), 0)?;
	let mut malformed = serde_json::to_vec(&systems)?;
	assert_eq!(malformed.pop(), Some(b']'));
	malformed.extend_from_slice(b",{");
	fs::write(root.path().join("source.json"), malformed)?;
	let error = fixture.run(|_, _, _, _| {}).await.unwrap_err();
	assert!(error.to_string().contains("truncated object"), "{error:#}");
	let partial: Progress = load(&fixture.checkpoint())?;
	assert_eq!(
		(partial.ordinal, partial.selected, partial.complete),
		(394, 392, false)
	);
	assert_eq!(
		retained_tables(&mut db).await?[1].as_array().unwrap().len(),
		392
	);
	db.close().await?;
	Ok(())
}

#[tokio::test]
async fn checkpoint_waits_for_the_first_preparation_and_commit() -> Result<()> {
	fn batch(ordinal: u64) -> Batch {
		Batch {
			progress: Progress {
				ordinal,
				..Progress::default()
			},
			input_bytes: ordinal,
			values: vec![json!({"id64": ordinal})].into(),
			digests: Arc::default(),
		}
	}
	let (ordered, queue) = mpsc::channel(2);
	let (release, wait) = tokio::sync::oneshot::channel();
	let first = tokio::spawn(async move {
		wait.await.unwrap();
		panic!("injected preparation panic");
	});
	ordered
		.send(PreparingBatch {
			batch: batch(64),
			job: Some(first),
			source: None,
		})
		.await?;
	let second = tokio::spawn(async {
		(
			Duration::ZERO,
			Err(anyhow::anyhow!("injected preparation error")),
		)
	});
	while !second.is_finished() {
		tokio::task::yield_now().await;
	}
	ordered
		.send(PreparingBatch {
			batch: batch(128),
			job: Some(second),
			source: None,
		})
		.await?;
	drop(ordered);
	let mut ordered = OrderedPreparation {
		queue,
		head: None,
		warned: false,
		_readers: watch::channel(()).0,
	};
	let mut checkpoint = Checkpoint::new(Progress::default(), FAULT_WINDOW);
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("progress.json");

	assert!(timeout(Duration::ZERO, ordered.recv()).await.is_err());
	checkpoint.persist(&path)?;
	assert!(!path.exists());

	release.send(()).unwrap();
	let first = ordered.recv().await.unwrap();
	let second = ordered.recv().await.unwrap();
	assert!(first.prepared.is_none() && second.prepared.is_none());
	let (first, second) = (first.batch, second.batch);
	checkpoint.persist(&path)?;
	assert!(!path.exists());
	assert_eq!((first.progress.ordinal, second.progress.ordinal), (64, 128));

	checkpoint.committed(first);
	checkpoint.persist(&path)?;
	assert_eq!(load::<Progress>(&path)?.ordinal, 64);
	checkpoint.committed(second);
	checkpoint.persist(&path)?;
	assert_eq!(load::<Progress>(&path)?.ordinal, 128);
	assert!(ordered.recv().await.is_none());
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL busy preparation pool proof"]
async fn busy_preparation_pool_preserves_unprepared_batches() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let settings = Preparation {
		workers: 2,
		deadline: Duration::from_millis(1500),
		..Preparation::default()
	};
	let pool = prefetch_pool(database.options(), settings);
	let first_reader = pool.acquire().await?;
	let second_reader = pool.acquire().await?;
	let (send, parsed) = mpsc::channel(1);
	send.send(Batch {
		progress: Progress {
			ordinal: 1,
			..Progress::default()
		},
		input_bytes: 1,
		values: vec![system(1)].into(),
		digests: Arc::default(),
	})
	.await?;

	let (ordered, queue) = mpsc::channel(1);
	let (readers, writer) = watch::channel(());
	let mut recv = OrderedPreparation {
		queue,
		head: None,
		warned: false,
		_readers: readers,
	};
	let counts = Arc::new(std::sync::Mutex::new((0, 0)));
	let observed = Arc::clone(&counts);
	let epoch = Arc::new(AtomicU64::new(0));
	let ((), batch) = tokio::join!(
		prepare_queue(
			parsed,
			ordered,
			pool,
			"fixture",
			settings,
			(Box::new(|_| {}), writer, false, epoch)
		),
		edda_galaxy::write_timing::observe(
			Box::new(move |sample| {
				if let Some((phase, _, _, error)) = sample {
					let mut counts = observed.lock().unwrap();
					match phase {
						Phase::Prepare if error => counts.0 += 1,
						Phase::PrepareWait => counts.1 += 1,
						_ => {}
					}
				}
			}),
			async {
				let first = timeout(Duration::from_secs(10), recv.recv())
					.await?
					.unwrap();
				send.send(Batch {
					progress: Progress {
						ordinal: 2,
						..Progress::default()
					},
					input_bytes: 2,
					values: vec![system(2)].into(),
					digests: Arc::default(),
				})
				.await?;
				drop(send);
				let second = timeout(Duration::from_secs(10), recv.recv())
					.await?
					.unwrap();
				assert!(second.prepared.is_none());
				Ok::<_, anyhow::Error>(first)
			}
		)
	);
	let batch = batch?;
	assert!(batch.prepared.is_none());
	assert_eq!(*counts.lock().unwrap(), (1, 1));
	assert_eq!(batch.batch.progress.ordinal, 1);
	drop((first_reader, second_reader, db));
	pg.stop().await
}

// A rolling dump spans two batches: 64 systems and then one.
const DEADLINE_SYSTEMS: usize = 65;
const WRITER: &str = "spansh-fixture-writer";

fn deadline_fixture(
	root: &Path,
	database: &edda_test_support::IsolatedDatabase,
) -> Result<Fixture> {
	let systems: Vec<_> = (7..7 + DEADLINE_SYSTEMS).map(system).collect();
	fs::write(root.join("source.json"), serde_json::to_vec(&systems)?)?;
	configure_budget(root, 0)?;
	// Admission must only inspect the filesystem while the table is locked.
	let budget_path = root.join(crate::storage_limit::CONFIG_FILE);
	let mut config: Value = load(&budget_path)?;
	config["ceiling_bytes"] = Value::Null;
	config["disk_floor"] = json!({"database_volume": root, "reserve_bytes": 1});
	crate::storage::atomic(&budget_path, &config)?;
	Ok(Fixture {
		root: root.to_path_buf(),
		// The cluster's short lock timeout would mask the reader deadline.
		options: database.options().options([("lock_timeout", "0")]),
		sample_interval: FAULT_WINDOW,
		preparation: Preparation::default(),
		skip_replays: false,
		bound: 1024,
		artifact: "fixture",
		scope: Scope::Box {
			center_ly: [0.; 3],
			half_extent_ly: 500.,
		},
	})
}

// Wait until a record membership lookup from the writer, or from a
// preparation reader, is blocked on the table lock.
async fn wait_for_blocked_lookup(probe: &mut PgConnection, writer: bool) -> Result<()> {
	timeout(Duration::from_secs(12), async {
		loop {
			let waiting: bool = sqlx::query_scalar(
				"SELECT EXISTS (SELECT FROM pg_stat_activity
				 WHERE datname=current_database() AND wait_event_type='Lock'
				 AND query LIKE 'SELECT address, chunk, ordinal FROM edda_galaxy.system_record_location%'
				 AND (application_name=$1)=$2)",
			)
			.bind(WRITER)
			.bind(writer)
			.fetch_one(&mut *probe)
			.await?;
			if waiting {
				return Ok(());
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await?
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL Spansh preparation deadline proof"]
async fn slow_preparation_and_unlocked_fallback() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut blocker = database.connect().await?;
	let mut probe = database.connect().await?;
	edda_galaxy::migrate(&mut blocker).await?;

	assert_shared_payload_read(&mut blocker).await?;

	for expires in [false, true] {
		let scratch = tempfile::tempdir()?;
		let mut fixture = deadline_fixture(scratch.path(), &database)?;
		if expires {
			fixture.preparation.deadline = Duration::from_secs(3);
		}
		let mut lock = blocker.begin().await?;
		sqlx::query("LOCK TABLE edda_galaxy.system_record_location IN ACCESS EXCLUSIVE MODE")
			.execute(&mut *lock)
			.await?;
		let (failures, fallbacks) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
		let (failed, retried) = (Arc::clone(&failures), Arc::clone(&fallbacks));
		let import = fixture.run(move |phase, _, error, _| match phase {
			Phase::Prepare if error => {
				failed.fetch_add(1, Ordering::Relaxed);
			}
			Phase::PrepareFallback => {
				retried.fetch_add(1, Ordering::Relaxed);
			}
			_ => {}
		});
		let release = async {
			if expires {
				// Every reader has expired once the writer retries the first batch.
				wait_for_blocked_lookup(&mut probe, true).await?;
				assert_eq!(failures.load(Ordering::Relaxed), 1);
				let free: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(3671360037)")
					.fetch_one(&mut probe)
					.await?;
				assert!(free, "fallback lookup held the record write lock");
				// Let a reader that started after the first one expire too.
				tokio::time::sleep(Duration::from_secs(1)).await;
			} else {
				wait_for_blocked_lookup(&mut probe, false).await?;
				// Exceed the previous five-second statement and reader limits.
				tokio::time::sleep(Duration::from_millis(5200)).await;
			}
			lock.commit().await?;
			Ok::<_, anyhow::Error>(())
		};
		let (imported, released) = tokio::join!(import, release);
		released?;
		imported?;
		let batches = if expires { 2 } else { 0 };
		// Each expired batch fails once and is retried once on the writer.
		assert_eq!(failures.load(Ordering::Relaxed), batches);
		assert_eq!(fallbacks.load(Ordering::Relaxed), batches);
		let progress: Progress = load(&fixture.checkpoint())?;
		assert!(progress.complete);
		assert_eq!(progress.selected, DEADLINE_SYSTEMS as u64);
	}
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL Spansh preparation stop proof"]
async fn stop_interrupts_slow_preparation() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut blocker = database.connect().await?;
	let mut probe = database.connect().await?;
	edda_galaxy::migrate(&mut blocker).await?;

	for retrying in [false, true] {
		let scratch = tempfile::tempdir()?;
		let mut fixture = deadline_fixture(scratch.path(), &database)?;
		if retrying {
			fixture.preparation.deadline = Duration::from_secs(3);
		}
		let mut lock = blocker.begin().await?;
		sqlx::query("LOCK TABLE edda_galaxy.system_record_location IN ACCESS EXCLUSIVE MODE")
			.execute(&mut *lock)
			.await?;
		let stop = Arc::new(AtomicBool::new(false));
		let import = async {
			let result = fixture
				.run_with_stop(Arc::clone(&stop), |_, _, _, _| {})
				.await;
			(result, Instant::now())
		};
		let signal = async {
			// Stop while a reader, or the writer's retry, waits on the lock.
			wait_for_blocked_lookup(&mut probe, retrying).await?;
			stop.store(true, std::sync::atomic::Ordering::Relaxed);
			Ok::<_, anyhow::Error>(Instant::now())
		};
		let ((result, returned), signaled) = tokio::join!(import, signal);
		let waited = returned.duration_since(signaled?);
		let error = result.expect_err("stopped import completed");
		assert!(is_clean_import_stop(&error), "{error:#}");
		// Neither the 30-second reader deadline nor the retry delays shutdown.
		assert!(waited < Duration::from_secs(2), "stop took {waited:?}");
		lock.commit().await?;
		// No batch committed, so no checkpoint was written.
		assert!(!fixture.checkpoint().exists());

		// The interrupted import resumes from its checkpoint.
		fixture.run(|_, _, _, _| {}).await?;
		let progress: Progress = load(&fixture.checkpoint())?;
		assert!(progress.complete);
		assert_eq!(progress.selected, DEADLINE_SYSTEMS as u64);
	}
	pg.stop().await
}

async fn assert_shared_payload_read(db: &mut PgConnection) -> Result<()> {
	// Both batches touch the same stored chunk. Each batch reports one
	// distinct chunk, but the shared payload is fetched and decoded once.
	edda_galaxy::ingest_spansh_chunk(db, &[system(7), system(8)], "seed").await?;
	let samples = Arc::new(Mutex::new(Vec::new()));
	let observed = Arc::clone(&samples);
	edda_galaxy::write_timing::observe(
		Box::new(move |sample| {
			if let Some((Phase::PreparePayload | Phase::PrepareChunks, _, rows, false)) = sample {
				observed.lock().unwrap().push(rows);
			}
		}),
		edda_galaxy::prepare_spansh_group(
			db,
			vec![vec![system(7)].into(), vec![system(8)].into()],
			"fixture",
		),
	)
	.await?;
	assert_eq!(*samples.lock().unwrap(), [1, 1, 1]);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL equivalence and statement proof"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture compares each retained state with replay filtering enabled and disabled"
)]
async fn exact_replay_preserves_rows_evidence_and_checkpoint() -> Result<()> {
	let systems: Vec<_> = (1..=128)
		.map(|n| {
			let mut value = system(n);
			value["date"] = json!("2026-10-30T00:00:00Z");
			value["timestamps"] = json!({"factions":"2026-10-29T23:30:00Z"});
			value
		})
		.collect();
	let original = serde_json::to_vec(&systems)?;
	let mut first = systems[..64].to_vec();
	first[0]["name"] = json!("New first system");
	first[0]["date"] = json!("2026-11-01T00:00:00Z");
	first[0]["updateTime"] = first[0]["date"].clone();
	first.extend_from_slice(&systems[..64]);
	let lookahead = serde_json::to_vec(&first)?;
	let mut repeated_member = system(999);
	repeated_member["bodies"] = json!([
		{"bodyId": 1, "name": "Older", "updateTime": "2026-10-30T00:00:00Z"},
		{"bodyId": 1, "name": "Newer", "updateTime": "2026-10-31T00:00:00Z"}
	]);
	let repeated_member = serde_json::to_vec(&[repeated_member])?;
	let mut overlap = systems;
	overlap[69]["population"] = json!(5);
	overlap[70]["name"] = json!("Changed system");
	overlap[70]["date"] = json!("2026-10-31T00:00:00Z");
	overlap[70]["updateTime"] = overlap[70]["date"].clone();
	let overlap = serde_json::to_vec(&overlap)?;
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let mut snapshots = Vec::new();
	for skip_replays in [false, true] {
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		// Use the same receipt time on both paths to compare all evidence columns.
		sqlx::query("ALTER TABLE edda_galaxy.evidence ALTER COLUMN received_at SET DEFAULT '2100-01-01 UTC'::timestamptz")
			.execute(&mut db)
			.await?;
		let root = tempfile::tempdir()?;
		let path = root.path().join("source.json");
		let mut fixture = Fixture {
			root: root.path().into(),
			options: database.options(),
			scope: Scope::All { all: true },
			sample_interval: FAULT_WINDOW,
			preparation: Preparation::default(),
			skip_replays,
			bound: 1024,
			artifact: "fixture",
		};
		fs::write(&path, &original)?;
		configure_budget(root.path(), 0)?;
		fixture.run(|_, _, _, _| {}).await?;
		let seed = retained_tables(&mut db).await?;
		let replay_cutoffs: Vec<String> = sqlx::query_scalar(
			"SELECT source_batch[3] FROM edda_galaxy.system_record_location WHERE source_batch IS NOT NULL ORDER BY address",
		)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(replay_cutoffs, ["2026-10-30T00:00:00.000000000Z"; 2]);
		if skip_replays {
			// Statement triggers also reject attempted writes whose WHERE clause
			// matches nothing or whose ON CONFLICT clause avoids changing rows.
			sqlx::raw_sql(
				"CREATE FUNCTION public.reject_replay_write() RETURNS trigger LANGUAGE plpgsql
				 AS $$ BEGIN RAISE EXCEPTION 'unexpected replay statement on %', TG_TABLE_NAME; END $$",
			)
			.execute(&mut db)
			.await?;
			for table in [
				"system_record_chunk",
				"system_record_location",
				"entity",
				"evidence",
			] {
				sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
					"CREATE TRIGGER reject_replay_write BEFORE INSERT OR UPDATE OR DELETE
					 ON edda_galaxy.{table} FOR EACH STATEMENT EXECUTE FUNCTION public.reject_replay_write()"
				)))
				.execute(&mut db)
				.await?;
			}
		}

		fs::remove_file(fixture.checkpoint())?;
		fixture.artifact = "fixture-replay";
		let started = Instant::now();
		let lookups = Arc::new(AtomicU64::new(0));
		let observed = Arc::clone(&lookups);
		fixture
			.run(move |phase, rows, failed, _| {
				if matches!(phase, Phase::SpanshDigestLookup) && !failed {
					observed.fetch_add(rows, Ordering::Relaxed);
				}
			})
			.await?;
		let elapsed = started.elapsed();
		assert_eq!(
			lookups.load(Ordering::Relaxed),
			if skip_replays { 2 } else { 0 }
		);
		let replay = load::<Progress>(&fixture.checkpoint())?;
		assert_eq!(replay.skipped_identical, if skip_replays { 128 } else { 0 });
		assert_eq!(
			(replay.ordinal, replay.selected, replay.complete),
			(128, 128, true)
		);
		assert_eq!(retained_tables(&mut db).await?, seed);
		eprintln!(
			"128-record fixture: filter={skip_replays}, skipped={}, elapsed={elapsed:?}",
			replay.skipped_identical
		);

		if skip_replays {
			sqlx::query("DROP FUNCTION public.reject_replay_write() CASCADE")
				.execute(&mut db)
				.await?;
		}
		let mut overlap_snapshots = Vec::new();
		for (source, artifact) in [
			(&overlap, "fixture-overlap"),
			(&original, "fixture-older"),
			(&original, "fixture-older-replay"),
		] {
			fixture.artifact = artifact;
			fs::remove_file(fixture.checkpoint())?;
			fs::write(&path, source)?;
			fixture.run(|_, _, _, _| {}).await?;
			let progress = load::<Progress>(&fixture.checkpoint())?;
			assert_eq!(
				progress.skipped_identical,
				if skip_replays { 64 } else { 0 }
			);
			assert_eq!(
				(progress.ordinal, progress.selected, progress.complete),
				(128, 128, true)
			);
			let winner = edda_galaxy::read_system(&mut db, 71).await?.unwrap();
			assert_eq!(winner["name"], "Changed system");
			let single_field = edda_galaxy::read_system(&mut db, 70).await?.unwrap();
			assert_eq!(single_field["population"], 5);
			if artifact != "fixture-overlap" {
				assert!(progress.dropped_older_fields > 0);
			}
			overlap_snapshots.push((
				retained_tables(&mut db).await?,
				progress.dropped_older_fields,
			));
		}
		fs::remove_file(fixture.checkpoint())?;
		fs::write(&path, &lookahead)?;
		fixture.artifact = "fixture-lookahead";
		fixture.run(|_, _, _, _| {}).await?;
		let progress = load::<Progress>(&fixture.checkpoint())?;
		assert_eq!((progress.ordinal, progress.skipped_identical), (128, 0));
		let winner = edda_galaxy::read_system(&mut db, 1).await?.unwrap();
		assert_eq!(winner["name"], "New first system");
		overlap_snapshots.push((
			retained_tables(&mut db).await?,
			progress.dropped_older_fields,
		));

		fs::write(&path, &repeated_member)?;
		for replay in [false, true] {
			fs::remove_file(fixture.checkpoint())?;
			fixture.run(|_, _, _, _| {}).await?;
			let progress = load::<Progress>(&fixture.checkpoint())?;
			assert_eq!(progress.skipped_identical, 0);
			assert_eq!(progress.dropped_older_fields > 0, replay);
			overlap_snapshots.push((
				retained_tables(&mut db).await?,
				progress.dropped_older_fields,
			));
		}

		snapshots.push((seed, overlap_snapshots));
		db.close().await?;
	}
	assert_eq!(snapshots[0], snapshots[1]);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL proof for replay under a maintenance lease"]
async fn leased_replay_updates_progress_and_refuses_a_stale_fence() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;

	let root = tempfile::tempdir()?;
	let systems: Vec<_> = (1..=128).map(system).collect();
	fs::write(
		root.path().join("source.json"),
		serde_json::to_vec(&systems)?,
	)?;
	configure_budget(root.path(), 0)?;
	let fixture = Fixture {
		root: root.path().into(),
		options: database.options(),
		scope: Scope::All { all: true },
		sample_interval: FAULT_WINDOW,
		preparation: Preparation::default(),
		skip_replays: true,
		bound: 1024,
		artifact: "fixture",
	};
	fixture.run(|_, _, _, _| {}).await?;
	let retained = retained_tables(&mut db).await?;
	let fence = crate::maintenance::Fence::acquire(&mut db, "fixture-a")
		.await?
		.context("fixture should acquire the maintenance lease")?;
	// Hosted maintenance creates the status row before starting the import.
	sqlx::query("INSERT INTO edda_galaxy.maintenance_status (phase) VALUES ('importing')")
		.execute(&mut db)
		.await?;

	fs::remove_file(fixture.checkpoint())?;
	let stop = Arc::new(AtomicBool::new(false));
	fixture
		.run_observed(Arc::clone(&stop), Some(fence.clone()), Box::new(|_| {}))
		.await?;
	let replay = load::<Progress>(&fixture.checkpoint())?;
	assert!(replay.complete);
	assert_eq!((replay.ordinal, replay.skipped_identical), (128, 128));
	let ordinal: i64 =
		sqlx::query_scalar("SELECT ordinal FROM edda_galaxy.maintenance_status WHERE singleton")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(ordinal, 128);

	sqlx::query(
		"UPDATE edda_galaxy.maintenance_lease SET expires_at=clock_timestamp()-interval '1 second'",
	)
	.execute(&mut db)
	.await?;
	let _replacement = crate::maintenance::Fence::acquire(&mut db, "fixture-b")
		.await?
		.context("fixture should take over the expired maintenance lease")?;
	fs::remove_file(fixture.checkpoint())?;
	let error = fixture
		.run_observed(stop, Some(fence), Box::new(|_| {}))
		.await
		.expect_err("replay advanced with a stale lease");
	assert!(
		format!("{error:#}").contains("Spansh maintenance fencing check failed"),
		"{error:#}"
	);
	assert!(!fixture.checkpoint().exists());
	assert_eq!(retained_tables(&mut db).await?, retained);

	db.close().await?;
	pg.stop().await
}

#[test]
fn hashes_only_selected_records_and_parses_the_import_opt_out() -> Result<()> {
	use crate::scope::Decision;
	for decision in [Decision::Outside, Decision::Deferred] {
		assert_eq!(selected_digest(decision, false, b"raw"), "");
	}
	assert_eq!(selected_digest(Decision::Selected, true, b"raw"), "");
	assert_eq!(
		selected_digest(Decision::Selected, false, b"raw"),
		parser::raw_record_digest(b"raw")
	);
	let cli = <crate::Cli as clap::Parser>::try_parse_from([
		"edda-galaxy-sync",
		"import",
		"--manifest",
		"fixture.json",
		"--no-skip-replays",
	])?;
	assert!(cli.no_skip_replays);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL mixed-batch replay proof"]
async fn mixed_replay_skips_unchanged_batches_after_earlier_writes() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let root = tempfile::tempdir()?;
	let path = root.path().join("source.json");
	let fixture = Fixture {
		root: root.path().into(),
		options: database.options(),
		scope: Scope::All { all: true },
		sample_interval: FAULT_WINDOW,
		preparation: Preparation::default(),
		skip_replays: true,
		bound: 1024,
		artifact: "mixed-fixture",
	};
	let mut systems: Vec<_> = (1..=4000).map(system).collect();
	fs::write(&path, serde_json::to_vec(&systems)?)?;
	configure_budget(root.path(), 0)?;
	fixture.run(|_, _, _, _| {}).await?;
	assert_eq!(
		load::<Progress>(&fixture.checkpoint())?.skipped_identical,
		0
	);
	for (index, system) in systems.iter_mut().enumerate() {
		if (index % 1000 / 64).is_multiple_of(2) {
			system["name"] = json!(format!("Changed {}", index + 1));
			system["updateTime"] = json!("2026-11-01T00:00:00Z");
		}
	}
	fs::remove_file(fixture.checkpoint())?;
	fs::write(&path, serde_json::to_vec(&systems)?)?;
	configure_budget(root.path(), 0)?;
	fixture.run(|_, _, _, _| {}).await?;
	let replay = load::<Progress>(&fixture.checkpoint())?;
	assert_eq!(
		(replay.selected, replay.skipped_identical, replay.complete),
		(4000, 1952, true)
	);
	assert_eq!(
		edda_galaxy::read_system(&mut db, 1).await?.unwrap()["name"],
		"Changed 1"
	);
	db.close().await?;
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL benchmark using a pre-existing bounded raw Spansh array"]
async fn measure_bounded_spansh_replay() -> Result<()> {
	let source = std::env::var_os("EDDA_SPANSH_REPLAY_FIXTURE")
		.context("EDDA_SPANSH_REPLAY_FIXTURE must name a bounded raw Spansh JSON array")?;
	let bytes = fs::metadata(&source)?.len();
	anyhow::ensure!(
		bytes <= 32 * 1024 * 1024,
		"Spansh replay fixture exceeds 32 MiB"
	);
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let root = tempfile::tempdir()?;
	fs::copy(source, root.path().join("source.json"))?;
	configure_budget(root.path(), 0)?;
	let mut fixture = Fixture {
		root: root.path().into(),
		options: database.options(),
		scope: Scope::All { all: true },
		sample_interval: FAULT_WINDOW,
		preparation: Preparation::default(),
		skip_replays: true,
		bound: 16 * 1024 * 1024,
		artifact: "fixture",
	};
	fixture.run(|_, _, _, _| {}).await?;
	let mut timings = [[0.0; 2]; 3];
	for trial in &mut timings {
		for (index, skip_replays) in [false, true].into_iter().enumerate() {
			fixture.skip_replays = skip_replays;
			fs::remove_file(fixture.checkpoint())?;
			let started = Instant::now();
			fixture.run(|_, _, _, _| {}).await?;
			let elapsed = started.elapsed().as_secs_f64();
			trial[index] = elapsed;
			let replay = load::<Progress>(&fixture.checkpoint())?;
			anyhow::ensure!(
				replay.selected > 0,
				"Spansh replay fixture selected no records"
			);
			let selected = f64::from(u32::try_from(replay.selected)?);
			let skipped = f64::from(u32::try_from(replay.skipped_identical)?);
			let skip_rate = 100.0 * skipped / selected;
			eprintln!(
				"filter={skip_replays}, bytes={bytes}, selected={}, skipped={} ({skip_rate:.1}%), elapsed={elapsed:.3}s, selected/s={:.0}",
				replay.selected,
				replay.skipped_identical,
				selected / elapsed
			);
		}
	}
	let median = |index| {
		let mut samples = timings.map(|trial| trial[index]);
		samples.sort_unstable_by(f64::total_cmp);
		samples[1]
	};
	eprintln!("median time saved: {:.3}s", median(0) - median(1));
	db.close().await?;
	pg.stop().await
}

#[path = "spansh_benchmark.rs"]
mod benchmark;
