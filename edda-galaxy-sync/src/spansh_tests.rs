use super::*;
use crate::{download::Artifact, storage::load};
use serde_json::{Value, json};
use sqlx::postgres::PgConnectOptions;
use std::{
	fs,
	path::PathBuf,
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
};

struct Fixture {
	root: PathBuf,
	options: PgConnectOptions,
	scope: Scope,
}

impl Fixture {
	fn checkpoint(&self) -> PathBuf {
		self.root.join("progress.json")
	}

	async fn run(
		&self,
		observer: impl FnMut(Phase, bool, &AtomicBool) + Send + 'static,
	) -> Result<()> {
		let progress = if self.checkpoint().exists() {
			load(&self.checkpoint())?
		} else {
			Progress {
				scope_hash: self.scope.id(),
				..Progress::default()
			}
		};
		let mut db = PgConnection::connect_with(&self.options).await?;
		let mut budget = budget::Monitor::load(&self.root)?;
		let config = reporting::Config::default();
		let mut reporting = reporting::Import::open(
			&self.root,
			&None,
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
		let mut observer = observer;
		tokio::task::spawn_blocking(move || {
			let stop = Arc::new(AtomicBool::new(false));
			let signal = Arc::clone(&stop);
			observe_blocking(
				Box::new(move |sample| {
					if let Some((phase, _, _, error)) = sample {
						observer(phase, error, &signal);
					}
				}),
				|| {
					Import {
						source: &root.join("source.json"),
						encoding: "raw",
						bound: 1024,
						scope: &scope,
						stop: &stop,
						artifact: "fixture",
						checkpoint: &root.join("progress.json"),
						guard: &ResourceGuard {
							root: root.clone(),
							database_volume: None,
							reserve: 0,
							reporting: config,
						},
					}
					.run(
						&handle,
						progress,
						&mut db,
						&mut budget,
						&mut reporting,
						Box::new(|_| {}),
					)
				},
			)
		})
		.await?
	}
}

async fn retained_tables(db: &mut PgConnection) -> Result<Vec<Value>> {
	let mut tables = Vec::new();
	for name in ["baseline_chunk", "baseline_system", "entity", "evidence"] {
		tables.push(
			sqlx::query_scalar(&format!(
				"SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)), '[]') FROM edda_galaxy.{name} t"
			))
			.fetch_one(&mut *db)
			.await?,
		);
	}
	Ok(tables)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL Spansh transaction/checkpoint proof"]
async fn group_rollback_retry_stop_and_checkpoint_replay() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let root = tempfile::tempdir()?;
	let fixture = Fixture {
		root: root.path().to_path_buf(),
		options: database.options(),
		scope: Scope {
			center_ly: [0.; 3],
			half_extent_ly: 500.,
		},
	};
	let systems: Vec<_> = (1..=200)
		.map(|n| {
			json!({
				"id64": n, "name": format!("Fixture {n}"),
				"coords": {"x":0,"y":0,"z":0},
				"updateTime": "2026-10-30T00:00:00Z",
			})
		})
		.collect();
	fs::write(
		root.path().join("source.json"),
		serde_json::to_vec(&systems)?,
	)?;
	budget::configure(
		root.path(),
		&Artifact {
			url: "https://example.invalid/fixture.gz".into(),
			bytes: 65536,
			sha256: None,
			etag: "\"fixture\"".into(),
			encoding: "gzip".into(),
			kind: "full".into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::Utc::now(),
		},
		vec![],
		0,
		Some(root.path().join("source.json")),
	)?;

	// Fail the second chunk after the first chunk has released its savepoint.
	let empty = retained_tables(&mut db).await?;
	sqlx::query("ALTER TABLE edda_galaxy.baseline_system ADD CONSTRAINT reject_fixture_address CHECK (address <> '65')")
		.execute(&mut db)
		.await?;
	let writes = Arc::new(AtomicUsize::new(0));
	let seen = Arc::clone(&writes);
	let error = fixture
		.run(move |phase, error, _| {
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
	assert!(!fixture.checkpoint().exists());
	assert_eq!(retained_tables(&mut db).await?, empty);
	sqlx::query("ALTER TABLE edda_galaxy.baseline_system DROP CONSTRAINT reject_fixture_address")
		.execute(&mut db)
		.await?;

	// Signal stop while the first chunk is inside the outer transaction.
	let error = fixture
		.run(|phase, error, stop| {
			if matches!(phase, Phase::ChunkWrite) && !error {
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
		CREATE TRIGGER spansh_retry BEFORE INSERT ON edda_galaxy.baseline_system
			FOR EACH ROW EXECUTE FUNCTION public.fail_spansh_once();
	",
	)
	.execute(&mut db)
	.await?;
	let writes = Arc::new(AtomicUsize::new(0));
	let seen = Arc::clone(&writes);
	let error = fixture
		.run(move |phase, error, _| {
			if matches!(phase, Phase::ChunkWrite) && !error {
				seen.fetch_add(1, Ordering::Relaxed);
			}
		})
		.await
		.unwrap_err();
	assert!(
		error.downcast_ref::<std::io::Error>().is_some(),
		"{error:#}"
	);
	assert_eq!(writes.load(Ordering::Relaxed), 4);
	assert_eq!(fs::read_to_string(fixture.checkpoint())?, released);
	let committed = retained_tables(&mut db).await?;
	assert_eq!(committed[1].as_array().unwrap().len(), 200);
	fs::remove_dir(fixture.checkpoint().with_extension("tmp"))?;

	fixture.run(|_, _, _| {}).await?;
	let resumed: Progress = load(&fixture.checkpoint())?;
	assert_eq!(
		(resumed.ordinal, resumed.selected, resumed.complete),
		(200, 200, true)
	);
	assert_eq!(retained_tables(&mut db).await?, committed);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
