use super::*;
use serde_json::{Value, json};
use std::path::PathBuf;

#[path = "explorer/v2_tests.rs"]
mod height;

fn date(text: &str) -> NaiveDate {
	NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("date")
}

fn system(address: u64, x: f32, y: f32, z: f32, day: u16, flags: u8) -> System {
	System {
		address,
		x,
		y,
		z,
		day,
		flags,
	}
}

fn cell(index: u16, mean_y: f32, std_y: f32, populated: u32, ages: [u32; BUCKETS]) -> Cell {
	Cell {
		index,
		mean_y,
		std_y,
		systems: ages.iter().sum(),
		populated,
		ages,
	}
}

fn ages(pairs: &[(usize, u32)]) -> [u32; BUCKETS] {
	let mut out = [0; BUCKETS];
	for &(bucket, count) in pairs {
		out[bucket] = count;
	}
	out
}

struct Golden {
	file: &'static str,
	id: TileId,
	tile: Tile,
}

/// Golden tiles too large to list in full are stored gzip-compressed (`.gz`);
/// the contract is still their uncompressed bytes. The largest leaf is not
/// stored at all: `golden-v1.json` gives its generator and SHA-256, and the
/// browser test regenerates it.
const LISTED_RECORDS: usize = 64;
const DIGEST_ONLY: &str = "leaf-max-v1";

/// The full deepest-level leaf: record `i` of 262,144. The browser test
/// repeats this formula (`maxLeafRecord`).
#[expect(clippy::cast_precision_loss, reason = "small synthetic values")]
fn max_leaf_record(i: u64) -> System {
	System {
		address: 3 * i + 7,
		x: -65_536. + (i % 512) as f32 / 32.,
		y: (i % 1001) as f32 - 500.5,
		z: -32_768. + (i / 512 % 512) as f32 / 32.,
		day: u16::try_from(i % 65_536).expect("u16"),
		flags: u8::try_from(i % 4).expect("u8"),
	}
}

/// Shared conformance fixtures; the browser decoder reads the same files.
#[expect(
	clippy::too_many_lines,
	clippy::excessive_precision,
	reason = "one list of fixtures; coordinates are exact multiples of 1/32 ly"
)]
fn goldens() -> Vec<Golden> {
	let leaf_records = vec![
		system(5, 0., 0., 0., 4000, 3),
		system(10_477_373_803, 3.031_25, -0.093_75, 3.156_25, 0, 1),
		system(1 << 63, 255.968_75, -1000.5, 0.031_25, UNKNOWN_DAY, 0),
		system(u64::MAX - 2, 128., 4000.25, 200.5, 4729, 1),
	];
	let truncated = vec![
		system(17, 0.25, 1.5, 0.75, 3000, 1),
		system(0xfedc_ba98_7654_3210, 3.5, -2.25, 15.75, 65_534, 3),
	];
	let cells = vec![
		cell(0, 1.5, 0.5, 2, ages(&[(0, 1), (1, 2), (11, 3), (12, 4)])),
		cell(65, -7., 0., 0, ages(&[(11, 1)])),
		cell(1000, 12.25, 3.75, 1, ages(&[(6, 5), (7, 1)])),
		cell(
			2080,
			-0.125,
			1.0,
			0,
			ages(&[(2, 1), (3, 1), (4, 1), (5, 1), (8, 2)]),
		),
		cell(4095, 100., 25., 7, ages(&[(0, 70_000), (9, 9), (10, 1)])),
	];
	let leaf_id = TileId {
		level: 9,
		x: 256,
		z: 128,
	};
	let truncated_id = TileId {
		level: 13,
		x: 4096,
		z: 2048,
	};
	let aggregate_id = TileId {
		level: 2,
		x: 1,
		z: 3,
	};
	// The far corner of the deepest level: X in [65,520, 65,536) and Z in
	// [98,288, 98,304), with the extreme addresses, heights, days and flags.
	let corner_id = TileId {
		level: MAX_LEVEL,
		x: 8191,
		z: 8191,
	};
	let corner = vec![
		system(0, 65_520., -1e9, 98_288., 0, 0),
		system(1, 65_535.968_75, 1e9, 98_303.968_75, UNKNOWN_DAY, 2),
		system(1 << 32, 65_527.5, -0.031_25, 98_295.25, 65_534, 1),
		system(u64::MAX, 65_535.968_75, 0., 98_288., 1, 3),
	];
	// A full leaf at the deepest level, truncated far beyond its records.
	let max_leaf_id = TileId {
		level: MAX_LEVEL,
		x: 0,
		z: 0,
	};
	let max_leaf: Vec<System> = (0..MAX_LEAF_RECORDS as u64).map(max_leaf_record).collect();
	// A full aggregate at the deepest aggregate level, with a cell at the
	// 32-bit count limit and every age bucket in use.
	let max_aggregate_id = TileId {
		level: MAX_LEVEL - 1,
		x: 4095,
		z: 4095,
	};
	#[expect(clippy::cast_precision_loss, reason = "small synthetic values")]
	let max_cells: Vec<Cell> = (0..u16::try_from(GRID_CELLS).expect("u16"))
		.map(|index| {
			let i = u32::from(index);
			let mut counts = [0; BUCKETS];
			for (b, count) in counts.iter_mut().enumerate() {
				*count = (i + u32::try_from(b).expect("u32")) % 3;
			}
			counts[usize::from(index) % BUCKETS] += 1;
			if index == 4095 {
				counts = [1; BUCKETS];
				counts[0] = u32::MAX - 12;
			}
			cell(
				index,
				i as f32 / 8. - 256.,
				(i % 17) as f32 / 4.,
				i % 2,
				counts,
			)
		})
		.collect();
	vec![
		Golden {
			file: "leaf-v1.bin",
			id: leaf_id,
			tile: Tile::Leaf {
				id: leaf_id,
				systems: 4,
				truncated: false,
				records: leaf_records,
			},
		},
		Golden {
			file: "leaf-truncated-v1.bin",
			id: truncated_id,
			tile: Tile::Leaf {
				id: truncated_id,
				systems: 300_000,
				truncated: true,
				records: truncated,
			},
		},
		Golden {
			file: "leaf-corner-v1.bin",
			id: corner_id,
			tile: Tile::Leaf {
				id: corner_id,
				systems: 4,
				truncated: false,
				records: corner,
			},
		},
		Golden {
			file: "leaf-empty-root-v1.bin",
			id: TileId::ROOT,
			tile: Tile::Leaf {
				id: TileId::ROOT,
				systems: 0,
				truncated: false,
				records: Vec::new(),
			},
		},
		Golden {
			file: DIGEST_ONLY,
			id: max_leaf_id,
			tile: Tile::Leaf {
				id: max_leaf_id,
				systems: 1 << 40,
				truncated: true,
				records: max_leaf,
			},
		},
		Golden {
			file: "aggregate-max-v1.bin.gz",
			id: max_aggregate_id,
			tile: Tile::Aggregate {
				id: max_aggregate_id,
				systems: max_cells.iter().map(|c| u64::from(c.systems)).sum(),
				child_mask: 15,
				cells: max_cells,
			},
		},
		Golden {
			file: "aggregate-v1.bin",
			id: aggregate_id,
			tile: Tile::Aggregate {
				id: aggregate_id,
				systems: cells.iter().map(|c| u64::from(c.systems)).sum(),
				child_mask: 0b1011,
				cells,
			},
		},
	]
}

