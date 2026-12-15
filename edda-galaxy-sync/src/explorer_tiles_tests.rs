use super::*;
use chrono::{DateTime, TimeDelta, Utc};
use edda_galaxy::explorer::{BUCKETS, GRID, MAX_LEVEL, Tile, decode, decompress};
use edda_test_support::IsolatedPostgres;
use std::collections::BTreeSet;

const SIGNAL_CHILD: &str = "EDDA_EXPLORER_TILES_SIGNAL_CHILD";
const SENTINEL: &str = "0001-01-01T00:00:00.000000000Z";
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
		source: Source::Entity,
		started_at: String::new(),
		midnight: NaiveDate::from_ymd_opt(2026, 12, 13).expect("date"),
		leaf_cap: 10,
		block_size: 8192,
		end_block: 0,
		next_block: 0,
		phase: Phase::Partitions,
		rows: 0,
		outside: 0,
		without_coordinates: 0,
		invalid_keys: 0,
		out_of_line: 0,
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

fn stamp(time: DateTime<Utc>) -> String {
	time.format("%Y-%m-%dT%H:%M:%S%.9fZ").to_string()
}

struct Entity {
	world: &'static str,
	kind: &'static str,
	key: String,
	data: Value,
	provenance: Value,
}

/// Synthetic store and what a correct build must contain.
struct Store {
	rows: Vec<Entity>,
	systems: Vec<System>,
	outside: u64,
	without_coordinates: u64,
	invalid_keys: u64,
}

/// One placed live system with deterministic stamps and population.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_possible_wrap,
	clippy::many_single_char_names,
	reason = "bounded synthetic values; x, y and z are coordinates"
)]
fn place(
	out: &mut Store,
	now: DateTime<Utc>,
	i: u64,
	address: u64,
	coords: [f64; 3],
	next: &mut dyn FnMut() -> u64,
) {
	let [x, y, z] = coords;
	let (stamps, day) = match i % 50 {
		0 => (vec![SENTINEL.to_owned()], UNKNOWN_DAY),
		1 => (vec![], UNKNOWN_DAY),
		2 => (
			vec![
				stamp(now - TimeDelta::days(30)),
				"2100-01-01T00:00:00.000000000Z".into(),
			],
			UNKNOWN_DAY,
		),
		_ => {
			let times: Vec<DateTime<Utc>> = (0..=next() % 3)
				.map(|_| now - TimeDelta::minutes((next() % (4000 * 1440)) as i64 + 1))
				.collect();
			let newest = *times.iter().max().expect("one stamp");
			(
				times.into_iter().map(stamp).collect(),
				day_number(newest.date_naive()),
			)
		}
	};
	let (population, flags) = match i % 10 {
		0 => (Some(json!(12_345)), 3),
		1 => (Some(json!(0)), 1),
		2 => (Some(json!("100")), 0),
		3 => (Some(json!(1.5)), 0),
		_ => (None, 0),
	};
	let mut data = json!({"name": format!("Fixture {address}"), "coords": [x, y, z]});
	if let Some(population) = population {
		data["population"] = population;
	}
	let mut v: Vec<Value> = stamps
		.iter()
		.map(|s| json!([s, "hash", "fixture"]))
		.collect();
	if i.is_multiple_of(3) {
		// A plotted route does not make a system seen.
		v.push(json!([stamp(now), "hash", "route:fixture"]));
	}
	out.rows.push(Entity {
		world: "live",
		kind: "system",
		key: address.to_string(),
		data,
		provenance: json!({"x": {}, "v": v}),
	});
	out.systems.push(System {
		address,
		x: x as f32,
		y: y as f32,
		z: z as f32,
		day,
		flags,
	});
}

