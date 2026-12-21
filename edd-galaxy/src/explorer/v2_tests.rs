use super::*;
use std::path::Path;

const LAYERS: &str = "aggregate-layers-v2.bin";
const CENTER: &str = "aggregate-center-v2.bin";
const LEAF: &str = "leaf-truncated-v2.bin";

fn examples() -> Result<[v2::Cell; 2]> {
	let mut layers = v2::CellSum::default();
	let mut center = v2::CellSum::default();
	for y in [-600., 600., -600., 600., -600., 600., -600., 600.] {
		layers.add(y, false, UNKNOWN_BUCKET)?;
	}
	for y in [-1200., 1200., 0., 0., 0., 0., 0., 0.] {
		center.add(y, false, UNKNOWN_BUCKET)?;
	}
	Ok([layers.cell(0)?, center.cell(0)?])
}

// Fill the entire X/Z grid with one occupied band per cell or all 24.
// Vary the counts, positions and ages so gzip has some real work to do.
fn grid(full: bool) -> Result<Vec<v2::Cell>> {
	let mut next = random(401);
	(0..u16::try_from(GRID_CELLS)?)
		.map(|index| {
			let mut sum = v2::CellSum::default();
			let selected = usize::try_from(next() % v2::BANDS as u64)?;
			for i in 0..v2::BANDS {
				if full || selected == i {
					let y = if i == 0 {
						-5000.
					} else {
						f32::from(v2::HEIGHT_EDGES_LY[i - 1])
					};
					for _ in 0..=next() % 4 {
						sum.add(
							y,
							next().is_multiple_of(2),
							usize::try_from(next() % BUCKETS as u64)?,
						)?;
					}
				}
			}
			sum.cell(index)
		})
		.collect()
}

#[test]
fn equal_moments_decode_to_distinct_profiles() -> Result<()> {
	let [layers, center] = examples()?;
	let read = |cell| -> Result<v2::Cell> {
		let bytes = v2::encode_aggregate(TileId::ROOT, 1, &[cell])?;
		let v2::Tile::Aggregate { cells, .. } = v2::decode(&bytes)? else {
			bail!("aggregate")
		};
		Ok(cells[0])
	};
	let (a, b) = (read(layers)?, read(center)?);
	assert_eq!(a.base, b.base);
	assert_eq!(a.base, cell(0, 0., 600., 0, ages(&[(UNKNOWN_BUCKET, 8)])));
	let mut expected = [0; v2::BANDS];
	expected[7] = 4;
	expected[16] = 4;
	assert_eq!(a.heights, expected);
	let mut expected = [0; v2::BANDS];
	expected[3] = 1;
	expected[12] = 6;
	expected[20] = 1;
	assert_eq!(b.heights, expected);
	Ok(())
}

fn fixture(file: &str, bytes: &[u8]) -> Result<()> {
	let path = golden_dir().join(file);
	let gzip = Path::new(file).extension() == Some("gz".as_ref());
	if std::env::var_os("EDDINGTON_UPDATE_EXPLORER_GOLDEN").is_some() {
		if gzip {
			std::fs::write(&path, compress(bytes)?)?;
		} else {
			std::fs::write(&path, bytes)?;
		}
	}
	let stored = std::fs::read(&path)?;
	let raw = if gzip { decompress(&stored)? } else { stored };
	ensure!(bytes == raw, "{file} differs from encoder");
	Ok(())
}

