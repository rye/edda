use super::*;
use chrono::{DateTime, TimeDelta, Utc};
use edda_galaxy::explorer::{BUCKETS, GRID, MAX_LEVEL, Tile, decode, decompress};
use edda_test_support::IsolatedPostgres;
use std::collections::BTreeSet;

const SIGNAL_CHILD: &str = "EDDA_EXPLORER_TILES_SIGNAL_CHILD";
const LEAF_CAP: usize = 32;

fn system(address: u64, day: u16) -> System {
	System {
		address,
		x: 1.,
		y: 2.,
		z: 3.,
		day,
		flags: 0,
	}
}

#[test]
fn dedupe_keeps_the_last_read_of_each_address() {
	let mut systems = vec![
		system(9, 1),
		system(3, 1),
		system(9, 2),
		system(3, 7),
		system(5, 4),
	];
	assert_eq!(dedupe(&mut systems), 2);
	assert_eq!(
		systems
			.iter()
			.map(|s| (s.address, s.day))
			.collect::<Vec<_>>(),
		[(3, 7), (5, 4), (9, 2)]
	);
}

#[test]
fn node_counts_choose_partitions_below_large_ancestors() {
	let mut state = State {
		version: STATE_VERSION,
		generation: 1,
		started_at: String::new(),
		midnight: NaiveDate::from_ymd_opt(2026, 12, 13).expect("date"),
		leaf_cap: 10,
		block_size: 8192,
		end_block: 0,
		next_block: 0,
		phase: Phase::Partitions,
		rows: 0,
		outside: 0,
		invalid_keys: 0,
		scan_seconds: 0.,
		partitions: BTreeMap::new(),
		top_tiles: TileCounts::default(),
		top_payload_bytes: 0,
		completed_at: None,
	};
	let mut add = |partition: u16, systems: u64| {
		state.partitions.insert(
			partition,
			PartitionState {
				systems: Some(systems),
				..PartitionState::default()
			},
		);
	};
	// Sol's partition and its neighbor share a level-5 parent; a far partition is alone.
	add(16 * 64 + 32, 30);
	add(16 * 64 + 33, 2);
	add(60 * 64 + 1, 4);
	let counts = NodeCounts::new(&state);
	assert_eq!(counts.get(TileId::ROOT), 36);
	assert_eq!(counts.roots(10), [16 * 64 + 32, 16 * 64 + 33]);
	assert_eq!(counts.roots(40), [0u16; 0]);
}

fn splitmix(seed: u64) -> impl FnMut() -> u64 {
	let mut state = seed;
	move || {
		state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut z = state;
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		z ^ (z >> 31)
	}
}

/// Synthetic systems and what a correct build must contain.
struct Store {
	systems: Vec<System>,
	outside: u64,
	people: u64,
}

/// A system's deterministic time and population.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_possible_wrap,
	reason = "bounded synthetic values"
)]
fn place(
	out: &mut Vec<System>,
	now: DateTime<Utc>,
	i: u64,
	address: u64,
	[x, y, z]: [f64; 3],
	next: &mut dyn FnMut() -> u64,
) {
	let day = if i.is_multiple_of(50) {
		UNKNOWN_DAY
	} else {
		let seen = now - TimeDelta::minutes((next() % (4000 * 1440)) as i64 + 1);
		day_number(seen.date_naive())
	};
	let flags = match i % 10 {
		0 => 3,
		1 => 1,
		_ => 0,
	};
	out.push(System {
		address,
		x: x as f32,
		y: y as f32,
		z: z as f32,
		day,
		flags,
	});
}

