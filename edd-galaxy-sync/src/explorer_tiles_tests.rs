use super::{
	builder::{Builder, Outcome, build},
	estimate,
	format::Format,
	nodes::NodeCounts,
	options::{Action, Args, BuildOptions},
	publication, publish_command, removal, run,
	scan::{Read, place_row},
	scratch::{self, dedupe, partition_file, read_records, read_summary},
	state::{
		PartitionState, Phase, STATE, STATE_VERSION, State, current_state, save_state, stored_state,
	},
};
use crate::{database::tiles as stored, guard::ResourceGuard};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use edd_eddn::storage::{atomic, load};
use edd_galaxy::explorer::{
	self, AgeEdges, BUCKETS, Encoded, FORMAT, GRID, LEAF_RECORD_BYTES, MAX_LEVEL, Manifest,
	PARTITION_LEVEL, Pyramid, System, Tile, TileCounts, TileId, UNKNOWN_DAY, day_number, decode,
	decompress, v2,
	v3::{self, UnscannedCheck},
};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
	path::Path,
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};

const SIGNAL_CHILD: &str = "EDDINGTON_EXPLORER_TILES_SIGNAL_CHILD";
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

fn initial_state() -> State {
	State {
		version: STATE_VERSION,
		codec: Format::new(FORMAT, UnscannedCheck::Bodies).expect("format 1"),
		raw: BTreeMap::new(),
		next_bucket: 0,
		duplicates: 0,
		without_coordinates: 0,
		top_digest: [0; 32],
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
		range_blocks: None,
		partitions: BTreeMap::new(),
		top_tiles: TileCounts::default(),
		top_payload_bytes: 0,
		completed_at: None,
	}
}

#[test]
fn node_counts_choose_partitions_below_large_ancestors() {
	let mut state = initial_state();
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
pub(crate) struct Store {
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
pub(crate) async fn fill(db: &mut PgConnection, now: DateTime<Utc>) -> Result<Store> {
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
		format: FORMAT,
		unscanned_check: UnscannedCheck::Bodies,
		confirm_compatible_reader: false,
		publish_generation: None,
		stop_before: None,
		scratch: None,
		allow_lower_format: false,
		range_blocks: Some(8),
		rest_percent: 0,
		delay_ms: 0,
		limit_ranges: None,
		dry_run: false,
		restart: false,
		statement_timeout_seconds: 20,
		leaf_cap: LEAF_CAP,
		stop_after_batches: None,
	}
}

pub(crate) fn socket_url(pg: &IsolatedPostgres, name: &str) -> Result<String> {
	let options = pg.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(name);
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("socket path")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	Ok(url.into())
}

pub(crate) async fn newest_ready(db: &mut PgConnection) -> Result<Option<i64>> {
	// The Bun manifest feed's selection (apps/edd-ui/src/explorer.ts).
	Ok(sqlx::query_scalar(
		"SELECT generation FROM edda_galaxy.explorer_generation \
		WHERE status = 'ready' \
		AND NOT (manifest @> '{\"withdrawn\":true}') \
		ORDER BY generation DESC LIMIT 1",
	)
	.fetch_optional(db)
	.await?)
}

pub(crate) async fn generations(db: &mut PgConnection) -> Result<Vec<(i64, String)>> {
	Ok(sqlx::query_as(
		"SELECT generation, status \
		FROM edda_galaxy.explorer_generation ORDER BY generation",
	)
	.fetch_all(db)
	.await?)
}

async fn tiles(
	db: &mut PgConnection,
	generation: i64,
) -> Result<BTreeMap<TileId, (i64, i16, Vec<u8>)>> {
	let rows: Vec<(i16, i32, i32, i64, i16, Vec<u8>)> = sqlx::query_as(
		"SELECT level, x, z, systems, kind, payload \
		FROM edda_galaxy.explorer_tile WHERE generation = $1",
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
	};
	let mut build = options();
	// The scan reads six ranges, so these delays keep it running for ten seconds.
	build.delay_ms = 2_000;
	build.scratch = Some(scratch.into());
	let args = Args {
		action: Action::Build(build),
	};
	match run(&args, root, Some(url), &guard).await {
		Err(error) if crate::interrupt::import_interrupted(&error) => std::process::exit(130),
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
		let scratch = std::env::var("EDDINGTON_EXPLORER_TILES_SIGNAL_SCRATCH")?;
		return signal_child(&url, Path::new(&scratch)).await;
	}
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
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
		format!("{error:#}").contains("run `eddington galaxy migrate`"),
		"{error:#}"
	);
	edd_galaxy_store::install(&mut db).await?;
	let store = fill(&mut db, Utc::now()).await?;
	sqlx::query("ANALYZE galaxy.system")
		.execute(&mut db)
		.await?;
	let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"EXPLAIN {}",
		include_str!("database/explorer_scan.sql")
			.replace("$1", "'(0,0)'")
			.replace("$2", "'(8,0)'")
	)))
	.fetch_all(&mut db)
	.await?;
	ensure!(
		plan.iter().any(|line| line.contains("Tid Range Scan")),
		"range reads are not TID range scans: {plan:#?}"
	);
	let (blocks, _) = stored::heap_blocks(&mut db).await?;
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
	let (&partition, length) = checkpoint
		.raw
		.iter_mut()
		.find(|(_, bytes)| **bytes > 0)
		.context("scanned bucket")?;
	let raw = partition_file(&scratch, "raw", partition);
	let scanned = fs::read(&raw)?;
	let reread = &scanned[..LEAF_RECORD_BYTES];
	fs::write(&raw, [scanned.as_slice(), reread, &[1, 2, 3]].concat())?;
	*length += LEAF_RECORD_BYTES as u64;
	checkpoint.rows += 1;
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
		"SELECT DISTINCT level, kind FROM edda_galaxy.explorer_tile \
		WHERE generation = 1 ORDER BY level, kind",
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
	ensure!(stored::lock(&mut holder).await?);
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
		.env("EDDINGTON_EXPLORER_TILES_SIGNAL_SCRATCH", &scratch_b)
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
	// The first range is read by now, and most of the scan's delays are left.
	tokio::time::sleep(Duration::from_secs(2)).await;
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
	edd_galaxy::migrate(&mut empty_db).await?;
	edd_galaxy_store::install(&mut empty_db).await?;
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