fn aggregate_fixture(file: &'static str, cells: &[v2::Cell]) -> Result<Value> {
	let id = TileId::ROOT;
	let child_mask = cells
		.iter()
		.fold(0, |mask, c| mask | (1 << quadrant_of_cell(c.base.index)));
	let systems = cells.iter().map(|c| u64::from(c.base.systems)).sum();
	let raw = v2::encode_aggregate(id, child_mask, cells)?;
	if file == "aggregate-full-v2.bin.gz" {
		assert_eq!(raw.len(), v2::MAX_AGGREGATE_BYTES);
		assert_eq!(std::mem::size_of_val(cells), 688_128);
	}
	assert!(decode(&raw).is_err());
	assert_eq!(
		v2::decode(&decompress(&compress(&raw)?)?)?,
		v2::Tile::Aggregate {
			id,
			systems,
			child_mask,
			cells: cells.to_vec()
		}
	);
	fixture(file, &raw)?;
	let mut entry = describe(&Golden {
		file,
		id,
		tile: Tile::Aggregate {
			id,
			systems,
			child_mask,
			cells: cells.iter().map(|cell| cell.base).collect(),
		},
	});
	if cells.len() > LISTED_RECORDS {
		entry["first"]["heights"] = json!(cells[0].heights);
		entry["last"]["heights"] = json!(cells[cells.len() - 1].heights);
	} else {
		for (i, cell) in cells.iter().enumerate() {
			entry["cells"][i]["heights"] = json!(cell.heights);
		}
	}
	Ok(entry)
}

#[test]
fn shared_height_fixtures() -> Result<()> {
	let [layers, center] = examples()?;
	let id = TileId {
		level: MAX_LEVEL,
		x: 4096,
		z: 2048,
	};
	let records = vec![
		system(1 << 63, 0.25, -4096., 0.75, 3000, 1),
		system(u64::MAX, 3.5, 4096.125, 15.75, UNKNOWN_DAY, 3),
	];
	let systems = 300_000;
	let leaf = v2::encode_leaf(id, systems, &records)?;
	assert_eq!(
		v2::decode(&leaf)?,
		v2::Tile::Leaf {
			id,
			systems,
			truncated: true,
			records: records.clone(),
		}
	);
	let old = encode_leaf(id, systems, &records)?;
	assert_eq!(&leaf[4..], &old[4..]);
	assert!(v2::decode(&old).is_err() && decode(&leaf).is_err());
	fixture(LEAF, &leaf)?;
	let tiles = vec![
		describe(&Golden {
			file: LEAF,
			id,
			tile: Tile::Leaf {
				id,
				systems,
				truncated: true,
				records,
			},
		}),
		aggregate_fixture(LAYERS, &[layers])?,
		aggregate_fixture(CENTER, &[center])?,
		aggregate_fixture("aggregate-sparse-v2.bin.gz", &grid(false)?)?,
		aggregate_fixture("aggregate-full-v2.bin.gz", &grid(true)?)?,
	];
	let manifest = v2::Manifest::new(&AgeEdges::new(date("2026-12-13"))?);
	let mut expected = json!({"format": v2::FORMAT, "tiles": tiles, "manifest": manifest});
	fixture(
		"golden-v2.json",
		format!("{}\n", serde_json::to_string_pretty(&expected)?).as_bytes(),
	)?;
	assert_eq!(
		serde_json::from_str::<v2::Manifest>(&expected["manifest"].to_string())?,
		manifest
	);
	assert_eq!(
		serde_json::from_value::<v2::Manifest>(expected["manifest"].clone())?,
		manifest
	);
	expected["manifest"]["height_edges_ly"][0] = json!(-4095);
	assert!(serde_json::from_value::<v2::Manifest>(expected["manifest"].take()).is_err());
	assert!(serde_json::from_value::<v2::Manifest>(json!(manifest.base)).is_err());
	let rejects = reject_cases(&golden_dir(), bad_profiles(), v2::FORMAT, v2::decode)?;
	fixture(
		"reject-v2.json",
		format!("{}\n", serde_json::to_string_pretty(&rejects)?).as_bytes(),
	)
}