fn encode(tile: &Tile) -> Result<Vec<u8>> {
	match tile {
		Tile::Leaf {
			id,
			systems,
			records,
			..
		} => encode_leaf(*id, *systems, records),
		Tile::Aggregate {
			id,
			child_mask,
			cells,
			..
		} => encode_aggregate(*id, *child_mask, cells),
	}
}

fn describe(golden: &Golden) -> Value {
	let id = golden.id;
	let mut out = json!({"file": golden.file, "level": id.level, "x": id.x, "z": id.z});
	match &golden.tile {
		Tile::Leaf {
			systems,
			truncated,
			records,
			..
		} => {
			out["kind"] = json!("leaf");
			out["systems"] = json!(systems.to_string());
			out["truncated"] = json!(truncated);
			out["child_mask"] = json!(0);
			let record = |r: &System| {
				// Exact f64 values: an f32's shortest decimal is a different f64.
				json!({"address": r.address.to_string(), "x": f64::from(r.x), "y": f64::from(r.y),
					"z": f64::from(r.z), "day": r.day, "flags": r.flags})
			};
			out["count"] = json!(records.len());
			if records.len() > LISTED_RECORDS {
				out["first"] = records.first().map(record).into();
				out["last"] = records.last().map(record).into();
			} else {
				out["records"] = records.iter().map(record).collect();
			}
		}
		Tile::Aggregate {
			systems,
			child_mask,
			cells,
			..
		} => {
			out["kind"] = json!("aggregate");
			out["systems"] = json!(systems.to_string());
			out["truncated"] = json!(false);
			out["child_mask"] = json!(child_mask);
			let described = |c: &Cell| {
				json!({"index": c.index, "mean_y": f64::from(c.mean_y), "std_y": f64::from(c.std_y),
					"systems": c.systems, "populated": c.populated, "ages": c.ages})
			};
			out["count"] = json!(cells.len());
			if cells.len() > LISTED_RECORDS {
				out["first"] = cells.first().map(described).into();
				out["last"] = cells.last().map(described).into();
			} else {
				out["cells"] = cells.iter().map(described).collect();
			}
		}
	}
	out
}

fn golden_dir() -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/explorer")
}