/// A read that waits is given up when its time is over, and the build stops where it was.
async fn a_stopped_read_is_not_a_failure(url: &str, volume: &Path, scratch: &Path) -> Result<()> {
	let before = state(scratch)?.next_block;
	let mut locker = crate::database::connect(Some(url)).await?;
	sqlx::raw_sql("BEGIN; LOCK TABLE galaxy.body IN ACCESS EXCLUSIVE MODE")
		.execute(&mut locker)
		.await?;
	let mut waiting = options();
	waiting.format = v3::FORMAT;
	waiting.dry_run = true;
	waiting.range_blocks = Some(8);
	waiting.statement_timeout_seconds = 1;
	let stop = AtomicBool::new(false);
	let work = build(Some(url), &waiting, volume, scratch, Some(volume), 0, &stop);
	let asked = async {
		tokio::time::sleep(Duration::from_millis(500)).await;
		stop.store(true, Ordering::Relaxed);
	};
	let (outcome, ()) = tokio::join!(work, asked);
	ensure!(!outcome?.complete);
	ensure!(state(scratch)?.next_block == before);
	crate::database::close(locker).await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL explorer range proof"]
async fn explorer_scan_halves_a_range_that_times_out() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy_store::install(&mut db).await?;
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
		// Counts from when the build starts to wait, which on a busy computer is late.
		let waiting = "SELECT EXISTS (SELECT FROM pg_locks WHERE NOT granted)";
		while !sqlx::query_scalar(waiting).fetch_one(&mut locker).await? {
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		tokio::time::sleep(Duration::from_millis(1500)).await;
		sqlx::query("COMMIT").execute(&mut locker).await
	});
	let mut slow = options();
	slow.limit_ranges = Some(1);
	slow.statement_timeout_seconds = 1;
	build(Some(&url), &slow, volume, &scratch, Some(volume), 0, &stop).await?;
	release.await??;
	let halved = state(&scratch)?;
	let split = halved.next_block;
	ensure!((9..16).contains(&split), "next block {split}");
	// The next run asks for as much as the disk could give.
	ensure!(halved.range_blocks == Some(split - 8));
	build(Some(&url), &first, volume, &scratch, Some(volume), 0, &stop).await?;
	ensure!(state(&scratch)?.next_block == split + split - 8);
	a_stopped_read_is_not_a_failure(&url, volume, &scratch).await?;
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

#[test]
fn height_scratch_matches_shared_fixtures_and_rejects_other_bindings() -> Result<()> {
	let mut checkpoint = initial_state();
	let codec = Format::new(v2::FORMAT, UnscannedCheck::Bodies)?;
	checkpoint.codec = codec;
	let pyramid = Pyramid::new(AgeEdges::new(checkpoint.midnight)?);
	let golden: Value =
		serde_json::from_str(include_str!("../../fixtures/explorer/golden-v2.json"))?;
	assert_eq!(
		checkpoint.stored_manifest()?["height_edges_ly"],
		golden["manifest"]["height_edges_ly"]
	);
	let mut bad = serde_json::to_value(&checkpoint)?;
	bad["codec"]["height_edges_ly"][0] = json!(-4095);
	current_state(bad).unwrap_err();
	let fixtures = [
		(
			[-600., 600., -600., 600., -600., 600., -600., 600.],
			include_bytes!("../../fixtures/explorer/aggregate-layers-v2.bin").as_slice(),
		),
		(
			[-1200., 1200., 0., 0., 0., 0., 0., 0.],
			include_bytes!("../../fixtures/explorer/aggregate-center-v2.bin").as_slice(),
		),
	];
	for (ys, expected) in fixtures {
		let rows: Vec<_> = (0..)
			.zip(ys)
			.map(|(address, y)| System {
				x: -65536.,
				y,
				z: -32768.,
				..system(address, UNKNOWN_DAY)
			})
			.collect();
		let mut bytes = codec.header(0);
		codec
			.summarize(&pyramid, &rows, PARTITION_LEVEL - 1)?
			.append(&mut bytes);
		let mut cells = codec.restore(0, &bytes)?;
		let mut tiles = Vec::new();
		for level in (0..PARTITION_LEVEL).rev() {
			cells = cells.aggregate(TileId { level, x: 0, z: 0 }, 1, &mut tiles)?;
		}
		assert_eq!(
			decompress(&tiles.last().context("root")?.payload)?,
			expected
		);
		assert!(
			Format::new(FORMAT, UnscannedCheck::Bodies)?
				.restore(0, &bytes)
				.is_err()
		);
		assert!(codec.restore(1, &bytes).is_err());
		assert!(codec.restore(0, &bytes[1..]).is_err());
		let mut corrupt = bytes.clone();
		corrupt[codec.header(0).len() - 1] ^= 1;
		assert!(codec.restore(0, &corrupt).is_err());
		*bytes.last_mut().context("last count")? ^= 1;
		assert!(codec.restore(0, &bytes).is_err());
	}
	Ok(())
}