fn bad_profiles() -> Vec<Case> {
	// One cell, first run at byte 105 (band 7), second at 111 (band 16).
	let edit = |name, offset, byte| (name, LAYERS, vec![(offset, vec![byte])], None);
	vec![
		edit("no runs", 104, 0),
		edit("too many runs", 104, 13),
		edit("empty run", 106, 0),
		edit("overlong run", 106, 255),
		edit("band outside profile", 111, 24),
		edit("run crosses profile end", 112, 9),
		edit("descending bands", 111, 6),
		edit("repeated band", 111, 7),
		edit("adjacent runs", 111, 8),
		edit("zero count", 107, 0),
		edit("wrong height sum", 107, 5),
		edit("wrong age sum", 100, 7),
		edit("wrong tile total", 16, 7),
		(
			"u32 height sum wraps to eight",
			LAYERS,
			vec![(107, u32::MAX.to_le_bytes().to_vec()), (113, vec![9])],
			None,
		),
		(
			"unbounded cell count",
			LAYERS,
			vec![(24, vec![255; 4])],
			None,
		),
		("unbounded leaf count", LEAF, vec![(24, vec![255; 4])], None),
		("wrong leaf version", LEAF, vec![(3, vec![b'1'])], None),
		("short second run header", LAYERS, vec![], Some(112)),
		("short count", LAYERS, vec![], Some(116)),
		("trailing data", LAYERS, vec![], Some(118)),
		("oversized profile", LAYERS, vec![], Some(204)),
	]
}

#[test]
fn mixed_profiles_round_trip_at_unaligned_offsets() -> Result<()> {
	let mut cells = Vec::new();
	for index in 0..=24 {
		let mut sum = v2::CellSum::default();
		for (i, y) in std::iter::once(-5000)
			.chain(v2::HEIGHT_EDGES_LY)
			.enumerate()
		{
			if i < usize::from(index) || i.is_multiple_of(2) {
				sum.add(f32::from(y), false, i % BUCKETS)?;
			}
		}
		cells.push(sum.cell(index)?);
	}
	let raw = v2::encode_aggregate(TileId::ROOT, 1, &cells)?;
	let v2::Tile::Aggregate { cells: decoded, .. } = v2::decode(&raw)? else {
		bail!("aggregate")
	};
	assert_eq!(decoded, cells);
	assert_eq!(v2::encode_aggregate(TileId::ROOT, 1, &decoded)?, raw);
	Ok(())
}

#[test]
fn direct_and_merged_profiles_cover_edges_and_tails() -> Result<()> {
	let pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	let mut rows = vec![
		system(0, 0., f32::MIN, 0., 0, 0),
		system(1, 0., f32::MAX, 0., 0, 0),
	];
	let mut expected = [2; v2::BANDS];
	for (i, edge) in v2::HEIGHT_EDGES_LY.into_iter().enumerate() {
		let edge = f32::from(edge);
		assert_eq!(v2::band(edge.next_down()), Some(i));
		assert_eq!(v2::band(edge), Some(i + 1));
		assert_eq!(v2::band(edge.next_up()), Some(i + 1));
		for (x, y) in [(0., edge.next_down()), (1024., edge)] {
			rows.push(system(rows.len() as u64, x, y, 1024., UNKNOWN_DAY, 3));
		}
	}
	// Another parent with a gap between populated bands.
	rows.push(system(100, 2048., -600., 0., 1, 1));
	rows.push(system(101, 3072., 600., 0., 1, 1));
	let direct = pyramid.summarize_v2(&rows, 0)?;
	let merged = v2::coarsen(&pyramid.summarize_v2(&rows, 1)?)?;
	assert_eq!(direct.len(), 2);
	assert_eq!(merged.len(), 2);
	for (i, key) in [(32, 16), (33, 16)].iter().enumerate() {
		if i == 1 {
			expected.fill(0);
			expected[7] = 1;
			expected[16] = 1;
		}
		assert_eq!(direct[key].parts().1, &expected);
		assert_eq!(merged[key].parts().1, &expected);
		assert_eq!(merged[key].parts().0.ages, direct[key].parts().0.ages);
	}
	let raw = decompress(&pyramid.aggregate_v2(TileId::ROOT, &merged, 2)?.payload)?;
	let v2::Tile::Aggregate { cells, .. } = v2::decode(&raw)? else {
		bail!("aggregate")
	};
	assert_eq!(cells[0].heights, [2; v2::BANDS]);
	assert_eq!(cells[1].heights, expected);
	Ok(())
}