/// Fills `galaxy.system`.
#[expect(clippy::cast_precision_loss, reason = "bounded synthetic values")]
async fn fill(db: &mut PgConnection, now: DateTime<Utc>) -> Result<Store> {
	let mut next = splitmix(11);
	let mut systems = Vec::new();
	let snap = |value: u64, spread: f64| ((value % 1_000_000) as f64 / 1_000_000. - 0.5) * spread;
	let grid = |v: f64| (v * 32.).round() / 32.;
	for i in 0..2500 {
		// A dense bubble around Sol: deep subtrees inside one partition.
		let coords = [snap(next(), 60.), snap(next(), 40.), snap(next(), 60.)].map(grid);
		place(
			&mut systems,
			now,
			i,
			1_000_000 + i * 7919,
			coords,
			&mut next,
		);
	}
	for i in 0..2500 {
		// A sparse disc: many partitions, leaves above level 6.
		let coords = [
			snap(next(), 80_000.),
			snap(next(), 2000.),
			snap(next(), 70_000.) + 25_000.,
		]
		.map(grid);
		place(
			&mut systems,
			now,
			i,
			(1 << 40) + i * 104_729,
			coords,
			&mut next,
		);
	}
	for i in 0..40 {
		// One 0.25 ly column taller than the leaf cap reaches the maximum level.
		let coords = [10.031_25, i as f64, 20.031_25];
		place(&mut systems, now, i, 50_000 + i, coords, &mut next);
	}
	// The largest address of the game has 55 bits; the column takes 63.
	place(
		&mut systems,
		now,
		5,
		(1 << 63) - 5,
		[1.5, 2.5, 3.5],
		&mut next,
	);
	let colonia = [-9530.5, -910.281_25, 19_808.125];
	place(&mut systems, now, 6, 3_238_296_097_059, colonia, &mut next);
	let outside = [[70_000., 0.], [0., -40_000.], [0., 99_000.]];
	let outside: Vec<System> = (101..)
		.zip(outside)
		.map(|(address, [x, z])| System {
			x,
			z,
			..system(address, 1)
		})
		.collect();
	for s in systems.iter().chain(&outside) {
		let known = (s.day != UNKNOWN_DAY).then_some(i32::from(s.day));
		let population = match s.flags {
			0 => None,
			1 => Some(0_i64),
			_ => Some(5),
		};
		// Half of the unknown times are later than now, and half before the game.
		let unknown = if s.address.is_multiple_of(2) {
			"2100-01-01"
		} else {
			"2000-01-01"
		};
		sqlx::query(
			"INSERT INTO galaxy.system (address, updated_at, x, y, z, population, name)
			VALUES ($1, coalesce(timestamptz '2014-01-01 00:00+00' + $2 * interval '24 hours',
				$7::date::timestamptz), $3, $4, $5, $6, $8)",
		)
		.bind(i64::try_from(s.address)?)
		.bind(known)
		.bind(s.x)
		.bind(s.y)
		.bind(s.z)
		.bind(population)
		.bind(unknown)
		.bind(match s.address {
			3_238_296_097_059 => Some("Colonia"),
			// Another system has the name of a landmark, but nobody lives there.
			50_001 | 50_010 => Some("Sol"),
			50_020 => Some("DECIAT"),
			_ => None,
		})
		.execute(&mut *db)
		.await?;
	}
	systems.sort_by_key(|s| s.address);
	Ok(Store {
		people: 5 * systems.iter().filter(|s| s.populated()).count() as u64,
		outside: outside.len() as u64,
		systems,
	})
}