#[test]
fn unscanned_scratch_round_trips_and_binds_its_check() -> Result<()> {
	let mut checkpoint = initial_state();
	let codec = Format::new(v3::FORMAT, UnscannedCheck::Totals)?;
	checkpoint.codec = codec;
	let pyramid = Pyramid::new(AgeEdges::new(checkpoint.midnight)?);
	let rows: Vec<_> = (0..40)
		.map(|i| System {
			x: -65536.,
			z: -32768.,
			flags: if i % 4 == 0 { v3::UNSCANNED } else { 0 },
			..system(i, UNKNOWN_DAY)
		})
		.collect();
	let mut bytes = codec.header(0);
	codec
		.summarize(&pyramid, &rows, PARTITION_LEVEL - 1)?
		.append(&mut bytes);
	assert_eq!(bytes.len(), codec.header(0).len() + codec.record_size());
	let mut again = codec.header(0);
	codec.restore(0, &bytes)?.append(&mut again);
	assert_eq!(bytes, again);
	assert!(
		Format::new(v2::FORMAT, UnscannedCheck::Bodies)?
			.restore(0, &bytes)
			.is_err()
	);
	let stored = serde_json::to_value(&checkpoint)?;
	assert_eq!(stored["codec"]["unscanned_check"], "totals");
	assert_eq!(current_state(stored)?.codec, codec);
	// Checkpoints of the other formats stay as they were.
	let old = serde_json::to_value(Format::new(v2::FORMAT, UnscannedCheck::Totals)?)?;
	assert!(old.get("unscanned_check").is_none());
	Ok(())
}

fn synthetic_scratch(dir: &Path, checkpoint: &mut State, rows: &[System]) -> Result<()> {
	fs::create_dir_all(dir.join("raw"))?;
	let mut buckets = BTreeMap::<u16, Vec<u8>>::new();
	for row in rows {
		buckets
			.entry(scratch::bucket(row.address))
			.or_default()
			.extend(row.to_bytes());
	}
	for (bucket, bytes) in buckets {
		checkpoint.raw.insert(bucket, bytes.len() as u64);
		fs::write(partition_file(dir, "raw", bucket), bytes)?;
	}
	checkpoint.rows = rows.len() as u64;
	checkpoint.phase = Phase::Dedupe;
	save_state(dir, checkpoint)
}

fn synthetic_tiles(dir: &Path, checkpoint: &State, pyramid: &Pyramid) -> Result<Vec<Encoded>> {
	let counts = NodeCounts::new(checkpoint);
	let mut tiles = Vec::new();
	for partition in counts.roots(pyramid.leaf_cap) {
		let id = TileId::of_partition(partition);
		let rows = read_records(&partition_file(dir, "sorted", partition), counts.get(id))?;
		checkpoint.codec.subtree(pyramid, id, &rows, &mut |tile| {
			tiles.push(tile);
			Ok(())
		})?;
	}
	scratch::top_node(dir, TileId::ROOT, checkpoint, &counts, pyramid, &mut tiles)?;
	Ok(tiles)
}

/// Direct bins over all input rows, including those absent from the truncated leaf.
fn verify_profiles(tiles: &[Encoded], retained: &[System], pyramid: &Pyramid) -> Result<()> {
	let mut levels = BTreeSet::new();
	let mut truncated = false;
	for encoded in tiles {
		let id = encoded.id;
		let tile = v2::decode(&decompress(&encoded.payload)?)?;
		assert_eq!(tile.id(), id);
		assert_eq!(tile.systems(), encoded.systems);
		match tile {
			v2::Tile::Leaf {
				truncated: cut,
				records,
				systems,
				..
			} => {
				let rows: Vec<_> = retained.iter().filter(|s| inside(id, s)).copied().collect();
				assert_eq!(rows.len() as u64, systems);
				assert_eq!(records, rows[..rows.len().min(explorer::MAX_LEAF_RECORDS)]);
				assert_eq!(cut, rows.len() > records.len());
				truncated |= cut;
			}
			v2::Tile::Aggregate { cells, systems, .. } => {
				levels.insert(id.level);
				let mut direct = BTreeMap::<u16, (v2::Heights, [u32; BUCKETS], u32)>::new();
				for row in retained.iter().filter(|s| inside(id, s)) {
					let (x, z) = row.fine().context("placed")?.cell(id.level);
					let index = u16::try_from(z % GRID * GRID + x % GRID)?;
					let (heights, ages, populated) = direct.entry(index).or_default();
					let band = v2::HEIGHT_EDGES_LY
						.iter()
						.filter(|&&e| row.y >= f32::from(e))
						.count();
					heights[band] += 1;
					ages[pyramid.edges.bucket(row.day)] += 1;
					*populated += u32::from(row.populated());
				}
				let mut total = 0;
				for cell in cells {
					let (heights, ages, populated) =
						direct.remove(&cell.base.index).context("unexpected cell")?;
					assert_eq!(cell.heights, heights);
					assert_eq!(cell.base.systems, heights.iter().sum::<u32>());
					assert_eq!(cell.base.ages, ages);
					assert_eq!(cell.base.populated, populated);
					total += u64::from(cell.base.systems);
				}
				assert!(direct.is_empty());
				assert_eq!(total, systems);
			}
		}
	}
	assert_eq!(levels, (0..MAX_LEVEL).collect());
	assert!(truncated);
	Ok(())
}

