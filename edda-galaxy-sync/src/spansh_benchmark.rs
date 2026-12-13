//! Release comparison using a bounded reproducible Spansh fixture.
use super::*;

const SYSTEMS: usize = 100_000;

fn fixture_value(index: usize, mixed: bool) -> Value {
	// The parser resets its 64-system boundaries at each 1,000th ordinal.
	let changed = mixed && (index % 1000 / 64).is_multiple_of(2);
	let name = if changed { "Change" } else { "System" };
	let date = if changed {
		"2026-01-02T00:00:00Z"
	} else {
		"2026-01-01T00:00:00Z"
	};
	json!({
		"id64": 1_000_000_000_000 + index,
		"name": format!("{name} {index:06}"),
		"coords":{"x":index % 1000,"y":0,"z":0},
		"date": date,
		"updateTime": date
	})
}

fn write_fixture(path: &Path, mixed: bool) -> Result<()> {
	use std::io::{BufWriter, Write};
	let mut writer = BufWriter::new(fs::File::create(path)?);
	writer.write_all(b"[")?;
	for index in 0..SYSTEMS {
		if index != 0 {
			writer.write_all(b",")?;
		}
		serde_json::to_writer(&mut writer, &fixture_value(index, mixed))?;
	}
	writer.write_all(b"]")?;
	writer.flush()?;
	Ok(())
}