/// Checks the newest coverage snapshot against the systems of `store`.
async fn verify_coverage(db: &mut PgConnection, generation: i64, store: &Store) -> Result<Value> {
	let (midnight, same_time, data): (NaiveDate, bool, Value) = sqlx::query_as(
		"SELECT (g.started_at AT TIME ZONE 'UTC')::date, s.observed_at = g.started_at, s.data
		FROM edda_galaxy.explorer_generation g, edda_galaxy.coverage_snapshot s
		WHERE g.generation = $1 AND s.kind = 'store' ORDER BY s.observed_at DESC, s.id DESC LIMIT 1",
	)
	.bind(generation)
	.fetch_one(db)
	.await?;
	ensure!(same_time, "snapshot and generation have different times");
	let edges = AgeEdges::new(midnight)?;
	let count = |f: fn(&&System) -> bool| store.systems.iter().filter(f).count();
	ensure!(data["schema"] == 3 && data["age_reference"] == format!("{midnight}T00:00:00Z"));
	ensure!(data["age_edges"] == json!(edges.instants()));
	ensure!(data["systems"] == json!(store.systems.len()));
	ensure!(data["populated"] == json!(count(|s| s.populated())));
	ensure!(data["population_unknown"] == json!(count(|s| !s.population_known())));
	ensure!(data["people"] == json!(store.people.to_string()));
	let grid = &data["galaxy_grid"];
	ensure!(grid["cell_ly"] == json!(512.));
	let number = |key: &str| grid[key].as_f64().context("grid number");
	let (x0, z0) = (number("origin_x")?, number("origin_z")?);
	let mut brute: BTreeMap<(u64, u64), (u64, u64, [u64; BUCKETS])> = BTreeMap::new();
	for s in &store.systems {
		#[expect(
			clippy::cast_possible_truncation,
			clippy::cast_sign_loss,
			reason = "cells inside the grid"
		)]
		let cell = |v: f32, origin: f64| ((f64::from(v) - origin) / 512.).floor() as u64;
		let entry = brute.entry((cell(s.z, z0), cell(s.x, x0))).or_default();
		entry.0 += 1;
		entry.1 += u64::from(s.populated());
		entry.2[edges.bucket(s.day)] += 1;
	}
	let (width, height) = (
		brute.keys().map(|k| k.1 + 1).max(),
		brute.keys().map(|k| k.0 + 1).max(),
	);
	ensure!(grid["width"] == json!(width) && grid["height"] == json!(height));
	let expected: Vec<Value> = brute
		.iter()
		.map(|((z, x), (n, populated, ages))| json!([x, z, n, populated, ages]))
		.collect();
	ensure!(grid["cells"] == json!(expected), "coverage grid");
	Ok(data)
}

fn options() -> BuildOptions {
	BuildOptions {
		scratch: None,
		range_blocks: 8,
		delay_ms: 0,
		limit_ranges: None,
		dry_run: false,
		restart: false,
		statement_timeout_seconds: 20,
		leaf_cap: LEAF_CAP,
		stop_after_batches: None,
	}
}

fn socket_url(pg: &IsolatedPostgres, name: &str) -> Result<String> {
	let options = pg.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(name);
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("socket path")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	Ok(url.into())
}

async fn newest_ready(db: &mut PgConnection) -> Result<Option<i64>> {
	// The Bun manifest feed's selection (apps/edda-ui/src/explorer.ts).
	Ok(sqlx::query_scalar(
		"SELECT generation FROM edda_galaxy.explorer_generation WHERE status = 'ready' ORDER BY generation DESC LIMIT 1",
	)
	.fetch_optional(db)
	.await?)
}

async fn generations(db: &mut PgConnection) -> Result<Vec<(i64, String)>> {
	Ok(sqlx::query_as(
		"SELECT generation, status FROM edda_galaxy.explorer_generation ORDER BY generation",
	)
	.fetch_all(db)
	.await?)
}

async fn tiles(
	db: &mut PgConnection,
	generation: i64,
) -> Result<BTreeMap<TileId, (i64, i16, Vec<u8>)>> {
	let rows: Vec<(i16, i32, i32, i64, i16, Vec<u8>)> = sqlx::query_as(
		"SELECT level, x, z, systems, kind, payload FROM edda_galaxy.explorer_tile WHERE generation = $1",
	)
	.bind(generation)
	.fetch_all(db)
	.await?;
	rows.into_iter()
		.map(|(level, x, z, systems, kind, payload)| {
			Ok((
				TileId {
					level: u8::try_from(level)?,
					x: u32::try_from(x)?,
					z: u32::try_from(z)?,
				},
				(systems, kind, payload),
			))
		})
		.collect()
}

fn inside(id: TileId, system: &System) -> bool {
	system
		.fine()
		.is_some_and(|fine| TileId::of_fine(id.level, fine) == id)
}