fn dense_column() -> Vec<System> {
	let mut retained = Vec::new();
	for i in 0..=explorer::MAX_LEAF_RECORDS {
		let y = if i == explorer::MAX_LEAF_RECORDS {
			6000.
		} else if i % v2::BANDS == 0 {
			-5000.
		} else {
			f32::from(v2::HEIGHT_EDGES_LY[i % v2::BANDS - 1])
		};
		retained.push(System {
			y,
			flags: if i % 3 == 0 { 3 } else { 0 },
			..system(i as u64, if i % 2 == 0 { UNKNOWN_DAY } else { 1234 })
		});
	}
	for (address, x) in (u64::MAX - 3..=u64::MAX).zip([-0.25, 2048., 2047.75, 60000.]) {
		retained.push(System {
			x,
			y: 128.,
			..system(address, UNKNOWN_DAY)
		});
	}
	retained
}

#[test]
fn streaming_height_build_deduplicates_before_truncation_and_estimates_space() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let dir = temp.path();
	let stop = AtomicBool::new(false);
	let mut checkpoint = initial_state();
	let codec = Format::new(v2::FORMAT, UnscannedCheck::Bodies)?;
	checkpoint.codec = codec;
	let mut pyramid = Pyramid::new(AgeEdges::new(checkpoint.midnight)?);
	pyramid.leaf_cap = checkpoint.leaf_cap;
	let retained = dense_column();
	let mut rows = vec![
		System {
			x: 60000.,
			y: 1400.,
			..system(0, 9)
		},
		system(1, 0),
	];
	rows.extend(&retained);
	synthetic_scratch(dir, &mut checkpoint, &rows)?;
	for coords in [
		[None, Some(1.), Some(1.)],
		[Some(0.), Some(f32::NAN), Some(0.)],
	] {
		assert!(matches!(place_row(3, coords, 0, 0), Read::Missing));
		checkpoint.without_coordinates += 1;
		checkpoint.rows += 1;
	}
	assert!(scratch::redistribute(dir, &mut checkpoint, u64::MAX, &stop).is_err());
	assert_eq!(checkpoint.next_bucket, 0);
	scratch::redistribute(dir, &mut checkpoint, 0, &stop)?;
	assert_eq!(checkpoint.duplicates, 2);
	let raw: u64 = checkpoint.raw.values().sum();
	scratch::summarize(dir, &mut checkpoint, &pyramid, 0, &stop)?;
	let checkpoint = state(dir)?;
	assert_eq!(checkpoint.manifest()?.without_coordinates, "2");
	assert_eq!(checkpoint.systems(), retained.len() as u64);
	let tiles = synthetic_tiles(dir, &checkpoint, &pyramid)?;
	verify_profiles(&tiles, &retained, &pyramid)?;
	let mut report = json!({});
	estimate::Sample::measure(codec, &pyramid, &retained)?.project(
		&mut report,
		codec,
		&retained,
		estimate::Budget {
			scale: 1.,
			read: rows.len(),
			range_bytes: 8192,
			existing: 1000,
			reserve: 5000,
		},
	);
	let number = |key: &str| report[key].as_f64().expect("projection");
	let (_, bytes) = Builder::counted(&tiles);
	let scratch: u64 = checkpoint
		.partitions
		.values()
		.map(|p| p.raw_bytes + p.summary_bytes)
		.sum();
	#[expect(clippy::cast_precision_loss, reason = "bounded synthetic sizes")]
	{
		assert!(number("projected_scratch_bytes") >= (scratch + raw) as f64);
		assert!((number("projected_payload_bytes") - bytes as f64).abs() < 1.);
		assert!(number("projected_peak_memory_bytes") > size_of_val(retained.as_slice()) as f64);
	}
	assert!(number("projected_database_growth_bytes") > number("projected_payload_bytes"));
	assert!(number("projected_overlap_bytes") >= number("projected_database_growth_bytes") + 1000.);
	assert!(
		number("shared_free_bytes_needed")
			>= number("projected_scratch_bytes")
				+ number("projected_wal_bytes")
				+ number("projected_database_growth_bytes")
				+ 5000.
	);
	eprintln!(
		"synthetic build {bytes} compressed bytes, {scratch} spatial and summary bytes, {raw} scan bytes, {report}"
	);
	Ok(())
}

/// The tile feed checks only readiness, including for withdrawn generations.
async fn visible_root(db: &mut PgConnection, generation: i64) -> Result<Option<Vec<u8>>> {
	Ok(sqlx::query_scalar(
		"SELECT payload FROM edda_galaxy.explorer_tile t JOIN edda_galaxy.explorer_generation g USING(generation)
		WHERE generation=$1 AND status='ready' AND level=0 AND x=0 AND z=0"
	).bind(generation).fetch_optional(db).await?)
}

/// Gives systems reports of every kind. Returns the unscanned addresses by each check.
pub(crate) async fn report_bodies(
	db: &mut PgConnection,
	store: &Store,
) -> Result<[BTreeSet<u64>; 2]> {
	let (mut by_bodies, mut by_totals) = (BTreeSet::new(), BTreeSet::new());
	for (i, system) in store.systems.iter().enumerate() {
		let address = i64::try_from(system.address)?;
		// Total, kind of a body, and whether the body has a complete scan.
		let (total, kind, scanned) = match i % 8 {
			0 => (Some(3_i16), Some(2_i16), true),
			1 => (Some(1), None, false),
			2 => (None, Some(2), true),
			3 => (None, Some(3), false),
			// A barycenter, and a body of which only signals are known.
			4 => (None, Some(1), true),
			5 => (None, None, true),
			_ => (None, None, false),
		};
		if let Some(total) = total {
			sqlx::query("UPDATE galaxy.system SET body_count = $2 WHERE address = $1")
				.bind(address)
				.bind(total)
				.execute(&mut *db)
				.await?;
		} else if !system.populated() {
			by_totals.insert(system.address);
			if !matches!(kind, Some(2 | 3)) {
				by_bodies.insert(system.address);
			}
		}
		if i % 8 < 6 && i % 8 != 1 {
			sqlx::query(
				"INSERT INTO galaxy.body (system_address, body_id, kind, scanned_at) \
				VALUES ($1, 1, $2, CASE WHEN $3 THEN now() END)",
			)
			.bind(address)
			.bind(kind)
			.bind(scanned)
			.execute(&mut *db)
			.await?;
		}
	}
	Ok([by_bodies, by_totals])
}