fn parser_rate(path: &Path, scope: &Scope, no_skip_replays: bool) -> Result<f64> {
	let root = path.parent().context("fixture root")?;
	let source = VerifiedArtifact::fixture(path)?;
	let stop = AtomicBool::new(false);
	let (send, mut recv) = mpsc::channel(Preparation::default().queue as usize);
	let importer = Import {
		source: &source,
		encoding: "raw",
		bound: 1024,
		timing: Timing::default(),
		preparation: Preparation::default(),
		scope,
		stop: &stop,
		artifact: "fixture",
		coverage_artifact: None,
		checkpoint: CheckpointTarget::File(&root.join("parser-not-persisted.json")),
		guard: &ResourceGuard {
			no_skip_replays,
			root: root.into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::default(),
			fence: None,
			hosted: false,
		},
		limit: &StorageLimit::default(),
	};
	let started = Instant::now();
	let bytes = thread::scope(move |threads| {
		threads.spawn(move || while recv.blocking_recv().is_some() {});
		importer.parse(Progress::default(), &send)
	})?;
	Ok(f64::from(u32::try_from(bytes)?) / 1_000_000. / started.elapsed().as_secs_f64())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit release benchmark with 100,000 synthetic Spansh systems on owned PostgreSQL"]
async fn measure_release_replay() -> Result<()> {
	let root = tempfile::tempdir()?;
	let source = root.path().join("source.json");
	write_fixture(&source, false)?;
	for (label, scope) in [
		("all", Scope::All { all: true }),
		(
			"box",
			Scope::Box {
				center_ly: [0.; 3],
				half_extent_ly: 9.,
			},
		),
	] {
		for no_skip_replays in [false, true] {
			let path = source.clone();
			let scope = scope.clone();
			let mode = if no_skip_replays { "plain" } else { "digest" };
			let rate =
				tokio::task::spawn_blocking(move || parser_rate(&path, &scope, no_skip_replays))
					.await??;
			eprintln!("parser {label} {mode}: {rate:.3} MB/s");
		}
	}
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	configure_budget(root.path(), 0)?;
	let fixture = Fixture {
		root: root.path().into(),
		// Keep the owned cluster's startup bound and allow large fixture writes
		// to finish under utility scheduling.
		options: database.options().options([("statement_timeout", "120s")]),
		scope: Scope::All { all: true },
		sample_interval: Duration::from_secs(600),
		preparation: Preparation::default(),
		skip_replays: true,
		bound: 1024,
		artifact: "fixture",
	};
	for label in ["first", "exact", "mixed"] {
		if fixture.checkpoint().exists() {
			fs::remove_file(fixture.checkpoint())?;
		}
		if label == "mixed" {
			write_fixture(&source, true)?;
			configure_budget(root.path(), 0)?;
		}
		let phases = Arc::new(Mutex::new([Duration::ZERO; 3]));
		let observed = Arc::clone(&phases);
		let start = Instant::now();
		fixture
			.run_observed(
				Arc::new(AtomicBool::new(false)),
				None,
				Box::new(move |sample| {
					if let Some((phase, elapsed, _, _)) = sample {
						let index = match phase {
							Phase::SpanshParse => 0,
							Phase::SpanshQueueWait => 1,
							Phase::PrepareWait => 2,
							_ => return,
						};
						observed.lock().unwrap()[index] += elapsed;
					}
				}),
			)
			.await
			.with_context(|| format!("{label} import of {SYSTEMS} systems"))?;
		let elapsed = start.elapsed().as_secs_f64();
		let progress = load::<Progress>(&fixture.checkpoint())?;
		assert_eq!(progress.selected, SYSTEMS as u64);
		assert!(progress.complete);
		let skipped = progress.skipped_identical;
		let [parse, queue, prepare] = phases.lock().unwrap().map(|phase| phase.as_secs_f64());
		eprintln!(
			"replay {label}: {elapsed:.3} s; selected={SYSTEMS}; skipped={skipped}; parse={parse:.3}s; queue={queue:.3}s; prepare={prepare:.3}s"
		);
		pg.assert_storage_bound()?;
	}
	db.close().await?;
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit release benchmark with 32,000 scattered updates on owned PostgreSQL"]
async fn measure_scattered_preparation() -> Result<()> {
	const CHUNKS: usize = 2000;
	const DUMP: usize = 32_000;
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let dump: Vec<_> = (0..DUMP)
		.map(|i| {
			let id = (i % CHUNKS) * 64 + (i / CHUNKS) + 1;
			let mut v = system(id);
			v["updateTime"] = json!("2026-11-01T00:00:00Z");
			v["population"] = json!(i);
			v
		})
		.collect();
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let seeded = Instant::now();
	for c in 0..CHUNKS {
		let systems: Vec<_> = (c * 64 + 1..=c * 64 + 64).map(system).collect();
		edda_galaxy::ingest_spansh_chunk(&mut db, &systems, "seed").await?;
	}
	let seeded = seeded.elapsed();
	let scratch = tempfile::tempdir()?;
	let mut fixture = deadline_fixture(scratch.path(), &database)?;
	fs::write(
		scratch.path().join("source.json"),
		serde_json::to_vec(&dump)?,
	)?;
	fixture.skip_replays = true;
	fixture.sample_interval = Duration::from_secs(600);
	let counts = Arc::new(Mutex::new(std::collections::BTreeMap::<
		&'static str,
		(u64, u64),
	>::new()));
	let observed = Arc::clone(&counts);
	let started = Instant::now();
	fixture
		.run(move |phase, rows, _, _| {
			let mut counts = observed.lock().unwrap();
			let entry = counts.entry(phase.name()).or_default();
			entry.0 += 1;
			entry.1 += rows;
		})
		.await?;
	let elapsed = started.elapsed();
	let progress: Progress = load(&fixture.checkpoint())?;
	assert!(progress.complete);
	assert_eq!(progress.selected, DUMP as u64);
	let counts = counts.lock().unwrap().clone();
	eprintln!(
		"Scattered preparation (defaults): {DUMP} systems in {elapsed:?} = {:.0} systems/s (seed {seeded:?}); prepare {:?} fallback {:?} hit {:?} partial {:?} full {:?}",
		f64::from(u32::try_from(DUMP)?) / elapsed.as_secs_f64(),
		counts.get("prepare"),
		counts.get("prepare_fallback"),
		counts.get("prepare_hit"),
		counts.get("baseline_rebuild_partial"),
		counts.get("baseline_rebuild_full"),
	);
	drop(db);
	pg.stop().await
}