#[test]
fn profiles_match_an_independent_scan_at_every_level() -> Result<()> {
	let pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	let rows = synthetic(5000);
	let mut summary = pyramid.summarize_v2(&rows, MAX_LEVEL)?;
	for level in (0..=MAX_LEVEL).rev() {
		let mut expected = BTreeMap::<_, v2::Heights>::new();
		for row in &rows {
			let key = row.fine().unwrap().cell(level);
			let band = v2::HEIGHT_EDGES_LY
				.iter()
				.position(|&edge| row.y < f32::from(edge))
				.unwrap_or(v2::BANDS - 1);
			expected.entry(key).or_default()[band] += 1;
		}
		assert_eq!(summary.len(), expected.len());
		for (key, heights) in expected {
			let (base, counts) = summary[&key].parts();
			assert_eq!(counts, &heights);
			assert_eq!(
				base.systems,
				heights.into_iter().map(u64::from).sum::<u64>()
			);
		}
		if level != 0 {
			summary = v2::coarsen(&summary)?;
		}
	}
	Ok(())
}

#[test]
fn truncated_leaf_does_not_truncate_ancestor_counts() -> Result<()> {
	let pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	let mut rows: Vec<_> = (0..MAX_LEAF_RECORDS as u64)
		.map(|address| system(address, 0., -4096., 0., 1, 0))
		.collect();
	rows.push(system(u64::MAX, 0., 5000., 0., UNKNOWN_DAY, 3));
	let parent = TileId::of_fine(MAX_LEVEL - 1, rows[0].fine().unwrap());
	let merged = v2::coarsen(&pyramid.summarize_v2(&rows, MAX_LEVEL)?)?;
	let mut visited = Vec::new();
	pyramid.subtree_v2(parent, &rows, &mut |tile| {
		visited.push(tile.id);
		let decoded = v2::decode(&decompress(&tile.payload)?)?;
		assert_eq!(decoded.systems(), rows.len() as u64);
		match decoded {
			v2::Tile::Leaf {
				truncated, records, ..
			} => {
				assert!(truncated);
				assert_eq!(records, rows[..MAX_LEAF_RECORDS]);
			}
			v2::Tile::Aggregate { cells, .. } => {
				assert_eq!(cells.len(), 1);
				assert_eq!(cells[0].heights[1], u32::try_from(MAX_LEAF_RECORDS)?);
				assert_eq!(cells[0].heights[23], 1);
				assert_eq!(cells[0].base.ages[UNKNOWN_BUCKET], 1);
				assert_eq!(cells[0].base.populated, 1);
				assert_eq!(&cells[0].heights, merged.values().next().unwrap().parts().1);
			}
		}
		Ok(())
	})?;
	assert_eq!(visited, [parent, parent.child(0)]);
	Ok(())
}