/// The flags of all leaves, and checks the counts of the aggregates above them.
async fn unscanned_in_tiles(db: &mut PgConnection, generation: i64) -> Result<BTreeSet<u64>> {
	let mut leaves = Vec::new();
	let mut aggregates = Vec::new();
	for (id, (_, _, payload)) in tiles(db, generation).await? {
		match v3::decode(&decompress(&payload)?)? {
			v3::Tile::Leaf { records, .. } => leaves.extend(records),
			v3::Tile::Aggregate { cells, .. } => aggregates.push((id, cells)),
		}
	}
	for (id, cells) in aggregates {
		let mut direct = BTreeMap::<u16, v2::Heights>::new();
		for row in leaves.iter().filter(|s| inside(id, s)) {
			let (x, z) = row.fine().context("placed")?.cell(id.level);
			let index = u16::try_from(z % GRID * GRID + x % GRID)?;
			let band = v2::band(row.y).context("height")?;
			direct.entry(index).or_default()[band] += u32::from(row.unscanned());
		}
		let stored: BTreeMap<_, _> = cells
			.iter()
			.map(|cell| (cell.known.base.index, cell.unscanned))
			.collect();
		ensure!(stored == direct, "unscanned systems of {id:?}");
	}
	Ok(leaves
		.iter()
		.filter(|s| s.unscanned())
		.map(|s| s.address)
		.collect())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL format-3 build, publication and rollback proof"]
async fn explorer_unscanned_build_publish_and_rollback() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy_store::install(&mut db).await?;
	let mut store = fill(&mut db, Utc::now()).await?;
	let expected = report_bodies(&mut db, &store).await?;
	// Known only from a plotted route.
	store.systems[7].day = UNKNOWN_DAY;
	let route = store.systems[7].address;
	sqlx::query("UPDATE galaxy.system SET updated_at = NULL WHERE address = $1")
		.bind(i64::try_from(route)?)
		.execute(&mut db)
		.await?;
	sqlx::query("ANALYZE galaxy.system, galaxy.body")
		.execute(&mut db)
		.await?;
	// Even with more systems than bodies, each check is a lookup.
	let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
		"EXPLAIN {}",
		include_str!("database/explorer_scan_unscanned.sql")
			.replace("$1", "'(0,0)'")
			.replace("$2", "'(8,0)'")
			.replace("$3", "true")
	)))
	.fetch_all(&mut db)
	.await?;
	let plan = plan.join("\n");
	ensure!(
		plan.contains("Tid Range Scan") && !plan.contains("hashed"),
		"{plan}"
	);
	let temp = tempfile::tempdir()?;
	let dir = temp.path();
	ensure!(fixture_build(&url, dir, &options()).await?.complete);
	for (generation, check) in [(2, UnscannedCheck::Totals), (3, UnscannedCheck::Bodies)] {
		let staged = BuildOptions {
			format: v3::FORMAT,
			unscanned_check: check,
			..options()
		};
		let report = fixture_build(&url, dir, &staged).await?;
		ensure!(!report.complete && report.report["phase"] == "publish");
		let found = expected[usize::from(check == UnscannedCheck::Totals)].len();
		ensure!(report.report["unscanned_check"] == check.as_str());
		ensure!(report.report["unscanned"] == json!(found));
		ensure!(
			report.report["unscanned_percent"]
				.as_f64()
				.is_some_and(|n| n > 0. && n < 100.)
		);
		ensure!(report.report["unscanned_warning"].is_null());
		ensure!(newest_ready(&mut db).await? == Some(generation - 1));
		let publish = |check| BuildOptions {
			unscanned_check: check,
			publish_generation: Some(generation),
			confirm_compatible_reader: true,
			..staged.clone()
		};
		let other = match check {
			UnscannedCheck::Bodies => UnscannedCheck::Totals,
			UnscannedCheck::Totals => UnscannedCheck::Bodies,
		};
		let error = refused(&url, dir, &publish(other)).await?;
		ensure!(
			error.contains(&format!("--unscanned-check {}, and", check.as_str())),
			"{error}"
		);
		let format_1 = refused(&url, dir, &options()).await?;
		ensure!(format_1.contains("--format"), "{format_1}");
		ensure!(fixture_build(&url, dir, &publish(check)).await?.complete);
		ensure!(newest_ready(&mut db).await? == Some(generation));
		let expected = &expected[usize::from(check == UnscannedCheck::Totals)];
		ensure!(unscanned_in_tiles(&mut db, generation).await? == *expected);
		let manifest: Value = sqlx::query_scalar(
			"SELECT manifest FROM edda_galaxy.explorer_generation WHERE generation = $1",
		)
		.bind(generation)
		.fetch_one(&mut db)
		.await?;
		let manifest: v3::Manifest = serde_json::from_value(manifest)?;
		ensure!(manifest.unscanned == expected.len().to_string());
		ensure!(manifest.unscanned_check == check);
		verify_coverage(&mut db, generation, &store).await?;
	}
	ensure!(expected[0].contains(&route));
	let populated = |(i, s): (usize, &System)| i % 8 > 1 && s.populated();
	ensure!(
		store.systems.iter().enumerate().any(populated),
		"no populated system lacks a total"
	);
	lower_format_only_when_asked(&url, dir, &mut db).await?;
	remove_only_what_nobody_needs(&mut db).await?;
	stored::rollback(&mut db, 3, 2).await?;
	ensure!(newest_ready(&mut db).await? == Some(2));
	drop(db);
	pg.stop().await
}