/// Set `EDDINGTON_UPDATE_EXPLORER_GOLDEN=1` to rewrite the fixtures after a
/// deliberate format change; the browser test must then be updated too.
#[test]
fn encoder_matches_golden_files() -> Result<()> {
	let dir = golden_dir();
	let update = std::env::var_os("EDDINGTON_UPDATE_EXPLORER_GOLDEN").is_some();
	let mut described = Vec::new();
	for golden in goldens() {
		let bytes = encode(&golden.tile)?;
		assert_eq!(decode(&bytes)?, golden.tile, "{}", golden.file);
		let mut entry = describe(&golden);
		if golden.file == DIGEST_ONLY {
			use sha2::{Digest, Sha256};
			entry["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
			described.push(entry);
			continue;
		}
		let path = dir.join(golden.file);
		let gzip = std::path::Path::new(golden.file).extension() == Some("gz".as_ref());
		if update {
			std::fs::create_dir_all(&dir)?;
			std::fs::write(
				&path,
				if gzip {
					compress(&bytes)?
				} else {
					bytes.clone()
				},
			)?;
		}
		let mut stored =
			std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
		if gzip {
			stored = decompress(&stored)?;
		}
		assert_eq!(bytes, stored, "{} differs from the encoder", golden.file);
		described.push(entry);
	}
	let random = random_tiles()?;
	let mut stream = Vec::new();
	for tile in &random {
		let bytes = encode(tile)?;
		stream.extend_from_slice(&u32::try_from(bytes.len())?.to_le_bytes());
		stream.extend_from_slice(&bytes);
	}
	let path = dir.join("random-v1.bin.gz");
	if update {
		std::fs::write(&path, compress(&stream)?)?;
	}
	assert_eq!(
		decompress(&std::fs::read(&path)?)?,
		stream,
		"random-v1.bin.gz differs from the encoder"
	);
	let rejects = rejections(&dir)?;
	let path = dir.join("reject-v1.json");
	let text = format!("{}\n", serde_json::to_string_pretty(&rejects)?);
	if update {
		std::fs::write(&path, &text)?;
	}
	assert_eq!(std::fs::read_to_string(path)?, text);
	let manifest = Manifest::new(&AgeEdges::new(date("2026-12-13"))?);
	let expected = json!({"format": FORMAT, "tiles": described, "manifest": manifest});
	let text = format!("{}\n", serde_json::to_string_pretty(&expected)?);
	let path = dir.join("golden-v1.json");
	if update {
		std::fs::write(&path, &text)?;
	}
	assert_eq!(std::fs::read_to_string(path)?, text);
	Ok(())
}

/// Small random tiles of every shape: leaves at every level, truncated and
/// not, and aggregates with random cells and masks.
#[expect(clippy::cast_precision_loss, reason = "synthetic values")]
fn random_tiles() -> Result<Vec<Tile>> {
	let mut next = random(0x5eed);
	let mut tiles = Vec::new();
	for t in 0..96u64 {
		let level = u8::try_from(next() % u64::from(MAX_LEVEL + 1))?;
		let side = 1u64 << level;
		let id = TileId {
			level,
			x: u32::try_from(next() % side)?,
			z: u32::try_from(next() % side)?,
		};
		if t % 3 != 0 || level == MAX_LEVEL {
			let n = usize::try_from(1 + next() % 40)?;
			let mut addresses: Vec<u64> = (0..n)
				.map(|_| match next() % 8 {
					0 => next() % 16,
					1 => u64::MAX - next() % 16,
					_ => next(),
				})
				.collect();
			addresses.sort_unstable();
			addresses.dedup();
			let coordinate = |r: u64| match r % 6 {
				0 => 0.,
				1 => -0.031_25,
				2 => 1e9,
				3 => -1e9,
				_ => ((r >> 8) % 8_000_000) as f32 / 32. - 125_000.,
			};
			let records: Vec<System> = addresses
				.into_iter()
				.map(|address| System {
					address,
					x: coordinate(next()),
					y: coordinate(next()),
					z: coordinate(next()),
					day: match next() % 4 {
						0 => 0,
						1 => UNKNOWN_DAY,
						_ => u16::try_from(next() % 65_536).expect("u16"),
					},
					flags: u8::try_from(next() % 4).expect("u8"),
				})
				.collect();
			let systems = records.len() as u64 + if t % 5 == 0 { next() % 1000 + 1 } else { 0 };
			tiles.push(Tile::Leaf {
				id,
				systems,
				truncated: systems > records.len() as u64,
				records,
			});
		} else {
			let mut indices: Vec<u16> = (0..=next() % 200)
				.map(|_| u16::try_from(next() % GRID_CELLS as u64).expect("u16"))
				.collect();
			indices.sort_unstable();
			indices.dedup();
			let mut mask = 0u8;
			let cells: Vec<Cell> = indices
				.into_iter()
				.map(|index| {
					mask |= 1 << quadrant_of_cell(index);
					let mut counts = [0; BUCKETS];
					for count in &mut counts {
						*count = u32::try_from(next() % 3)?;
					}
					counts[usize::try_from(next() % BUCKETS as u64)?] += 1;
					let systems: u32 = counts.iter().sum();
					Ok(cell(
						index,
						(next() % 20_000) as f32 / 4. - 2500.,
						(next() % 4000) as f32 / 8.,
						u32::try_from(next() % (u64::from(systems) + 1))?,
						counts,
					))
				})
				.collect::<Result<_>>()?;
			// A set bit may name a quadrant without cells; the format allows it.
			let mask = mask | u8::try_from(next() % 16)? & mask.wrapping_neg();
			tiles.push(Tile::Aggregate {
				id: TileId {
					level: id.level.min(MAX_LEVEL - 1),
					x: id.x >> u8::from(id.level == MAX_LEVEL),
					z: id.z >> u8::from(id.level == MAX_LEVEL),
				},
				systems: cells.iter().map(|c| u64::from(c.systems)).sum(),
				child_mask: mask,
				cells,
			});
		}
	}
	Ok(tiles)
}

/// Property: any valid tile encodes, decodes to itself and re-encodes to the
/// same bytes.
#[test]
fn random_tiles_round_trip() -> Result<()> {
	for tile in random_tiles()? {
		let bytes = encode(&tile)?;
		let decoded = decode(&bytes)?;
		assert_eq!(decoded, tile);
		assert_eq!(encode(&decoded)?, bytes);
		assert_eq!(decode(&decompress(&compress(&bytes)?)?)?, tile);
	}
	Ok(())
}

/// Name, base file, byte edits and an optional new length.
type Case = (
	&'static str,
	&'static str,
	Vec<(usize, Vec<u8>)>,
	Option<usize>,
);

/// Malformed variants of golden tiles, one per decoder rule. The browser
/// decoder must reject the same list (`reject-v1.json`).
#[expect(clippy::too_many_lines, reason = "one case per rule")]
fn rejections(dir: &std::path::Path) -> Result<Value> {
	const LEAF: &str = "leaf-v1.bin";
	const AGGREGATE: &str = "aggregate-v1.bin";
	const EMPTY: &str = "leaf-empty-root-v1.bin";
	// leaf-v1.bin holds 4 records; aggregate-v1.bin holds 5 cells, mask 0b1011.
	let (n, m) = (4, 5);
	let a = aligned_aggregate_offset(m);
	let aggregate_systems = {
		let bytes = std::fs::read(dir.join(AGGREGATE))?;
		u64::from_le_bytes(bytes[16..24].try_into()?)
	};
	let u16b = |v: u16| v.to_le_bytes().to_vec();
	let u32b = |v: u32| v.to_le_bytes().to_vec();
	let u64b = |v: u64| v.to_le_bytes().to_vec();
	let f32b = |v: f32| v.to_le_bytes().to_vec();
	let set = |at: usize, bytes: Vec<u8>| vec![(at, bytes)];
	let cases: Vec<Case> = vec![
		("header shorter than 32 bytes", LEAF, vec![], Some(31)),
		("magic", LEAF, set(3, vec![b'2']), None),
		("kind 0", LEAF, set(4, vec![0]), None),
		("kind 3", AGGREGATE, set(4, vec![3]), None),
		("level above 13", LEAF, set(5, vec![14]), None),
		("x outside the level", LEAF, set(8, u32b(512)), None),
		("z outside the level", AGGREGATE, set(12, u32b(4)), None),
		("reserved header flag", LEAF, set(6, vec![2]), None),
		(
			"reserved header flag on an aggregate",
			AGGREGATE,
			set(6, vec![0x80]),
			None,
		),
		("reserved byte 29", LEAF, set(29, vec![1]), None),
		("reserved byte 30", AGGREGATE, set(30, vec![1]), None),
		("reserved byte 31", LEAF, set(31, vec![0x80]), None),
		("leaf child mask", LEAF, set(7, vec![1]), None),
		("leaf age buckets", LEAF, set(28, vec![13]), None),
		(
			"leaf above the record limit",
			LEAF,
			set(24, u32b(262_145)),
			None,
		),
		("leaf trailing byte", LEAF, vec![], Some(32 + 23 * n + 1)),
		("leaf missing byte", LEAF, vec![], Some(32 + 23 * n - 1)),
		(
			"leaf truncated without excess systems",
			LEAF,
			set(6, vec![1]),
			None,
		),
		(
			"leaf system count differs from records",
			LEAF,
			set(16, u64b(5)),
			None,
		),
		("leaf addresses repeat", LEAF, set(40, u64b(5)), None),
		(
			"leaf addresses descend",
			LEAF,
			set(32, u64b(u64::MAX)),
			None,
		),
		("leaf x is NaN", LEAF, set(32 + 8 * n, f32b(f32::NAN)), None),
		(
			"leaf y is infinite",
			LEAF,
			set(32 + 8 * n + 4, f32b(f32::INFINITY)),
			None,
		),
		(
			"leaf z is negative infinity",
			LEAF,
			set(32 + 8 * n + 20, f32b(f32::NEG_INFINITY)),
			None,
		),
		("leaf flag bit 2", LEAF, set(32 + 22 * n, vec![4]), None),
		(
			"leaf flag bit 7",
			LEAF,
			set(32 + 22 * n + 3, vec![0x81]),
			None,
		),
		("empty leaf below the root", EMPTY, set(5, vec![1]), None),
		(
			"empty root counts systems",
			EMPTY,
			vec![(6, vec![1]), (16, u64b(1))],
			None,
		),
		("aggregate truncated", AGGREGATE, set(6, vec![1]), None),
		("aggregate child mask 0", AGGREGATE, set(7, vec![0]), None),
		(
			"aggregate child mask above 15",
			AGGREGATE,
			set(7, vec![0x1b]),
			None,
		),
		(
			"aggregate at the maximum level",
			AGGREGATE,
			set(5, vec![13]),
			None,
		),
		(
			"aggregate age buckets 12",
			AGGREGATE,
			set(28, vec![12]),
			None,
		),
		("aggregate age buckets 0", AGGREGATE, set(28, vec![0]), None),
		(
			"aggregate without records",
			AGGREGATE,
			set(24, u32b(0)),
			None,
		),
		(
			"aggregate above 4,096 records",
			AGGREGATE,
			set(24, u32b(4097)),
			None,
		),
		(
			"aggregate trailing bytes",
			AGGREGATE,
			vec![],
			Some(a + 68 * m + 4),
		),
		(
			"aggregate missing byte",
			AGGREGATE,
			vec![],
			Some(a + 68 * m - 1),
		),
		(
			"aggregate padding",
			AGGREGATE,
			set(32 + 2 * m, vec![1]),
			None,
		),
		(
			"cell index above 4,095",
			AGGREGATE,
			set(32 + 2 * 4, u16b(4096)),
			None,
		),
		("cell indices repeat", AGGREGATE, set(34, u16b(0)), None),
		("cell indices descend", AGGREGATE, set(32, u16b(100)), None),
		(
			"empty cell",
			AGGREGATE,
			vec![
				(a + 8 * m + 4, u32b(0)),
				(a + 16 * m + 4 * (11 * m + 1), u32b(0)),
				(16, u64b(aggregate_systems - 1)),
			],
			None,
		),
		(
			"populated above systems",
			AGGREGATE,
			set(a + 12 * m + 4, u32b(2)),
			None,
		),
		("mean Y is NaN", AGGREGATE, set(a, f32b(f32::NAN)), None),
		(
			"mean Y is infinite",
			AGGREGATE,
			set(a + 4, f32b(f32::INFINITY)),
			None,
		),
		(
			"Y deviation is negative",
			AGGREGATE,
			set(a + 4 * m, f32b(-0.5)),
			None,
		),
		(
			"Y deviation is NaN",
			AGGREGATE,
			set(a + 4 * m + 4, f32b(f32::NAN)),
			None,
		),
		(
			"Y deviation is infinite",
			AGGREGATE,
			set(a + 4 * m + 8, f32b(f32::INFINITY)),
			None,
		),
		(
			"cell in a quadrant without a child",
			AGGREGATE,
			set(7, vec![0b0011]),
			None,
		),
		(
			"age buckets do not sum to systems",
			AGGREGATE,
			set(a + 16 * m, u32b(2)),
			None,
		),
		(
			"cells do not sum to the header",
			AGGREGATE,
			set(16, u64b(aggregate_systems + 1)),
			None,
		),
	];
	reject_cases(dir, cases, FORMAT, decode)
}

fn reject_cases<T>(
	dir: &std::path::Path,
	cases: Vec<Case>,
	format: i16,
	decode: fn(&[u8]) -> Result<T>,
) -> Result<Value> {
	let mut out = Vec::new();
	for (name, base, edits, length) in cases {
		let mut bytes = std::fs::read(dir.join(base))?;
		decode(&bytes).with_context(|| format!("{base} decodes"))?;
		for (at, value) in &edits {
			bytes[*at..*at + value.len()].copy_from_slice(value);
		}
		if let Some(length) = length {
			bytes.resize(length, 0);
		}
		assert!(decode(&bytes).is_err(), "decoder accepted {name}");
		out.push(json!({"name": name, "base": base, "length": length,
			"set": edits.iter().map(|(at, value)| json!([at, value])).collect::<Vec<_>>()}));
	}
	Ok(json!({"format": format, "cases": out}))
}

#[test]
fn leaf_layout_matches_the_documented_offsets() -> Result<()> {
	let records = [
		system(5, 1.5, -2.25, 3., 17, 2),
		system(0xfedc_ba98_7654_3210, 4., 5., 6., UNKNOWN_DAY, 1),
	];
	let id = TileId {
		level: 13,
		x: 4097,
		z: 8191,
	};
	let bytes = encode_leaf(id, 300_000, &records)?;
	let n = 2;
	assert_eq!(bytes.len(), 32 + 23 * n);
	assert_eq!(&bytes[..8], &[0x45, 0x47, 0x54, 0x31, 2, 13, 1, 0]);
	assert_eq!(bytes[8..12], 4097u32.to_le_bytes());
	assert_eq!(bytes[12..16], 8191u32.to_le_bytes());
	assert_eq!(bytes[16..24], 300_000u64.to_le_bytes());
	assert_eq!(bytes[24..28], 2u32.to_le_bytes());
	assert_eq!(bytes[28..32], [0, 0, 0, 0]);
	assert_eq!(bytes[40..48], 0xfedc_ba98_7654_3210u64.to_le_bytes());
	assert_eq!(
		bytes[32 + 8 * n + 4..32 + 8 * n + 8],
		(-2.25f32).to_le_bytes()
	);
	assert_eq!(bytes[32 + 20 * n + 2..32 + 20 * n + 4], [0xff, 0xff]);
	assert_eq!(bytes[32 + 22 * n..], [2, 1]);
	Ok(())
}

#[test]
fn aggregate_layout_aligns_and_is_bucket_major() -> Result<()> {
	assert_eq!(aligned_aggregate_offset(1), 36);
	assert_eq!(aligned_aggregate_offset(2), 36);
	assert_eq!(aligned_aggregate_offset(3), 40);
	let cells = [
		cell(0, 1.5, 0.5, 2, ages(&[(0, 1), (1, 2), (11, 3), (12, 4)])),
		cell(65, -7., 0., 0, ages(&[(11, 1)])),
		cell(4095, 100., 25., 7, ages(&[(0, 70_000)])),
	];
	let bytes = encode_aggregate(TileId::ROOT, 15, &cells)?;
	assert_eq!(bytes.len(), 40 + 68 * 3);
	assert_eq!(bytes[16..24], 70_011u64.to_le_bytes());
	assert_eq!(bytes[34..36], 65u16.to_le_bytes());
	assert_eq!(bytes[38..40], [0, 0]);
	assert_eq!(bytes[40 + 8..40 + 12], 100f32.to_le_bytes());
	assert_eq!(bytes[40 + 24..40 + 28], 10u32.to_le_bytes());
	assert_eq!(
		bytes[40 + 48 + 4 * 36..40 + 48 + 4 * 37],
		4u32.to_le_bytes()
	);
	Ok(())
}

#[test]
fn encoders_and_decoder_reject_malformed_tiles() -> Result<()> {
	let records = [system(9, 0., 0., 0., 0, 0), system(3, 0., 0., 0., 0, 0)];
	assert!(encode_leaf(TileId::ROOT, 2, &records).is_err());
	assert!(encode_leaf(TileId::ROOT, 1, &records[..1]).is_ok());
	assert!(encode_leaf(TileId::ROOT, 0, &records[..1]).is_err());
	let bad_id = TileId {
		level: 2,
		x: 4,
		z: 0,
	};
	assert!(encode_leaf(bad_id, 0, &[]).is_err());
	assert!(encode_leaf(TileId::ROOT, 0, &[]).is_ok());
	assert!(encode_leaf(TileId::ROOT.child(0), 0, &[]).is_err());
	assert!(encode_leaf(TileId::ROOT, 1, &[system(1, f32::NAN, 0., 0., 0, 0)]).is_err());
	assert!(encode_leaf(TileId::ROOT, 1, &[system(1, 0., f32::INFINITY, 0., 0, 0)]).is_err());
	assert!(encode_leaf(TileId::ROOT, 1, &[system(1, 0., 0., 0., 0, 4)]).is_err());
	let mut tall = cell(0, 0., 0., 0, ages(&[(0, 1)]));
	tall.mean_y = f32::NAN;
	assert!(encode_aggregate(TileId::ROOT, 1, &[tall]).is_err());
	tall.mean_y = 0.;
	tall.std_y = -1.;
	assert!(encode_aggregate(TileId::ROOT, 1, &[tall]).is_err());
	let good = cell(0, 0., 0., 0, ages(&[(0, 1)]));
	assert!(encode_aggregate(TileId::ROOT, 0, &[good]).is_err());
	assert!(encode_aggregate(TileId::ROOT, 2, &[good]).is_err());
	assert!(encode_aggregate(TileId::ROOT, 1, &[]).is_err());
	assert!(encode_aggregate(TileId::ROOT, 1, &[good, good]).is_err());
	let mut uneven = good;
	uneven.systems = 2;
	assert!(encode_aggregate(TileId::ROOT, 1, &[uneven]).is_err());
	let leaf_at_max = TileId {
		level: MAX_LEVEL,
		x: 0,
		z: 0,
	};
	assert!(encode_aggregate(leaf_at_max, 1, &[good]).is_err());

	let aggregate = encode_aggregate(TileId::ROOT, 1, &[good])?;
	let leaf = encode_leaf(TileId::ROOT, 1, &records[..1])?;
	let mutate = |source: &[u8], at: usize, value: u8| {
		let mut bytes = source.to_vec();
		bytes[at] = value;
		bytes
	};
	for (name, bytes) in [
		("empty", vec![]),
		("magic", mutate(&aggregate, 3, b'2')),
		("kind", mutate(&aggregate, 4, 3)),
		("level", mutate(&aggregate, 5, 14)),
		("flags", mutate(&aggregate, 6, 2)),
		("reserved", mutate(&aggregate, 30, 1)),
		("systems", mutate(&aggregate, 16, 2)),
		("mask", mutate(&aggregate, 7, 2)),
		("leaf mask", mutate(&leaf, 7, 1)),
		("leaf truncated", mutate(&leaf, 6, 1)),
		("leaf trailing", [leaf.clone(), vec![0]].concat()),
		("leaf short", leaf[..leaf.len() - 1].to_vec()),
	] {
		assert!(decode(&bytes).is_err(), "{name}");
	}
	Ok(())
}

#[test]
fn gzip_round_trips_and_bounds_the_output() -> Result<()> {
	let raw = encode_leaf(TileId::ROOT, 1, &[system(1, 0., 0., 0., 0, 0)])?;
	assert_eq!(decompress(&compress(&raw)?)?, raw);
	let oversized = compress(&vec![0; MAX_RAW_BYTES + 1])?;
	assert!(decompress(&oversized).is_err());
	assert!(decompress(b"not gzip").is_err());
	Ok(())
}

#[test]
fn age_edges_follow_calendar_months() -> Result<()> {
	let edges = AgeEdges::new(date("2026-12-13"))?;
	assert_eq!(edges.instants()[0], "2026-11-13T00:00:00Z");
	assert_eq!(edges.instants()[10], "2021-12-13T00:00:00Z");
	let march = AgeEdges::new(date("2026-03-31"))?;
	assert_eq!(march.dates[0], date("2026-02-28"));
	assert_eq!(march.dates[1], date("2026-01-31"));
	assert_eq!(day_number(date("2014-01-01")), 0);
	assert_eq!(day_number(date("2013-06-01")), 0);
	assert_eq!(day_number(date("2200-01-01")), UNKNOWN_DAY);
	let day = |text: &str| day_number(date(text));
	assert_eq!(edges.bucket(day("2026-12-13")), 0);
	assert_eq!(edges.bucket(day("2026-11-13")), 0);
	assert_eq!(edges.bucket(day("2026-11-12")), 1);
	assert_eq!(edges.bucket(day("2026-10-13")), 1);
	assert_eq!(edges.bucket(day("2026-10-12")), 2);
	assert_eq!(edges.bucket(day("2021-12-13")), 10);
	assert_eq!(edges.bucket(day("2021-12-12")), 11);
	assert_eq!(edges.bucket(0), 11);
	assert_eq!(edges.bucket(UNKNOWN_DAY), UNKNOWN_BUCKET);
	Ok(())
}

#[test]
fn geometry_follows_the_root_square() {
	let sol = Fine::locate(0., 0.).expect("inside");
	assert_eq!(
		TileId::of_fine(13, sol),
		TileId {
			level: 13,
			x: 4096,
			z: 2048
		}
	);
	assert_eq!(TileId::of_fine(0, sol), TileId::ROOT);
	assert_eq!(sol.partition(), 16 * 64 + 32);
	assert_eq!(
		TileId::of_partition(16 * 64 + 32).child(3).partition(),
		Some(16 * 64 + 32)
	);
	assert_eq!(TileId::ROOT.partition(), None);
	assert!(Fine::locate(65_536., 0.).is_none());
	assert!(Fine::locate(-65_536., -32_768.).is_some());
	assert!(Fine::locate(0., 98_304.).is_none());
	assert!(Fine::locate(f32::NAN, 0.).is_none());
	// The cell holding X at level 5 is the parent of its level-6 cell.
	let p = Fine::locate(-9530.5, 19_808.125).expect("inside");
	let (x5, z5) = p.cell(5);
	let (x6, z6) = p.cell(6);
	assert_eq!((x6 >> 1, z6 >> 1), (x5, z5));
	assert_eq!(quadrant_of_cell(31), 0);
	assert_eq!(quadrant_of_cell(32), 1);
	assert_eq!(quadrant_of_cell(32 * 64), 2);
	assert_eq!(quadrant_of_cell(4095), 3);
}

#[test]
fn cell_sums_merge_like_direct_accumulation() {
	let values = [1.5f32, -7., 100., 3.25, 0., -12.5, 44.];
	let mut direct = CellSum::default();
	let mut left = CellSum::default();
	let mut right = CellSum::default();
	for (i, &y) in values.iter().enumerate() {
		direct.add(y, i % 2 == 0, i % BUCKETS);
		if i < 3 { &mut left } else { &mut right }.add(y, i % 2 == 0, i % BUCKETS);
	}
	left.merge(&right);
	assert_eq!(left.systems, direct.systems);
	assert_eq!(left.ages, direct.ages);
	assert!((left.mean - direct.mean).abs() < 1e-9);
	assert!((left.m2 - direct.m2).abs() < 1e-6);
	let bytes = direct.to_bytes(7, 9);
	assert_eq!(CellSum::from_bytes(&bytes), ((7, 9), direct));
}

fn random(seed: u64) -> impl FnMut() -> u64 {
	let mut state = seed;
	move || {
		state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut z = state;
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		z ^ (z >> 31)
	}
}

#[expect(clippy::cast_precision_loss, reason = "synthetic coordinates")]
fn synthetic(count: u64) -> Vec<System> {
	let mut next = random(7);
	let mut out: Vec<System> = (0..count)
		.map(|i| {
			let spread = if i % 3 == 0 { 40. } else { 9000. };
			let coordinate = |r: u64| ((r % 1_000_000) as f32 / 1_000_000. - 0.5) * spread * 2.;
			let snap = |v: f32| (v * 32.).round() / 32.;
			let (x, y, z) = (next(), next(), next());
			System {
				address: next(),
				x: snap(coordinate(x)),
				y: snap(coordinate(y) / 10.),
				z: snap(coordinate(z) + 1000.),
				day: if i % 50 == 0 {
					UNKNOWN_DAY
				} else {
					u16::try_from(next() % 4800).expect("fits")
				},
				flags: u8::try_from(next() % 4).expect("fits") & 3 | 1,
			}
		})
		.collect();
	out.sort_unstable_by_key(|s| s.address);
	out.dedup_by_key(|s| s.address);
	out
}

#[test]
fn subtree_places_every_system_once_and_parents_sum_children() -> Result<()> {
	let systems = synthetic(20_000);
	let mut pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	pyramid.leaf_cap = 300;
	let mut tiles = BTreeMap::new();
	pyramid.subtree(TileId::ROOT, &systems, &mut |tile| {
		let decoded = decode(&decompress(&tile.payload)?)?;
		assert_eq!(decoded.systems(), tile.systems);
		assert!(tiles.insert(tile.id, decoded).is_none());
		Ok(())
	})?;
	let mut placed: Vec<System> = tiles
		.values()
		.filter_map(|tile| match tile {
			Tile::Leaf { records, .. } => Some(records.clone()),
			Tile::Aggregate { .. } => None,
		})
		.flatten()
		.collect();
	placed.sort_unstable_by_key(|s| s.address);
	assert_eq!(placed, systems);
	for tile in tiles.values() {
		let Tile::Aggregate {
			id,
			child_mask,
			cells,
			..
		} = tile
		else {
			continue;
		};
		// Rebuild this tile's cells from its children.
		let mut from_children = Summary::new();
		for i in 0..4u8 {
			let child = tiles.get(&id.child(i));
			assert_eq!(child.is_some(), child_mask & (1 << i) != 0);
			let below = match child {
				None => continue,
				Some(Tile::Leaf { records, .. }) => pyramid.summarize(records, id.level),
				Some(Tile::Aggregate { id, cells, .. }) => {
					let mut fine = Summary::new();
					for c in cells {
						let gx = id.x * GRID + u32::from(c.index) % GRID;
						let gz = id.z * GRID + u32::from(c.index) / GRID;
						let sum = fine.entry((gx, gz)).or_default();
						sum.systems = c.systems.into();
						sum.populated = c.populated.into();
						for (age, &value) in sum.ages.iter_mut().zip(&c.ages) {
							*age = value.into();
						}
					}
					coarsen(&fine)
				}
			};
			for (key, sum) in below {
				from_children.entry(key).or_default().merge(&sum);
			}
		}
		assert_eq!(from_children.len(), cells.len());
		for c in cells {
			let key = (
				id.x * GRID + u32::from(c.index) % GRID,
				id.z * GRID + u32::from(c.index) / GRID,
			);
			let sum = &from_children[&key];
			assert_eq!(u64::from(c.systems), sum.systems);
			assert_eq!(u64::from(c.populated), sum.populated);
			assert!(c.ages.iter().zip(sum.ages).all(|(&a, b)| u64::from(a) == b));
		}
	}
	Ok(())
}

#[test]
fn deep_columns_stop_at_the_maximum_level_and_truncate() -> Result<()> {
	let mut pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	pyramid.leaf_cap = 4;
	let systems: Vec<System> = (1..=10u8)
		.map(|i| system(i.into(), 0.125, f32::from(i), 0.125, 100, 0))
		.collect();
	let mut leaves = Vec::new();
	pyramid.subtree(TileId::ROOT, &systems, &mut |tile| {
		if tile.kind == Kind::Leaf {
			leaves.push(decode(&decompress(&tile.payload)?)?);
		}
		Ok(())
	})?;
	assert_eq!(leaves.len(), 1);
	assert_eq!(leaves[0].id().level, MAX_LEVEL);
	assert_eq!(leaves[0].systems(), 10);
	let big: Vec<System> = (1..=u64::try_from(MAX_LEAF_RECORDS)? + 2)
		.map(|i| system(i, 0.125, 0., 0.125, 0, 0))
		.collect();
	let tile = pyramid.leaf(TileId::ROOT, &big)?;
	let Tile::Leaf {
		truncated, records, ..
	} = decode(&decompress(&tile.payload)?)?
	else {
		bail!("not a leaf");
	};
	assert!(truncated);
	assert_eq!(records.len(), MAX_LEAF_RECORDS);
	assert_eq!(
		records.last().map(|r| r.address),
		Some(MAX_LEAF_RECORDS as u64)
	);
	Ok(())
}

/// Payload sizes for a synthetic galaxy: a dense bubble, a cluster, a disc and
/// a sparse halo, with random addresses (an upper bound for leaf size). Run
/// with `EDDINGTON_EXPLORER_MEASURE_SYSTEMS=<count>` and `--ignored --nocapture`.
#[test]
#[ignore = "manual size estimate"]
#[expect(
	clippy::cast_precision_loss,
	reason = "synthetic coordinates and rates"
)]
fn measure_synthetic_pyramid() -> Result<()> {
	// Runs only on request, so `--include-ignored` lanes stay fast.
	let Some(count) = std::env::var("EDDINGTON_EXPLORER_MEASURE_SYSTEMS")
		.ok()
		.and_then(|value| value.parse::<u64>().ok())
	else {
		return Ok(());
	};
	let mut next = random(3);
	let mut unit = move || (next() >> 11) as f64 / (1u64 << 53) as f64;
	let mut systems = Vec::with_capacity(usize::try_from(count)?);
	for i in 0..count {
		let mut gauss =
			|| (-2. * (1. - unit()).ln()).sqrt() * (2. * std::f64::consts::PI * unit()).cos();
		let kind = (i % 100) as f64 / 100.;
		let (x, y, z) = if kind < 0.35 {
			(gauss() * 120., gauss() * 60., gauss() * 120.)
		} else if kind < 0.45 {
			(
				-9530. + gauss() * 300.,
				-910. + gauss() * 80.,
				19_808. + gauss() * 300.,
			)
		} else if kind < 0.95 {
			let (r, a) = (gauss().abs() * 15_000., gauss() * 3.);
			(r * a.cos(), gauss() * 400., 25_900. + r * a.sin())
		} else {
			(
				gauss() * 30_000.,
				gauss() * 1500.,
				25_900. + gauss() * 30_000.,
			)
		};
		#[expect(clippy::cast_possible_truncation, reason = "synthetic coordinates")]
		let snap = |v: f64| ((v * 32.).round() / 32.) as f32;
		let age = (gauss().abs() * 900.).min(4000.);
		#[expect(
			clippy::cast_possible_truncation,
			clippy::cast_sign_loss,
			reason = "bounded"
		)]
		let day = if i % 50 == 0 {
			UNKNOWN_DAY
		} else {
			4729 - age as u16
		};
		systems.push(System {
			address: i.wrapping_mul(0x9e37_79b9_7f4a_7c15),
			x: snap(x),
			y: snap(y),
			z: snap(z),
			day,
			flags: u8::from(i % 10 == 0) * 3,
		});
	}
	systems.retain(|s| s.fine().is_some());
	systems.sort_unstable_by_key(|s| s.address);
	let pyramid = Pyramid::new(AgeEdges::new(date("2026-12-13"))?);
	let started = std::time::Instant::now();
	let (mut leaves, mut aggregates, mut leaf_bytes, mut aggregate_bytes) =
		(0u64, 0u64, 0u64, 0u64);
	pyramid.subtree(TileId::ROOT, &systems, &mut |tile| {
		match tile.kind {
			Kind::Leaf => {
				leaves += 1;
				leaf_bytes += tile.payload.len() as u64;
			}
			Kind::Aggregate => {
				aggregates += 1;
				aggregate_bytes += tile.payload.len() as u64;
			}
		}
		Ok(())
	})?;
	let n = systems.len() as f64;
	println!(
		"{}",
		json!({"systems": systems.len(), "leaf_tiles": leaves, "aggregate_tiles": aggregates,
			"leaf_bytes": leaf_bytes, "aggregate_bytes": aggregate_bytes,
			"leaf_bytes_per_system": leaf_bytes as f64 / n,
			"aggregate_bytes_per_system": aggregate_bytes as f64 / n,
			"systems_per_leaf": n / leaves as f64,
			"build_seconds": started.elapsed().as_secs_f64()})
	);
	Ok(())
}