#[test]
fn counts_cannot_overflow_or_partially_merge() -> Result<()> {
	let mut base = CellSum {
		systems: u64::from(u32::MAX),
		..CellSum::default()
	};
	base.ages[0] = base.systems;
	let mut heights = [0; v2::BANDS];
	heights[12] = u32::MAX;
	let full = v2::CellSum::from_parts(base, heights)?;
	let mut sum = full;
	let mut one = v2::CellSum::default();
	one.add(0., false, 0)?;
	assert!(sum.merge(&one).is_err());
	assert!(sum.add(0., false, 0).is_err());
	assert_eq!(sum, full);
	let cells = [full.cell(0)?, full.cell(1)?];
	let raw = v2::encode_aggregate(TileId::ROOT, 1, &cells)?;
	assert_eq!(v2::decode(&raw)?.systems(), 2 * u64::from(u32::MAX));
	let mut invalid = cells[0];
	invalid.heights[0] = 1;
	assert!(v2::encode_aggregate(TileId::ROOT, 1, &[invalid]).is_err());
	assert!(v2::CellSum::from_parts(base, invalid.heights).is_err());
	base.systems += 1;
	assert!(v2::CellSum::from_parts(base, heights).is_err());
	for y in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
		assert!(one.add(y, false, 0).is_err());
	}
	assert!(one.add(0., false, BUCKETS).is_err());
	Ok(())
}

#[test]
fn bounded_single_member_and_exact_lengths() -> Result<()> {
	let raw = v2::encode_aggregate(TileId::ROOT, 1, &examples()?[..1])?;
	for end in 0..raw.len() {
		assert!(v2::decode(&raw[..end]).is_err());
	}
	let payload = compress(&raw)?;
	assert!(decompress(&payload[..payload.len() - 1]).is_err());
	assert!(decompress(&[payload.clone(), payload].concat()).is_err());
	assert!(decompress(&vec![0; MAX_PAYLOAD_BYTES + 1]).is_err());
	let mut oversized = raw;
	oversized.resize(MAX_RAW_BYTES + 1, 0);
	assert!(decompress(&compress(&oversized)?).is_err());
	assert!(v2::decode(&oversized).is_err());
	Ok(())
}

// Experimental dense layout only for comparison. Same columns, validation
// and decoded cell type, with 24 little-endian counts instead of runs.
fn dense_decode(bytes: &[u8]) -> Result<v2::Tile> {
	let width = 4 * v2::BANDS;
	decode_as(bytes, *b"EGT2", width..=width, |base, extra| {
		let data = extra.split_off(..width).context("short dense profile")?;
		let mut heights = [0; v2::BANDS];
		for (count, bytes) in heights.iter_mut().zip(data.as_chunks::<4>().0) {
			*count = u32::from_le_bytes(*bytes);
		}
		ensure!(
			heights.iter().copied().map(u64::from).sum::<u64>() == u64::from(base.systems),
			"wrong total"
		);
		Ok(v2::Cell { base, heights })
	})
}

fn measure<T>(name: &str, bytes: &[u8], decode: fn(&[u8]) -> Result<T>) -> Result<()> {
	use std::hint::black_box;
	use std::time::Instant;

	let mut samples = [0; 9];
	for elapsed in &mut samples {
		let start = Instant::now();
		for _ in 0..100 {
			black_box(decode(black_box(bytes))?);
		}
		*elapsed = start.elapsed().as_nanos() / 100;
	}
	samples.sort_unstable();
	eprintln!(
		"{name}: {} raw bytes, {} gzip bytes, {} ns/decode",
		bytes.len(),
		compress(bytes)?.len(),
		samples[4]
	);
	Ok(())
}

#[test]
#[ignore = "manual release-mode size and decode comparison"]
fn compare_height_layouts() -> Result<()> {
	for full in [false, true] {
		let cells = grid(full)?;
		let base: Vec<_> = cells.iter().map(|c| c.base).collect();
		let old = encode_aggregate(TileId::ROOT, 15, &base)?;
		let runs = v2::encode_aggregate(TileId::ROOT, 15, &cells)?;
		let mut dense = old.clone();
		dense[3] = b'2';
		for cell in cells {
			for count in cell.heights {
				dense.extend(count.to_le_bytes());
			}
		}
		assert_eq!(dense_decode(&dense)?, v2::decode(&runs)?);
		eprintln!("full={full}");
		measure("format 1", &old, decode)?;
		measure("dense", &dense, dense_decode)?;
		measure("runs", &runs, v2::decode)?;
	}
	Ok(())
}