/// With generation 3 active, in format 3: a build of format 1 replaces it only if that was
/// asked for, and a rollback brings it back.
async fn lower_format_only_when_asked(url: &str, dir: &Path, db: &mut PgConnection) -> Result<()> {
	let error = refused(url, dir, &options()).await?;
	ensure!(
		error.contains("Add --format 3") && error.contains("--allow-lower-format"),
		"{error}"
	);
	ensure!(generations(db).await?.len() == 3, "refused after it began");
	let lower = BuildOptions {
		allow_lower_format: true,
		..options()
	};
	ensure!(fixture_build(url, dir, &lower).await?.complete);
	ensure!(newest_ready(db).await? == Some(4));
	stored::rollback(db, 4, 3).await?;
	ensure!(newest_ready(db).await? == Some(3));
	Ok(())
}

/// With generation 3 active, 2 before it, 1 older and 4 withdrawn.
async fn remove_only_what_nobody_needs(db: &mut PgConnection) -> Result<()> {
	let no_delay = Duration::ZERO;
	let go = AtomicBool::new(false);
	let plan = removal::plan(&stored::list(db).await?);
	ensure!(
		plan["removable"].as_array().map(Vec::len) == Some(1),
		"{plan}"
	);
	ensure!(plan["removable"][0]["generation"] == "1", "{plan}");
	ensure!(plan["removable_payload_bytes"] == plan["removable"][0]["payload_bytes"]);
	for needed in [2, 3, 4, 9] {
		let wanted = BTreeSet::from([1, needed]);
		ensure!(removal::remove(db, &wanted, no_delay, &go).await.is_err());
		stored::unlock(db).await?;
	}
	ensure!(
		!tiles(db, 1).await?.is_empty(),
		"removed in spite of a refusal"
	);
	// A stop halfway leaves it hidden, and the next run removes the rest.
	let wanted = BTreeSet::from([1]);
	let stopped = AtomicBool::new(true);
	ensure!(
		removal::remove(db, &wanted, no_delay, &stopped)
			.await?
			.is_empty()
	);
	ensure!(stored::list(db).await?[0].manifest["withdrawn"] == true);
	ensure!(removal::remove(db, &wanted, no_delay, &go).await? == ["1"]);
	ensure!(tiles(db, 1).await?.is_empty() && generations(db).await?.len() == 3);
	ensure!(newest_ready(db).await? == Some(3));
	Ok(())
}

/// Why a build was refused.
async fn refused(url: &str, dir: &Path, options: &BuildOptions) -> Result<String> {
	let error = fixture_build(url, dir, options).await.err();
	Ok(format!("{:#}", error.context("built")?))
}

async fn fixture_build(url: &str, dir: &Path, options: &BuildOptions) -> Result<Outcome> {
	build(
		Some(url),
		options,
		dir,
		&dir.join("scratch"),
		Some(dir),
		0,
		&AtomicBool::new(false),
	)
	.await
}

fn height_options() -> BuildOptions {
	BuildOptions {
		format: v2::FORMAT,
		..options()
	}
}

fn release_options(generation: i64) -> BuildOptions {
	BuildOptions {
		publish_generation: Some(generation),
		confirm_compatible_reader: true,
		..height_options()
	}
}

async fn interrupted_staging(url: &str, dir: &Path, db: &mut PgConnection) -> Result<State> {
	let scratch = dir.join("scratch");
	for phase in [
		Phase::Scan,
		Phase::Dedupe,
		Phase::Summarize,
		Phase::Partitions,
		Phase::Top,
		Phase::Publish,
	] {
		let partial = BuildOptions {
			stop_before: Some(phase),
			..height_options()
		};
		let outcome = fixture_build(url, dir, &partial).await?;
		ensure!(!outcome.complete && state(&scratch)?.phase == phase);
		ensure!(newest_ready(db).await? == Some(1) && visible_root(db, 2).await?.is_none());
	}
	let staged = state(&scratch)?;
	ensure!(!fixture_build(url, dir, &height_options()).await?.complete);
	ensure!(fixture_build(url, dir, &release_options(3)).await.is_err());
	ensure!(fixture_build(url, dir, &options()).await.is_err());
	let mut changed = serde_json::to_value(&staged)?;
	changed["codec"]["height_edges_ly"][2] = json!(-1535);
	atomic(&scratch.join(STATE), &changed)?;
	ensure!(fixture_build(url, dir, &release_options(2)).await.is_err());
	save_state(&scratch, &staged)?;
	sqlx::query("UPDATE edda_galaxy.explorer_generation SET format=1 WHERE generation=2")
		.execute(&mut *db)
		.await?;
	ensure!(fixture_build(url, dir, &release_options(2)).await.is_err());
	sqlx::query(
		"UPDATE edda_galaxy.explorer_generation \
		SET format=2,manifest=jsonb_set(manifest,'{codec,height_edges_ly,0}','0') \
		WHERE generation=2",
	)
	.execute(&mut *db)
	.await?;
	ensure!(fixture_build(url, dir, &release_options(2)).await.is_err());
	sqlx::query("UPDATE edda_galaxy.explorer_generation SET manifest=$1 WHERE generation=2")
		.bind(staged.codec.binding(staged.leaf_cap))
		.execute(&mut *db)
		.await?;
	Ok(staged)
}