/// Checks every tile of a generation against brute-force aggregation.
#[expect(
	clippy::too_many_lines,
	reason = "one walk checks every tile invariant"
)]
async fn verify(db: &mut PgConnection, generation: i64, store: &Store) -> Result<Manifest> {
	let (status, midnight, manifest): (String, NaiveDate, Value) = sqlx::query_as(
		"SELECT status, (started_at AT TIME ZONE 'UTC')::date, manifest
		FROM edda_galaxy.explorer_generation WHERE generation = $1",
	)
	.bind(generation)
	.fetch_one(&mut *db)
	.await?;
	ensure!(status == "ready", "generation {generation} is {status}");
	let manifest: Manifest = serde_json::from_value(manifest)?;
	let edges = AgeEdges::new(midnight)?;
	let stored = tiles(db, generation).await?;
	let mut decoded = BTreeMap::new();
	for (&id, (systems, kind, payload)) in &stored {
		let tile = decode(&decompress(payload)?)?;
		ensure!(tile.id() == id, "tile {id:?} holds {:?}", tile.id());
		ensure!(
			tile.systems() == u64::try_from(*systems)?,
			"row count of {id:?}"
		);
		ensure!(
			*kind
				== if matches!(tile, Tile::Leaf { .. }) {
					2
				} else {
					1
				},
			"kind of {id:?}"
		);
		decoded.insert(id, tile);
	}
	let mut placed = Vec::new();
	let mut counts = TileCounts::default();
	for (&id, tile) in &decoded {
		let members: Vec<&System> = store.systems.iter().filter(|s| inside(id, s)).collect();
		ensure!(tile.systems() == members.len() as u64, "systems in {id:?}");
		if id.level > 0 {
			let parent = TileId {
				level: id.level - 1,
				x: id.x >> 1,
				z: id.z >> 1,
			};
			ensure!(
				matches!(decoded.get(&parent), Some(Tile::Aggregate { .. })),
				"{id:?} has no aggregate parent"
			);
		}
		match tile {
			Tile::Leaf {
				records, truncated, ..
			} => {
				counts.leaf += 1;
				ensure!(
					members.len() <= LEAF_CAP || id.level == MAX_LEVEL,
					"leaf {id:?} exceeds the cap"
				);
				ensure!(!truncated, "leaf {id:?} truncated");
				let expected: Vec<System> = members.into_iter().copied().collect();
				ensure!(*records == expected, "leaf records of {id:?}");
				placed.extend_from_slice(records);
			}
			Tile::Aggregate {
				child_mask, cells, ..
			} => {
				counts.aggregate += 1;
				ensure!(members.len() > LEAF_CAP, "aggregate {id:?} is small");
				for i in 0..4 {
					let child = id.child(i);
					let occupied = members.iter().any(|s| inside(child, s));
					ensure!(occupied == (child_mask & (1 << i) != 0), "mask of {id:?}");
					ensure!(occupied == decoded.contains_key(&child), "child {child:?}");
				}
				let mut brute: BTreeMap<u16, (u32, u32, [u32; BUCKETS], Vec<f64>)> =
					BTreeMap::new();
				for s in &members {
					let (gx, gz) = s.fine().expect("inside").cell(id.level);
					let index = u16::try_from((gz % GRID) * GRID + gx % GRID)?;
					let entry = brute
						.entry(index)
						.or_insert_with(|| (0, 0, [0; BUCKETS], Vec::new()));
					entry.0 += 1;
					entry.1 += u32::from(s.populated());
					entry.2[edges.bucket(s.day)] += 1;
					entry.3.push(f64::from(s.y));
				}
				ensure!(cells.len() == brute.len(), "cells of {id:?}");
				for (cell, (&index, (n, populated, ages, ys))) in cells.iter().zip(&brute) {
					ensure!(cell.index == index, "cell order of {id:?}");
					ensure!(
						cell.systems == *n && cell.populated == *populated && cell.ages == *ages,
						"cell {index} of {id:?}"
					);
					#[expect(clippy::cast_precision_loss, reason = "test statistics")]
					let mean = ys.iter().sum::<f64>() / ys.len() as f64;
					#[expect(clippy::cast_precision_loss, reason = "test statistics")]
					let std = (ys.iter().map(|y| (y - mean).powi(2)).sum::<f64>()
						/ ys.len() as f64)
						.sqrt();
					let close = |a: f32, b: f64| (f64::from(a) - b).abs() <= 1e-3 * b.abs().max(1.);
					ensure!(
						close(cell.mean_y, mean) && close(cell.std_y, std),
						"Y of cell {index} in {id:?}"
					);
				}
			}
		}
	}
	placed.sort_by_key(|s| s.address);
	ensure!(
		placed == store.systems,
		"leaves do not hold exactly the live systems"
	);
	ensure!(manifest.tiles == counts, "manifest tile counts");
	ensure!(
		manifest.systems == store.systems.len().to_string(),
		"manifest systems"
	);
	ensure!(
		manifest.outside == store.outside.to_string(),
		"manifest outside"
	);
	ensure!(
		manifest.without_coordinates == "0" && manifest.scan.invalid_keys == "0",
		"unplaced systems"
	);
	let payload: usize = stored.values().map(|(_, _, p)| p.len()).sum();
	ensure!(
		manifest.payload_bytes == payload.to_string(),
		"payload bytes"
	);
	ensure!(manifest.age_edges == edges.instants(), "age edges");
	Ok(manifest)
}