#[expect(clippy::cast_precision_loss, reason = "bounded synthetic values")]
fn store(now: DateTime<Utc>) -> Store {
	let mut next = splitmix(11);
	let mut out = Store {
		rows: Vec::new(),
		systems: Vec::new(),
		outside: 0,
		without_coordinates: 0,
		invalid_keys: 0,
	};
	let snap = |value: u64, spread: f64| ((value % 1_000_000) as f64 / 1_000_000. - 0.5) * spread;
	let grid = |v: f64| (v * 32.).round() / 32.;
	for i in 0..2500 {
		// A dense bubble around Sol: deep subtrees inside one partition.
		let coords = [snap(next(), 60.), snap(next(), 40.), snap(next(), 60.)].map(grid);
		place(&mut out, now, i, 1_000_000 + i * 7919, coords, &mut next);
	}
	for i in 0..2500 {
		// A sparse disc: many partitions, leaves above level 6.
		let coords = [
			snap(next(), 80_000.),
			snap(next(), 2000.),
			snap(next(), 70_000.) + 25_000.,
		]
		.map(grid);
		place(&mut out, now, i, (1 << 40) + i * 104_729, coords, &mut next);
	}
	for i in 0..40 {
		// One 0.25 ly column taller than the leaf cap reaches the maximum level.
		place(
			&mut out,
			now,
			i,
			50_000 + i,
			[10.031_25, i as f64, 20.031_25],
			&mut next,
		);
	}
	place(&mut out, now, 5, (1 << 63) + 5, [1.5, 2.5, 3.5], &mut next);
	place(
		&mut out,
		now,
		6,
		u64::MAX - 1,
		[-9530.5, -910.281_25, 19_808.125],
		&mut next,
	);
	let mut extra = |key: &str, data: Value| {
		out.rows.push(Entity {
			world: "live",
			kind: "system",
			key: key.into(),
			data,
			provenance: json!({"x": {}, "v": [[stamp(now), "h", "s"]]}),
		});
	};
	extra("not-a-number", json!({"coords": [0, 0, 0]}));
	extra("101", json!({"name": "No coordinates"}));
	extra("102", json!({"coords": [1, null, 2]}));
	extra("103", json!({"coords": ["1", "2", "3"]}));
	extra("104", json!({"coords": [70_000, 0, 0]}));
	extra("105", json!({"coords": [0, 0, -40_000]}));
	extra("106", json!({"coords": [1e30, 0, 0]}));
	out.invalid_keys = 1;
	out.without_coordinates = 3;
	out.outside = 3;
	for (world, kind) in [("legacy", "system"), ("live", "station"), ("live", "body")] {
		out.rows.push(Entity {
			world,
			kind,
			key: "200".into(),
			data: json!({"coords": [0, 0, 0]}),
			provenance: json!({"x": {}, "v": []}),
		});
	}
	out.systems.sort_by_key(|s| s.address);
	out
}

async fn load_store(db: &mut PgConnection, store: &Store) -> Result<()> {
	for chunk in store.rows.chunks(1000) {
		let worlds: Vec<&str> = chunk.iter().map(|e| e.world).collect();
		let kinds: Vec<&str> = chunk.iter().map(|e| e.kind).collect();
		let keys: Vec<&str> = chunk.iter().map(|e| e.key.as_str()).collect();
		let data: Vec<String> = chunk.iter().map(|e| e.data.to_string()).collect();
		let provenance: Vec<String> = chunk.iter().map(|e| e.provenance.to_string()).collect();
		sqlx::query(
			"INSERT INTO edda_galaxy.entity (world, kind, key, data, provenance)
			SELECT w, k, key, d::jsonb, p::jsonb
			FROM unnest($1::text[], $2::text[], $3::text[], $4::text[], $5::text[]) AS t(w, k, key, d, p)",
		)
		.bind(&worlds)
		.bind(&kinds)
		.bind(&keys)
		.bind(&data)
		.bind(&provenance)
		.execute(&mut *db)
		.await?;
	}
	Ok(())
}