async fn failed_publications(
	url: &str,
	dir: &Path,
	db: &mut PgConnection,
	store: &Store,
) -> Result<()> {
	let root = tiles(db, 2).await?[&TileId::ROOT].2.clone();
	sqlx::query(
		"UPDATE edda_galaxy.explorer_tile SET payload='broken' \
		WHERE generation=2 AND level=0",
	)
	.execute(&mut *db)
	.await?;
	ensure!(fixture_build(url, dir, &release_options(2)).await.is_err());
	sqlx::query("UPDATE edda_galaxy.explorer_tile SET payload=$1 WHERE generation=2 AND level=0")
		.bind(root)
		.execute(&mut *db)
		.await?;
	// Fail after the candidate's UPDATE but before COMMIT.
	sqlx::query(
		"ALTER TABLE edda_galaxy.coverage_snapshot ADD CONSTRAINT reject_snapshot CHECK \
		(kind <> 'store') NOT VALID",
	)
	.execute(&mut *db)
	.await?;
	let error = fixture_build(url, dir, &release_options(2))
		.await
		.err()
		.context("publication succeeded")?;
	ensure!(
		format!("{error:#}").contains("reject_snapshot"),
		"{error:#}"
	);
	sqlx::query("ALTER TABLE edda_galaxy.coverage_snapshot DROP CONSTRAINT reject_snapshot")
		.execute(&mut *db)
		.await?;
	ensure!(newest_ready(db).await? == Some(1) && visible_root(db, 2).await?.is_none());
	verify_coverage(db, 1, store).await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL format-2 publication and rollback proof"]
async fn explorer_height_resume_publish_and_rollback() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let url = socket_url(&pg, database.name())?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy_store::install(&mut db).await?;
	let store = fill(&mut db, Utc::now()).await?;
	let temp = tempfile::tempdir()?;
	let dir = temp.path();
	ensure!(fixture_build(&url, dir, &options()).await?.complete);
	let old_root = visible_root(&mut db, 1).await?.context("format 1 root")?;
	let old_coverage = verify_coverage(&mut db, 1, &store).await?;
	let dry = BuildOptions {
		dry_run: true,
		limit_ranges: Some(10_000),
		..height_options()
	};
	let estimate = fixture_build(&url, dir, &dry).await?;
	let staged = interrupted_staging(&url, dir, &mut db).await?;
	ensure!(estimate.report["sample_tiles"] == json!(staged.tiles()));
	failed_publications(&url, dir, &mut db, &store).await?;
	let release = BuildOptions {
		stop_before: Some(Phase::Prune),
		..release_options(2)
	};
	ensure!(!fixture_build(&url, dir, &release).await?.complete);
	ensure!(state(&dir.join("scratch"))?.phase == Phase::Prune);
	ensure!(newest_ready(&mut db).await? == Some(2));
	let current = visible_root(&mut db, 2).await?.context("format 2 root")?;
	ensure!(v2::decode(&decompress(&current)?)?.systems() == staged.systems());
	let manifest: Value = sqlx::query_scalar(
		"SELECT manifest FROM edda_galaxy.explorer_generation \
		WHERE generation=2 AND format=2",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(serde_json::from_value::<v2::Manifest>(manifest)?.base == staged.manifest()?);
	verify_coverage(&mut db, 2, &store).await?;
	// Crash after COMMIT but before saving Prune. Resume cannot publish twice.
	save_state(&dir.join("scratch"), &staged)?;
	ensure!(
		fixture_build(&url, dir, &release_options(2))
			.await?
			.complete
	);
	let count: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.coverage_snapshot WHERE kind='store'")
			.fetch_one(&mut db)
			.await?;
	ensure!(count == 2);
	let before = tiles(&mut db, 2).await?;
	ensure!(stored::rollback(&mut db, 2, 9).await.is_err());
	sqlx::query("UPDATE edda_galaxy.coverage_snapshot SET complete=false WHERE kind='store'")
		.execute(&mut db)
		.await?;
	ensure!(stored::rollback(&mut db, 2, 1).await.is_err());
	sqlx::query("UPDATE edda_galaxy.coverage_snapshot SET complete=true WHERE kind='store'")
		.execute(&mut db)
		.await?;
	ensure!(newest_ready(&mut db).await? == Some(2));
	stored::rollback(&mut db, 2, 1).await?;
	ensure!(newest_ready(&mut db).await? == Some(1));
	ensure!(visible_root(&mut db, 1).await? == Some(old_root.clone()));
	ensure!(visible_root(&mut db, 2).await? == Some(current));
	ensure!(tiles(&mut db, 2).await? == before);
	ensure!(verify_coverage(&mut db, 1, &store).await? == old_coverage);
	for generation in 3..=5 {
		ensure!(!fixture_build(&url, dir, &height_options()).await?.complete);
		ensure!(
			fixture_build(&url, dir, &release_options(generation))
				.await?
				.complete
		);
		ensure!(newest_ready(&mut db).await? == Some(generation));
	}
	ensure!(visible_root(&mut db, 1).await? == Some(old_root));
	ensure!(visible_root(&mut db, 2).await?.is_some());
	ensure!(visible_root(&mut db, 3).await?.is_none());
	ensure!(visible_root(&mut db, 4).await?.is_some());
	stored::rollback(&mut db, 5, 4).await?;
	ensure!(newest_ready(&mut db).await? == Some(4));
	verify_coverage(&mut db, 4, &store).await?;
	drop(db);
	pg.stop().await
}

#[test]
fn default_format_and_explicit_release_arguments() -> Result<()> {
	use clap::Parser;
	let parse = |args: &[&str]| {
		crate::cli::Cli::try_parse_from(
			["sync", "explorer-tiles", "build"]
				.into_iter()
				.chain(args.iter().copied()),
		)
	};
	let crate::cli::Command::ExplorerTiles(Args {
		action: Action::Build(defaults),
	}) = parse(&[])?.command
	else {
		bail!("expected build")
	};
	assert_eq!(defaults.format, FORMAT);
	assert!(!defaults.confirm_compatible_reader);
	assert_eq!(defaults.unscanned_check, UnscannedCheck::Bodies);
	parse(&["--format", "3", "--unscanned-check", "totals"])?;
	assert!(parse(&["--format", "3", "--unscanned-check", "guess"]).is_err());
	assert!(parse(&["--format", "4"]).is_err());
	// A range with lookups is smaller, unless somebody says how large.
	let blocks = |args: &[&str]| -> Result<u64> {
		let crate::cli::Command::ExplorerTiles(Args {
			action: Action::Build(options),
		}) = parse(args)?.command
		else {
			bail!("expected build")
		};
		Ok(options.blocks())
	};
	assert_eq!(blocks(&[])?, 1024);
	assert_eq!(blocks(&["--format", "3"])?, 128);
	assert_eq!(
		blocks(&["--format", "3", "--unscanned-check", "totals"])?,
		1024
	);
	assert_eq!(blocks(&["--format", "3", "--range-blocks", "512"])?, 512);
	assert!(parse(&["--format", "2", "--publish-generation", "2"]).is_err());
	assert!(parse(&["--format", "2", "--confirm-compatible-reader"]).is_err());
	parse(&[
		"--format",
		"2",
		"--publish-generation",
		"2",
		"--confirm-compatible-reader",
	])?;
	Ok(())
}

#[test]
fn a_staged_build_names_the_command_that_publishes_it() {
	let guard = ResourceGuard {
		root: "/sync".into(),
		database_volume: Some("/data base".into()),
		reserve: 7,
		reporting: crate::reporting::Config::default(),
		fence: None,
		hosted: false,
	};
	let options = BuildOptions {
		format: v3::FORMAT,
		unscanned_check: UnscannedCheck::Totals,
		..options()
	};
	assert_eq!(
		publish_command(
			&options,
			Path::new("/sync"),
			Path::new("/it's"),
			&guard,
			"12"
		),
		"eddington galaxy --root '/sync' --database-volume '/data base' --disk-reserve-bytes 7 \
		explorer-tiles build --format 3 --unscanned-check totals --scratch '/it'\\''s' \
		--publish-generation 12 --confirm-compatible-reader"
	);
}

#[test]
fn a_count_that_no_galaxy_has_is_called_out() -> Result<()> {
	let mut state = initial_state();
	let report = |state: &State| state.report();
	assert!(report(&state).get("unscanned").is_none());
	state.codec = Format::new(v3::FORMAT, UnscannedCheck::Bodies)?;
	let mut with = |phase, unscanned| {
		state.phase = phase;
		let counts = PartitionState {
			systems: Some(8),
			unscanned,
			..PartitionState::default()
		};
		state.partitions.insert(3, counts);
		report(&state)
	};
	assert!(with(Phase::Scan, 0).get("unscanned_warning").is_none());
	let staged = with(Phase::Publish, 2);
	assert_eq!(staged["format"], 3);
	assert_eq!(staged["unscanned_check"], "bodies");
	assert_eq!(staged["unscanned"], 2);
	assert_eq!(staged["unscanned_percent"], 25.);
	assert!(staged["unscanned_warning"].is_null());
	for (unscanned, word) in [(0, "No system"), (8, "Every system")] {
		let warning = with(Phase::Publish, unscanned)["unscanned_warning"].clone();
		assert!(warning.as_str().is_some_and(|text| text.starts_with(word)));
	}
	Ok(())
}

#[test]
fn default_build_replays_spatial_appends_and_keeps_format_one() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let dir = temp.path();
	let mut checkpoint = initial_state();
	let stop = AtomicBool::new(false);
	let mut pyramid = Pyramid::new(AgeEdges::new(checkpoint.midnight)?);
	pyramid.leaf_cap = checkpoint.leaf_cap;
	let mut rows: Vec<_> = (0..32).map(|i| system(i, UNKNOWN_DAY)).collect();
	rows.push(System {
		x: 2048.,
		..system(45, 5)
	});
	synthetic_scratch(dir, &mut checkpoint, &rows)?;
	let partition = rows[0].fine().context("placed")?.partition();
	// A partial spatial append precedes the bucket checkpoint.
	fs::create_dir_all(dir.join("sorted"))?;
	fs::write(partition_file(dir, "sorted", partition), rows[0].to_bytes())?;
	let mut resumed = current_state(stored_state(&dir.join(STATE))?.context("checkpoint")?)?;
	scratch::redistribute(dir, &mut resumed, 0, &stop)?;
	scratch::summarize(dir, &mut resumed, &pyramid, 0, &stop)?;
	let mut expected = Vec::new();
	pyramid.subtree(TileId::ROOT, &rows, &mut |tile| {
		expected.push(tile);
		Ok(())
	})?;
	let mut actual = synthetic_tiles(dir, &resumed, &pyramid)?;
	assert_eq!(
		publication::fingerprint(&mut actual),
		publication::fingerprint(&mut expected)
	);
	for tile in &actual {
		assert_eq!(decode(&decompress(&tile.payload)?)?.id(), tile.id);
	}
	let path = partition_file(dir, "summary", partition);
	let mut bytes = fs::read(&path)?;
	*bytes.last_mut().context("summary")? ^= 1;
	fs::write(path, bytes)?;
	assert!(read_summary(dir, &resumed, partition).is_err());
	Ok(())
}