fn state(scratch: &Path) -> Result<State> {
	load(&scratch.join(STATE))
}

/// Child half of the signal test: build slowly until SIGTERM arrives.
async fn signal_child(url: &str, scratch: &Path) -> Result<()> {
	let root = scratch.parent().context("scratch parent")?;
	let guard = ResourceGuard {
		root: root.into(),
		database_volume: Some(root.into()),
		reserve: 0,
		reporting: crate::reporting::Config::default(),
		fence: None,
		hosted: false,
		no_skip_replays: false,
	};
	let mut build = options();
	build.delay_ms = 200;
	build.scratch = Some(scratch.into());
	let args = Args {
		action: Action::Build(build),
	};
	match run(&args, root, Some(url), &guard).await {
		Err(error) if crate::import_interrupted(&error) => std::process::exit(130),
		Err(error) => Err(error),
		Ok(()) => std::process::exit(0),
	}
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL explorer tile build proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture walks the whole operator procedure"
)]
async fn explorer_tiles_build_resume_swap_and_prune() -> Result<()> {
	if let Ok(url) = std::env::var(SIGNAL_CHILD) {
		let scratch = std::env::var("EDDA_EXPLORER_TILES_SIGNAL_SCRATCH")?;
		return signal_child(&url, Path::new(&scratch)).await;
	}
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	let dir = tempfile::tempdir()?;
	let volume = dir.path();
	let root = dir.path();
	let stop = AtomicBool::new(false);
	let scratch = dir.path().join("explorer-a");
	let error = build(
		Some(&url),
		&options(),
		root,
		&scratch,
		Some(volume),
		0,
		&stop,
	)
	.await
	.err()
	.context("built without the galaxy schema")?;
	ensure!(
		format!("{error:#}").contains("run edda-galaxy-store"),
		"{error:#}"
	);
	edda_galaxy_store::install(&mut db).await?;
	edda_galaxy::drop_retained(&mut db, &serde_json::Value::Null).await?;
	let store = fill(&mut db, Utc::now()).await?;
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut db)
		.await?;
	let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"EXPLAIN {}",
		SCAN.replace("$1", "'(0,0)'").replace("$2", "'(8,0)'")
	)))
	.fetch_all(&mut db)
	.await?;
	ensure!(
		plan.iter().any(|line| line.contains("Tid Range Scan")),
		"range reads are not TID range scans: {plan:#?}"
	);
	let (blocks, _) = heap_blocks(&mut db).await?;
	ensure!(blocks > 40, "fixture heap is only {blocks} blocks");

	// A dry run reads every range here and writes nothing.
	let mut dry = options();
	dry.dry_run = true;
	dry.limit_ranges = Some(10_000);
	let outcome = build(Some(&url), &dry, root, &scratch, None, 0, &stop).await?;
	ensure!(outcome.complete && generations(&mut db).await?.is_empty() && !scratch.exists());
	ensure!(outcome.report["rows"] == json!(store.systems.len() + 3));
	ensure!(outcome.report["duplicates"] == json!(0));
	ensure!(outcome.report["projected_scan_seconds"].is_number());

	// A bounded run stops in the scan and stays resumable.
	let mut bounded = options();
	bounded.limit_ranges = Some(2);
	let outcome = build(Some(&url), &bounded, root, &scratch, Some(volume), 0, &stop).await?;
	ensure!(!outcome.complete);
	let checkpoint = state(&scratch)?;
	ensure!(checkpoint.phase == Phase::Scan && checkpoint.next_block == 16);
	ensure!(generations(&mut db).await? == [(1, "building".into())]);
	ensure!(newest_ready(&mut db).await?.is_none());
	ensure!(tiles(&mut db, 1).await?.is_empty());

	// A checkpointed second read of a row is removed by the dedupe phase, and
	// bytes appended after the checkpoint (a torn append) are discarded.
	let mut checkpoint = checkpoint;
	let (&partition, _) = checkpoint
		.partitions
		.iter()
		.find(|(_, p)| p.raw_bytes > 0)
		.context("a scanned partition")?;
	let raw = partition_file(&scratch, "raw", partition);
	let scanned = fs::read(&raw)?;
	let reread = &scanned[..LEAF_RECORD_BYTES];
	fs::write(&raw, [scanned.as_slice(), reread, &[1, 2, 3]].concat())?;
	checkpoint
		.partitions
		.get_mut(&partition)
		.expect("partition")
		.raw_bytes += LEAF_RECORD_BYTES as u64;
	atomic(&scratch.join(STATE), &checkpoint)?;

	// Stop after the first tile batch, as a signal would, then resume.
	let mut interrupted = options();
	interrupted.stop_after_batches = Some(1);
	let outcome = build(
		Some(&url),
		&interrupted,
		root,
		&scratch,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(!outcome.complete && outcome.report["interrupted"] == json!(true));
	ensure!(stop.swap(false, Ordering::Relaxed));
	ensure!(state(&scratch)?.phase >= Phase::Partitions);
	ensure!(!tiles(&mut db, 1).await?.is_empty());
	ensure!(newest_ready(&mut db).await?.is_none());
	let outcome = build(
		Some(&url),
		&options(),
		root,
		&scratch,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete, "{}", outcome.report);
	ensure!(newest_ready(&mut db).await? == Some(1));
	let first_manifest = verify(&mut db, 1, &store).await?;
	ensure!(first_manifest.scan.duplicates == "1");
	let coverage = verify_coverage(&mut db, 1, &store).await?;
	ensure!(
		coverage["landmarks"]
			== json!([{"name": "Colonia", "x": -9530.5, "y": -910.281_25, "z": 19_808.125},
				{"name": "Sol", "x": 10.031_25, "y": 10, "z": 20.031_25}]),
		"{}",
		coverage["landmarks"]
	);
	// The brute-force comparison covered aggregates at every level and leaves
	// above, at and below the partition level.
	let levels: Vec<(i16, i16)> = sqlx::query_as(
		"SELECT DISTINCT level, kind FROM edda_galaxy.explorer_tile WHERE generation = 1 ORDER BY level, kind",
	)
	.fetch_all(&mut db)
	.await?;
	let aggregate_levels: Vec<i16> = levels
		.iter()
		.filter(|(_, kind)| *kind == 1)
		.map(|(level, _)| *level)
		.collect();
	ensure!(
		aggregate_levels == (0..13).collect::<Vec<i16>>(),
		"{levels:?}"
	);
	ensure!(
		[3, 6, 9, 13]
			.iter()
			.all(|level| levels.contains(&(*level, 2))),
		"{levels:?}"
	);

	// A second builder is refused while another session holds the build lock.
	let mut holder = database.connect().await?;
	ensure!(
		sqlx::query_scalar::<_, bool>(LOCK_SQL)
			.fetch_one(&mut holder)
			.await?
	);
	let error = build(
		Some(&url),
		&options(),
		root,
		&dir.path().join("explorer-z"),
		Some(volume),
		0,
		&stop,
	)
	.await
	.err()
	.context("second builder started")?;
	ensure!(
		format!("{error:#}").contains("holds the database lock"),
		"{error:#}"
	);
	drop(holder);
	ensure!(!scratch.join("raw").exists() && !scratch.join("sorted").exists());

	// An uninterrupted build in a fresh scratch writes identical tiles.
	let scratch_b = dir.path().join("explorer-b");
	let outcome = build(
		Some(&url),
		&options(),
		root,
		&scratch_b,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete);
	ensure!(newest_ready(&mut db).await? == Some(2));
	verify(&mut db, 2, &store).await?;
	ensure!(tiles(&mut db, 1).await? == tiles(&mut db, 2).await?);
	ensure!(generations(&mut db).await? == [(1, "ready".into()), (2, "ready".into())]);

	// While generation 3 builds, readers keep generation 2. SIGTERM stops the
	// build at a checkpoint with status 130, and a rerun finishes it.
	let child = tokio::process::Command::new(std::env::current_exe()?)
		.args([
			"--exact",
			"explorer_tiles::tests::explorer_tiles_build_resume_swap_and_prune",
			"--ignored",
			"--nocapture",
		])
		.env(SIGNAL_CHILD, &url)
		.env("EDDA_EXPLORER_TILES_SIGNAL_SCRATCH", &scratch_b)
		.kill_on_drop(true)
		.spawn()?;
	let pid = child.id().context("child pid")?;
	let deadline = Instant::now() + Duration::from_secs(60);
	loop {
		if state(&scratch_b).is_ok_and(|s| s.generation == 3) {
			break;
		}
		ensure!(Instant::now() < deadline, "child build did not start");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	// A few 200 ms ranges into the scan.
	tokio::time::sleep(Duration::from_millis(700)).await;
	ensure!(newest_ready(&mut db).await? == Some(2));
	// SAFETY: signals a child process this test spawned and still owns.
	ensure!(unsafe { libc::kill(i32::try_from(pid)?, libc::SIGTERM) } == 0);
	let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()).await??;
	ensure!(
		output.status.code() == Some(130),
		"child exited {:?}",
		output.status
	);
	let stopped = state(&scratch_b)?;
	ensure!(
		stopped.phase == Phase::Scan
			&& stopped.next_block > 0
			&& stopped.next_block < stopped.end_block
	);
	ensure!(newest_ready(&mut db).await? == Some(2));
	let outcome = build(
		Some(&url),
		&options(),
		root,
		&scratch_b,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete);
	ensure!(newest_ready(&mut db).await? == Some(3));
	verify(&mut db, 3, &store).await?;
	// Publishing 3 keeps 2 as the previous generation and prunes 1.
	ensure!(generations(&mut db).await? == [(2, "ready".into()), (3, "ready".into())]);
	ensure!(tiles(&mut db, 1).await?.is_empty());

	// The disk reserve stops a build before it writes.
	let scratch_c = dir.path().join("explorer-c");
	let error = build(
		Some(&url),
		&options(),
		root,
		&scratch_c,
		Some(volume),
		u64::MAX,
		&stop,
	)
	.await
	.err()
	.context("reserve accepted")?;
	ensure!(format!("{error:#}").contains("RESOURCE STOP"), "{error:#}");
	ensure!(
		generations(&mut db)
			.await?
			.contains(&(4, "building".into()))
	);

	// Another scratch refuses to start while generation 4 is unfinished, and
	// --restart discards it before building a new generation.
	let scratch_d = dir.path().join("explorer-d");
	let error = build(
		Some(&url),
		&options(),
		root,
		&scratch_d,
		Some(volume),
		0,
		&stop,
	)
	.await
	.err()
	.context("unfinished build ignored")?;
	ensure!(format!("{error:#}").contains("--restart"), "{error:#}");
	let mut restart = options();
	restart.restart = true;
	let outcome = build(
		Some(&url),
		&restart,
		root,
		&scratch_d,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete);
	// The discarded number is reused; the old scratch's start time no longer matches.
	ensure!(generations(&mut db).await? == [(3, "ready".into()), (4, "ready".into())]);
	verify(&mut db, 4, &store).await?;
	let distinct: BTreeSet<i64> =
		sqlx::query_scalar("SELECT DISTINCT generation FROM edda_galaxy.explorer_tile")
			.fetch_all(&mut db)
			.await?
			.into_iter()
			.collect();
	ensure!(distinct == BTreeSet::from([3, 4]));
	// The old scratch can no longer resume its discarded generation.
	ensure!(
		build(
			Some(&url),
			&options(),
			root,
			&scratch_c,
			Some(volume),
			0,
			&stop
		)
		.await
		.is_err()
	);

	// An unfinished checkpoint of an earlier release is discarded only on request,
	// and a finished one is ignored.
	let scratch_f = dir.path().join("explorer-f");
	fs::create_dir_all(&scratch_f)?;
	let old =
		|phase: &str| json!({"version": 1, "generation": 9, "phase": phase, "source": "entity"});
	atomic(&scratch_f.join(STATE), &old("scan"))?;
	let error = build(
		Some(&url),
		&options(),
		root,
		&scratch_f,
		Some(volume),
		0,
		&stop,
	)
	.await
	.err()
	.context("old checkpoint resumed")?;
	ensure!(format!("{error:#}").contains("--restart"), "{error:#}");
	let outcome = build(
		Some(&url),
		&restart,
		root,
		&scratch_f,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete);
	atomic(&scratch_f.join(STATE), &old("done"))?;
	let outcome = build(
		Some(&url),
		&options(),
		root,
		&scratch_f,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete);
	verify(&mut db, 6, &store).await?;
	verify_coverage(&mut db, 6, &store).await?;
	let snapshots: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.coverage_snapshot")
		.fetch_one(&mut db)
		.await?;
	ensure!(snapshots == 3, "{snapshots} snapshots are kept");
	drop(db);

	// An empty store publishes one empty root leaf.
	let empty = pg.create_database().await?;
	let mut empty_db = empty.connect().await?;
	edda_galaxy::migrate_online(&mut empty_db).await?;
	edda_galaxy_store::install(&mut empty_db).await?;
	let empty_url = socket_url(&pg, empty.name())?;
	let scratch_e = dir.path().join("explorer-e");
	let outcome = build(
		Some(&empty_url),
		&options(),
		root,
		&scratch_e,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete);
	let stored = tiles(&mut empty_db, 1).await?;
	ensure!(stored.len() == 1 && stored.contains_key(&TileId::ROOT));
	let (_, kind, payload) = &stored[&TileId::ROOT];
	ensure!(*kind == 2);
	ensure!(
		matches!(decode(&decompress(payload)?)?, Tile::Leaf { systems: 0, ref records, .. } if records.is_empty())
	);
	let coverage: Value = sqlx::query_scalar("SELECT data FROM edda_galaxy.coverage_snapshot")
		.fetch_one(&mut empty_db)
		.await?;
	ensure!(
		coverage["systems"] == 0 && coverage["galaxy_grid"].is_null() && coverage["people"] == "0"
	);
	drop(empty_db);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL explorer range proof"]
async fn explorer_scan_halves_a_range_that_times_out() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	edda_galaxy_store::install(&mut db).await?;
	let store = fill(&mut db, Utc::now()).await?;
	let dir = tempfile::tempdir()?;
	let volume = dir.path();
	let stop = AtomicBool::new(false);
	let scratch = dir.path().join("explorer");
	let mut first = options();
	first.limit_ranges = Some(1);
	build(Some(&url), &first, volume, &scratch, Some(volume), 0, &stop).await?;
	ensure!(state(&scratch)?.next_block == 8);
	let mut locker = database.connect().await?;
	sqlx::query("BEGIN").execute(&mut locker).await?;
	sqlx::query("LOCK TABLE galaxy.system IN ACCESS EXCLUSIVE MODE")
		.execute(&mut locker)
		.await?;
	let release = tokio::spawn(async move {
		tokio::time::sleep(Duration::from_millis(2500)).await;
		sqlx::query("COMMIT").execute(&mut locker).await
	});
	let mut slow = options();
	slow.limit_ranges = Some(1);
	slow.statement_timeout_seconds = 1;
	build(Some(&url), &slow, volume, &scratch, Some(volume), 0, &stop).await?;
	release.await??;
	let split = state(&scratch)?.next_block;
	ensure!((9..16).contains(&split), "next block {split}");
	let outcome = build(
		Some(&url),
		&options(),
		volume,
		&scratch,
		Some(volume),
		0,
		&stop,
	)
	.await?;
	ensure!(outcome.complete, "{}", outcome.report);
	verify(&mut db, 1, &store).await?;
	drop(db);
	pg.stop().await
}
