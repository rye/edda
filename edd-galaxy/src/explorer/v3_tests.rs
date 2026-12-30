use super::height::fixture;
use super::*;

const LEAF: &str = "leaf-v3.bin";
const AGGREGATE: &str = "aggregate-v3.bin";
const FULL: &str = "aggregate-full-v3.bin.gz";

fn leaf() -> Vec<System> {
	vec![
		// Only from a plotted route, visited without a scan, scanned, and inhabited.
		system(7, 0.25, 12.5, 0.75, UNKNOWN_DAY, v3::UNSCANNED),
		system(1 << 40, 3.5, -600., 15.75, 4000, v3::UNSCANNED | 1),
		system(1 << 63, 8., 0., 1., 4729, 0),
		system(u64::MAX, 9.5, 4096.125, 2.5, UNKNOWN_DAY, 3),
	]
}

/// Cells with all, some and none of their systems unscanned.
fn cells() -> Result<Vec<v3::Cell>> {
	[
		(0, [(-600., 4), (600., 4)]),
		(1, [(-600., 4), (600., 0)]),
		(4095, [(0., 0), (5000., 0)]),
	]
	.into_iter()
	.map(|(index, heights)| {
		let mut sum = v3::CellSum::default();
		for (y, unscanned) in heights {
			for i in 0..4 {
				let flags = if i < unscanned { v3::UNSCANNED } else { 0 };
				sum.add(&system(0, 0., y, 0., 0, flags), usize::from(i > 1))?;
			}
		}
		sum.cell(index)
	})
	.collect()
}

/// Every cell and band, with counts that vary.
fn full() -> Result<Vec<v3::Cell>> {
	let mut next = random(402);
	(0..u16::try_from(GRID_CELLS)?)
		.map(|index| {
			let mut sum = v3::CellSum::default();
			for band in 0..v2::BANDS {
				let y = band
					.checked_sub(1)
					.map_or(-5000., |i| f32::from(v2::HEIGHT_EDGES_LY[i]));
				for i in 0..=next() % 4 {
					let unscanned = i == 0 || next().is_multiple_of(2);
					let flags = if unscanned { v3::UNSCANNED } else { 1 };
					let bucket = usize::try_from(next() % BUCKETS as u64)?;
					sum.add(&system(0, 0., y, 0., 0, flags), bucket)?;
				}
			}
			sum.cell(index)
		})
		.collect()
}

fn aggregate(file: &'static str, cells: &[v3::Cell]) -> Result<Value> {
	let id = TileId::ROOT;
	let child_mask = cells.iter().fold(0, |mask, c| {
		mask | (1 << quadrant_of_cell(c.known.base.index))
	});
	let raw = v3::encode_aggregate(id, child_mask, cells)?;
	let systems = cells.iter().map(|c| u64::from(c.known.base.systems)).sum();
	assert_eq!(
		v3::decode(&raw)?,
		v3::Tile::Aggregate {
			id,
			systems,
			child_mask,
			cells: cells.to_vec()
		}
	);
	assert!(decode(&raw).is_err() && v2::decode(&raw).is_err());
	if file == FULL {
		assert_eq!(raw.len(), v3::MAX_AGGREGATE_BYTES);
	}
	fixture(file, &raw)?;
	let mut entry = describe(&Golden {
		file,
		id,
		tile: Tile::Aggregate {
			id,
			systems,
			child_mask,
			cells: cells.iter().map(|cell| cell.known.base).collect(),
		},
	});
	let mut add = |at: &str, i: Option<usize>, cell: &v3::Cell| {
		let entry = match i {
			Some(i) => &mut entry[at][i],
			None => &mut entry[at],
		};
		entry["heights"] = json!(cell.known.heights);
		entry["unscanned"] = json!(cell.unscanned);
	};
	if cells.len() > LISTED_RECORDS {
		add("first", None, &cells[0]);
		add("last", None, &cells[cells.len() - 1]);
	} else {
		for (i, cell) in cells.iter().enumerate() {
			add("cells", Some(i), cell);
		}
	}
	Ok(entry)
}

#[test]
fn shared_unscanned_fixtures() -> Result<()> {
	let id = TileId {
		level: MAX_LEVEL,
		x: 4096,
		z: 2048,
	};
	let records = leaf();
	let raw = v3::encode_leaf(id, 4, &records)?;
	let tile = v3::Tile::Leaf {
		id,
		systems: 4,
		truncated: false,
		records: records.clone(),
	};
	assert_eq!(v3::decode(&raw)?, tile);
	// Older formats have no such flag.
	encode_leaf(id, 4, &records).unwrap_err();
	v2::encode_leaf(id, 4, &records).unwrap_err();
	fixture(LEAF, &raw)?;
	let tiles = vec![
		describe(&Golden {
			file: LEAF,
			id,
			tile: Tile::Leaf {
				id,
				systems: 4,
				truncated: false,
				records,
			},
		}),
		aggregate(AGGREGATE, &cells()?)?,
		aggregate(FULL, &full()?)?,
	];
	let manifest = v3::Manifest::new(
		&AgeEdges::new(date("2026-12-13"))?,
		v3::UnscannedCheck::Bodies,
	);
	let expected = json!({"format": v3::FORMAT, "tiles": tiles, "manifest": manifest});
	fixture(
		"golden-v3.json",
		format!("{}\n", serde_json::to_string_pretty(&expected)?).as_bytes(),
	)?;
	assert_eq!(
		serde_json::from_str::<v3::Manifest>(&expected["manifest"].to_string())?,
		manifest
	);
	serde_json::from_value::<v3::Manifest>(json!(manifest.known)).unwrap_err();
	let rejects = reject_cases(&golden_dir(), bad_tiles(), v3::FORMAT, v3::decode)?;
	fixture(
		"reject-v3.json",
		format!("{}\n", serde_json::to_string_pretty(&rejects)?).as_bytes(),
	)
}