/// Puts the placed systems of `store` and one outside the map in `galaxy.system`,
/// and returns what a build from there must contain.
async fn typed_store(db: &mut PgConnection, store: &Store) -> Result<Store> {
	// No address of the game needs the highest bit.
	let systems: Vec<System> = store
		.systems
		.iter()
		.filter(|s| i64::try_from(s.address).is_ok())
		.copied()
		.collect();
	let outside = System {
		x: 70_000.,
		..system(99, 1)
	};
	for s in systems.iter().chain([&outside]) {
		let known = (s.day != UNKNOWN_DAY).then_some(i32::from(s.day));
		let population = match s.flags {
			0 => None,
			1 => Some(0_i64),
			_ => Some(5),
		};
		sqlx::query(
			"INSERT INTO galaxy.system (address, updated_at, x, y, z, population)
			VALUES ($1, coalesce(timestamptz '2014-01-01 00:00+00' + $2 * interval '24 hours', '2100-01-01 00:00+00'),
				$3, $4, $5, $6)",
		)
		.bind(i64::try_from(s.address)?)
		.bind(known)
		.bind(s.x)
		.bind(s.y)
		.bind(s.z)
		.bind(population)
		.execute(&mut *db)
		.await?;
	}
	Ok(Store {
		rows: Vec::new(),
		systems,
		outside: 1,
		without_coordinates: 0,
		invalid_keys: 0,
	})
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
		manifest.without_coordinates == store.without_coordinates.to_string(),
		"manifest without coordinates"
	);
	ensure!(
		manifest.scan.invalid_keys == store.invalid_keys.to_string(),
		"invalid keys"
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
	edda_galaxy::migrate(&mut db).await?;
	let store = store(Utc::now());
	load_store(&mut db, &store).await?;
	sqlx::query("ANALYZE edda_galaxy.entity")
		.execute(&mut db)
		.await?;
	let plan: Vec<String> = sqlx::query_scalar(&format!(
		"EXPLAIN {}",
		Source::Entity
			.scan()
			.replace("$1", "'(0,0)'")
			.replace("$2", "'(8,0)'")
	))
	.fetch_all(&mut db)
	.await?;
	ensure!(
		plan.iter().any(|line| line.contains("Tid Range Scan")),
		"range reads are not TID range scans: {plan:#?}"
	);
	let (blocks, _) = heap_blocks(&mut db, Source::Entity).await?;
	ensure!(blocks > 40, "fixture heap is only {blocks} blocks");

	let dir = tempfile::tempdir()?;
	let volume = dir.path();
	let stop = AtomicBool::new(false);
	let scratch = dir.path().join("explorer-a");

	// A dry run reads every range here and writes nothing.
	let mut dry = options();
	dry.dry_run = true;
	dry.limit_ranges = Some(10_000);
	let outcome = build(Some(&url), &dry, &scratch, None, 0, &stop).await?;
	ensure!(outcome.complete && generations(&mut db).await?.is_empty() && !scratch.exists());
	ensure!(outcome.report["rows"] == json!(store.rows.len() - 3));
	ensure!(outcome.report["duplicates"] == json!(0));
	ensure!(outcome.report["projected_scan_seconds"].is_number());

	// A bounded run stops in the scan and stays resumable.
	let mut bounded = options();
	bounded.limit_ranges = Some(2);
	let outcome = build(Some(&url), &bounded, &scratch, Some(volume), 0, &stop).await?;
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
	let outcome = build(Some(&url), &interrupted, &scratch, Some(volume), 0, &stop).await?;
	ensure!(!outcome.complete && outcome.report["interrupted"] == json!(true));
	ensure!(stop.swap(false, Ordering::Relaxed));
	ensure!(state(&scratch)?.phase >= Phase::Partitions);
	ensure!(!tiles(&mut db, 1).await?.is_empty());
	ensure!(newest_ready(&mut db).await?.is_none());
	let outcome = build(Some(&url), &options(), &scratch, Some(volume), 0, &stop).await?;
	ensure!(outcome.complete, "{}", outcome.report);
	ensure!(newest_ready(&mut db).await? == Some(1));
	let first_manifest = verify(&mut db, 1, &store).await?;
	ensure!(first_manifest.scan.duplicates == "1");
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
		[2, 6, 9, 13]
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
	let outcome = build(Some(&url), &options(), &scratch_b, Some(volume), 0, &stop).await?;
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
	let outcome = build(Some(&url), &options(), &scratch_b, Some(volume), 0, &stop).await?;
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
	let error = build(Some(&url), &options(), &scratch_d, Some(volume), 0, &stop)
		.await
		.err()
		.context("unfinished build ignored")?;
	ensure!(format!("{error:#}").contains("--restart"), "{error:#}");
	let mut restart = options();
	restart.restart = true;
	let outcome = build(Some(&url), &restart, &scratch_d, Some(volume), 0, &stop).await?;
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
		build(Some(&url), &options(), &scratch_c, Some(volume), 0, &stop)
			.await
			.is_err()
	);

	// Once the typed tables are filled, a build reads them instead.
	edda_galaxy_store::install(&mut db).await?;
	ensure!(Source::find(&mut db).await? == Source::Entity);
	let typed = typed_store(&mut db, &store).await?;
	ensure!(Source::find(&mut db).await? == Source::Typed);
	let scratch_f = dir.path().join("explorer-f");
	let outcome = build(Some(&url), &options(), &scratch_f, Some(volume), 0, &stop).await?;
	ensure!(outcome.complete && outcome.report["source"] == json!("galaxy.system"));
	verify(&mut db, 5, &typed).await?;
	drop(db);

	// An empty store publishes one empty root leaf.
	let empty = pg.create_database().await?;
	let mut empty_db = empty.connect().await?;
	edda_galaxy::migrate(&mut empty_db).await?;
	let empty_url = socket_url(&pg, empty.name())?;
	let scratch_e = dir.path().join("explorer-e");
	let outcome = build(
		Some(&empty_url),
		&options(),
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
	drop(empty_db);
	pg.stop().await
}