fn bad_tiles() -> Vec<Case> {
	// Three cells end at byte 244. The first has two profiles of two runs, 13 bytes each:
	// all systems from 244, the unscanned ones from 257, with counts at 260 and 266.
	// The third cell has no unscanned systems, so the last byte is its run count.
	let edit = |name, offset, byte| (name, AGGREGATE, vec![(offset, vec![byte])], None);
	vec![
		edit("no runs of all systems", 244, 0),
		edit("too many unscanned runs", 257, 13),
		edit("empty unscanned run", 259, 0),
		edit("zero unscanned systems in a run", 260, 0),
		edit("more unscanned systems than systems", 260, 5),
		edit("unscanned systems at an empty height", 258, 6),
		("missing unscanned profile", AGGREGATE, vec![], Some(303)),
		("trailing data", AGGREGATE, vec![], Some(305)),
		("wrong version", LEAF, vec![(3, vec![b'2'])], None),
		("leaf flag bit 3", LEAF, vec![(32 + 22 * 4, vec![8])], None),
	]
}

#[test]
fn counts_match_a_direct_scan_at_every_level() -> Result<()> {
	let pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	let mut rows = synthetic(5000);
	for (i, row) in rows.iter_mut().enumerate() {
		row.flags |= if i % 3 == 0 { v3::UNSCANNED } else { 0 };
	}
	let mut summary = pyramid.summarize_v3(&rows, MAX_LEVEL)?;
	for level in (0..=MAX_LEVEL).rev() {
		let mut expected = BTreeMap::<_, v2::Heights>::new();
		for row in &rows {
			let heights = expected.entry(row.fine().unwrap().cell(level)).or_default();
			heights[v2::band(row.y).unwrap()] += u32::from(row.unscanned());
		}
		let actual: BTreeMap<_, _> = summary.iter().map(|(k, s)| (*k, *s.parts().1)).collect();
		assert_eq!(actual, expected);
		if level != 0 {
			summary = v3::coarsen(&summary)?;
		}
	}
	let mut total = 0;
	pyramid.subtree_v3(TileId::ROOT, &rows, &mut |tile| {
		if let v3::Tile::Leaf { records, .. } = v3::decode(&decompress(&tile.payload)?)? {
			total += records.iter().filter(|r| r.unscanned()).count();
		}
		Ok(())
	})?;
	assert_eq!(total, rows.iter().filter(|r| r.unscanned()).count());
	let known = *summary.values().next().unwrap().parts().0;
	let mut above = *known.parts().1;
	above[12] += 1;
	v3::CellSum::from_parts(known, above).unwrap_err();
	Ok(())
}

/// Compares the two ways to store the layer: this format, or another set of format-2
/// tiles with only the unscanned systems.
#[test]
#[ignore = "manual release-mode size and time comparison"]
fn manual_unscanned_sizes() -> Result<()> {
	use std::time::Instant;
	type Build<'a> = &'a dyn Fn(&mut dyn FnMut(Encoded) -> Result<()>) -> Result<()>;

	let count: u64 = std::env::var("SYSTEMS").map_or(Ok(4_000_000), |n| n.parse())?;
	let pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	for percent in [10, 35, 60] {
		let mut rows = synthetic(count);
		let mut next = random(5);
		for row in &mut rows {
			// Fewer near Sol than far away, as in the game.
			let far = (row.x.hypot(row.z) / 9000.).min(1.);
			#[expect(clippy::cast_precision_loss, reason = "a random share")]
			let unscanned =
				(next() % 1000) as f32 / 1000. < percent as f32 / 100. * 1.5 * far.sqrt();
			row.flags = if unscanned { v3::UNSCANNED } else { row.flags };
		}
		let known: Vec<_> = rows
			.iter()
			.map(|r| System {
				flags: r.flags & 3,
				..*r
			})
			.collect();
		let other: Vec<_> = known
			.iter()
			.zip(&rows)
			.filter(|(_, r)| r.unscanned())
			.map(|(k, _)| *k)
			.collect();
		eprintln!("{percent}%: {} of {} unscanned", other.len(), rows.len());
		let builds: [(&str, Build<'_>); 3] = [
			("format 2", &|emit| {
				pyramid.subtree_v2(TileId::ROOT, &known, emit)
			}),
			("second set", &|emit| {
				pyramid.subtree_v2(TileId::ROOT, &other, emit)
			}),
			("format 3", &|emit| {
				pyramid.subtree_v3(TileId::ROOT, &rows, emit)
			}),
		];
		for (name, build) in builds {
			let start = Instant::now();
			let (mut leaf, mut aggregate, mut root) = ((0, 0), (0, 0), 0);
			build(&mut |tile| {
				let sum = match tile.kind {
					Kind::Leaf => &mut leaf,
					Kind::Aggregate => &mut aggregate,
				};
				sum.0 += 1;
				sum.1 += tile.payload.len();
				if tile.id == TileId::ROOT {
					root = tile.payload.len();
				}
				Ok(())
			})?;
			eprintln!(
				"  {name}: {} leaves {} bytes, {} aggregates {} bytes, root {root} bytes, {:.1} s",
				leaf.0,
				leaf.1,
				aggregate.0,
				aggregate.1,
				start.elapsed().as_secs_f64()
			);
		}
	}
	Ok(())
}