/// Live systems shaped like the store's: most carry one Spansh stamp and a few
/// small fields; EDDN-visited populated systems carry faction lists and several
/// stamps with SHA-256 evidence, and some carry long signal lists.
#[expect(
	clippy::cast_precision_loss,
	clippy::too_many_lines,
	reason = "bounded synthetic values; one store with every row shape"
)]
fn toast_store(now: DateTime<Utc>, count: u64) -> Store {
	let mut next = splitmix(23);
	let mut out = Store {
		rows: Vec::new(),
		systems: Vec::new(),
		outside: 0,
		without_coordinates: 0,
		invalid_keys: 0,
	};
	let hex = |next: &mut dyn FnMut() -> u64| {
		let words = [next(), next(), next(), next()];
		format!(
			"{:016x}{:016x}{:016x}{:016x}",
			words[0], words[1], words[2], words[3]
		)
	};
	for i in 0..count {
		let coords = [
			((next() % 100_000) as f64 - 50_000.) / 32.,
			((next() % 10_000) as f64 - 5_000.) / 32.,
			((next() % 100_000) as f64) / 32.,
		];
		let mut data = json!({"name": format!("Synthetic {i}"), "coords": coords,
			"bodyCount": next() % 40, "mainStar": "K (Yellow-Orange) Star"});
		let spansh = json!([
			stamp(now - TimeDelta::days(200)),
			hex(&mut next),
			hex(&mut next)
		]);
		let mut versions = vec![spansh];
		let mut exceptions = serde_json::Map::new();
		let mut flags = 0;
		if i % 7 == 0 {
			let factions: Vec<Value> = (0..7)
				.map(|f| {
					json!({"Name": format!("Faction {} of {i}", next() % 10_000), "FactionState": "None",
						"Government": "Corporate", "Influence": (next() % 1000) as f64 / 1000.,
						"Allegiance": "Federation", "Happiness": "$Faction_HappinessBand2;",
						"ActiveStates": [{"State": "Boom"}], "RecoveringStates": [{"State": "Election", "Trend": 0}],
						"PendingStates": [{"State": "Expansion", "Trend": f}]})
				})
				.collect();
			for (field, value) in [
				("population", json!(next() % 10_000_000 + 1)),
				("allegiance", json!("Federation")),
				("primaryEconomy", json!("$economy_Industrial;")),
				("secondaryEconomy", json!("$economy_Refinery;")),
				("government", json!("$government_Corporate;")),
				("security", json!("$SYSTEM_SECURITY_medium;")),
				("factions", json!(factions)),
				("controllingFaction", json!({"Name": "Faction 1"})),
			] {
				data[field] = value;
			}
			flags = 3;
			for (k, fields) in [
				&[
					"allegiance",
					"primaryEconomy",
					"government",
					"security",
					"population",
					"factions",
				][..],
				&["secondaryEconomy", "controllingFaction"],
				&["name", "coords"],
			]
			.into_iter()
			.enumerate()
			{
				versions.push(json!([
					stamp(now - TimeDelta::hours(i64::try_from(k).expect("small") + 1)),
					hex(&mut next),
					"eddn-live"
				]));
				for field in fields {
					exceptions.insert((*field).into(), json!(k + 1));
				}
			}
			if i % 91 == 0 {
				let signals: Vec<Value> = (0..150)
					.map(|s| {
						json!({"SignalName": format!("CARRIER {s:03}-{:03}", next() % 1000),
						"SignalType": "FleetCarrier", "IsStation": true, "timestamp": stamp(now)})
					})
					.collect();
				data["signals"] = json!(signals);
			}
		}
		let newest = if exceptions.is_empty() {
			now - TimeDelta::days(200)
		} else {
			now - TimeDelta::hours(1)
		};
		out.rows.push(Entity {
			world: "live",
			kind: "system",
			key: (1_000 + i).to_string(),
			data,
			provenance: json!({"x": exceptions, "v": versions}),
		});
		#[expect(clippy::cast_possible_truncation, reason = "synthetic coordinates")]
		out.systems.push(System {
			address: 1_000 + i,
			x: coords[0] as f32,
			y: coords[1] as f32,
			z: coords[2] as f32,
			day: day_number(newest.date_naive()),
			flags,
		});
	}
	out.systems.sort_by_key(|s| s.address);
	out
}

/// Shared buffers the scan statement touches over the whole heap.
/// Returns the buffers touched and the rows returned.
async fn scan_buffers(db: &mut PgConnection, sql: &str, blocks: u64) -> Result<(u64, u64)> {
	let plan: Value = sqlx::query_scalar(&format!(
		"EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {}",
		sql.replace("$1::text::tid", "'(0,0)'::tid")
			.replace("$2::text::tid", &format!("'({blocks},0)'::tid"))
	))
	.fetch_one(db)
	.await?;
	let top = &plan[0]["Plan"];
	let hit = top["Shared Hit Blocks"].as_u64().context("hit blocks")?;
	let read = top["Shared Read Blocks"].as_u64().context("read blocks")?;
	let rows = top["Actual Rows"].as_f64().context("rows")?;
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		reason = "a row count"
	)]
	Ok((hit + read, rows as u64))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL explorer scan TOAST proof"]
async fn explorer_scan_reads_out_of_line_rows_once() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let store = toast_store(Utc::now(), 12_000);
	load_store(&mut db, &store).await?;
	sqlx::query("VACUUM ANALYZE edda_galaxy.entity")
		.execute(&mut db)
		.await?;
	let (blocks, _) = heap_blocks(&mut db, Source::Entity).await?;
	let (data, provenance, compressed): (i64, i64, i64) = sqlx::query_as(
		"SELECT count(*) FILTER (WHERE pg_column_toast_chunk_id(data) IS NOT NULL),
			count(*) FILTER (WHERE pg_column_toast_chunk_id(provenance) IS NOT NULL),
			count(*) FILTER (WHERE pg_column_compression(data) IS NOT NULL)
		FROM edda_galaxy.entity",
	)
	.fetch_one(&mut db)
	.await?;
	// Faction and signal lists push some `data` out of line; provenance with
	// SHA-256 evidence neither compresses nor is the largest column.
	ensure!(
		data > 50 && provenance == 0 && compressed > data,
		"{data} {provenance} {compressed}"
	);
	let out_of_line = u64::try_from(data)?;
	// Each out-of-line row costs a few TOAST buffers (index and chunk) for
	// each of its two fetches, not one fetch per expression.
	let (buffers, _) = scan_buffers(&mut db, Source::Entity.scan(), blocks).await?;
	ensure!(
		buffers <= blocks + 8 * out_of_line,
		"scan touched {buffers} buffers for {blocks} heap blocks and {out_of_line} out-of-line rows"
	);

	let dir = tempfile::tempdir()?;
	let volume = dir.path();
	let stop = AtomicBool::new(false);
	let scratch = dir.path().join("explorer");
	let mut dry = options();
	dry.dry_run = true;
	dry.limit_ranges = Some(10_000);
	let outcome = build(Some(&url), &dry, &scratch, None, 0, &stop).await?;
	ensure!(
		outcome.report["out_of_line_rows"] == json!(out_of_line),
		"{}",
		outcome.report
	);

	// A range read that times out, here behind a held lock, is retried over
	// a shorter range instead of failing the build.
	let mut first = options();
	first.limit_ranges = Some(1);
	build(Some(&url), &first, &scratch, Some(volume), 0, &stop).await?;
	ensure!(state(&scratch)?.next_block == 8);
	let mut locker = database.connect().await?;
	sqlx::query("BEGIN").execute(&mut locker).await?;
	sqlx::query("LOCK TABLE edda_galaxy.entity IN ACCESS EXCLUSIVE MODE")
		.execute(&mut locker)
		.await?;
	let release = tokio::spawn(async move {
		tokio::time::sleep(Duration::from_millis(2500)).await;
		sqlx::query("COMMIT").execute(&mut locker).await
	});
	let mut slow = options();
	slow.limit_ranges = Some(1);
	slow.statement_timeout_seconds = 1;
	build(Some(&url), &slow, &scratch, Some(volume), 0, &stop).await?;
	release.await??;
	let split = state(&scratch)?.next_block;
	ensure!((9..16).contains(&split), "next block {split}");

	let outcome = build(Some(&url), &options(), &scratch, Some(volume), 0, &stop).await?;
	ensure!(outcome.complete, "{}", outcome.report);
	ensure!(
		outcome.report["out_of_line"] == json!(out_of_line),
		"{}",
		outcome.report
	);
	verify(&mut db, 1, &store).await?;
	drop(db);
	pg.stop().await
}
