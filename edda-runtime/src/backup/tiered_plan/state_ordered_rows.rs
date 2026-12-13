//! Bounded ordered borrowed rows; a finished prefix is not SQL completeness.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
	Bounds,
	Table,
	Allocation,
	Row,
	Limit,
	Key,
	Order,
	Poisoned,
}

pub(super) struct Framer {
	table: &'static Table,
	bounds: Bounds,
	hash: Sha256,
	rows: u64,
	bytes: u64,
	previous: Vec<u8>,
	pending: Vec<u8>,
	key_len: usize,
	poisoned: bool,
}
impl Framer {
	pub(super) fn new(table: &'static Table, bounds: Bounds) -> Result<Self, Failure> {
		if !bounds.valid() {
			return Err(Failure::Bounds);
		}
		// Canonicalize only an exact compiled descriptor. No caller-defined table,
		// column, key, nullability or kind can extend the registry.
		let table = TABLES
			.iter()
			.find(|t| {
				t.persistence == Persistence::Durable
					&& t.name == table.name
					&& t.persistence == table.persistence
					&& t.key == table.key
					&& t.columns.len() == table.columns.len()
					&& t.columns.iter().zip(table.columns).all(|(a, b)| {
						a.name == b.name && a.kind == b.kind && a.nullable == b.nullable
					})
			})
			.ok_or(Failure::Table)?;
		let reserve = || {
			let mut buffer = Vec::new();
			buffer
				.try_reserve_exact(bounds.key_bytes)
				.map_err(|_| Failure::Allocation)?;
			if buffer.capacity() > bounds.key_bytes {
				return Err(Failure::Allocation);
			}
			buffer.resize(bounds.key_bytes, 0);
			Ok(buffer)
		};
		Ok(Self {
			table,
			bounds,
			hash: table_hasher(table),
			rows: 0,
			bytes: 0,
			previous: reserve()?,
			pending: reserve()?,
			key_len: 0,
			poisoned: false,
		})
	}
	pub(super) fn push(&mut self, cells: &[Cell<'_>]) -> Result<(), Failure> {
		if self.poisoned {
			return Err(Failure::Poisoned);
		}
		let result = self.stage(cells);
		if result.is_err() {
			self.poisoned = true;
		}
		result
	}
	fn stage(&mut self, cells: &[Cell<'_>]) -> Result<(), Failure> {
		let mut next_hash = self.hash.clone();
		let row_bytes =
			frame(&mut next_hash, self.table, cells, self.bounds.row_bytes).ok_or(Failure::Row)?;
		let next_rows = self.rows.checked_add(1).ok_or(Failure::Limit)?;
		let next_bytes = self.bytes.checked_add(row_bytes).ok_or(Failure::Limit)?;
		if next_rows > self.bounds.rows || next_bytes > self.bounds.total_bytes {
			return Err(Failure::Limit);
		}
		let mut used = 0;
		for name in self.table.key {
			let i = self
				.table
				.columns
				.iter()
				.position(|c| c.name == *name)
				.ok_or(Failure::Key)?;
			match cells[i] {
				Cell::Text(s) => variable(&mut self.pending, &mut used, s.as_bytes())?,
				Cell::Bytes(b) => variable(&mut self.pending, &mut used, b)?,
				Cell::Bool(b) => append(&mut self.pending, &mut used, &[u8::from(b)])?,
				Cell::I16(n) => append(
					&mut self.pending,
					&mut used,
					&(n.cast_unsigned() ^ (1 << 15)).to_be_bytes(),
				)?,
				Cell::I32(n) => append(
					&mut self.pending,
					&mut used,
					&(n.cast_unsigned() ^ (1 << 31)).to_be_bytes(),
				)?,
				Cell::I64(n) => append(
					&mut self.pending,
					&mut used,
					&(n.cast_unsigned() ^ (1 << 63)).to_be_bytes(),
				)?,
				_ => return Err(Failure::Key),
			}
		}
		if self.rows != 0 && self.pending[..used] <= self.previous[..self.key_len] {
			return Err(Failure::Order);
		}
		// Publication contains no allocation, validation, arithmetic or hashing.
		self.hash = next_hash;
		self.rows = next_rows;
		self.bytes = next_bytes;
		std::mem::swap(&mut self.previous, &mut self.pending);
		self.key_len = used;
		Ok(())
	}
	pub(super) fn finish(self) -> Result<RowReport, Failure> {
		if self.poisoned {
			return Err(Failure::Poisoned);
		}
		Ok(report(self.hash, self.table, self.rows, self.bytes))
	}
}
fn append(buffer: &mut [u8], used: &mut usize, bytes: &[u8]) -> Result<(), Failure> {
	let end = used.checked_add(bytes.len()).ok_or(Failure::Key)?;
	let target = buffer.get_mut(*used..end).ok_or(Failure::Key)?;
	target.copy_from_slice(bytes);
	*used = end;
	Ok(())
}
fn variable(buffer: &mut [u8], used: &mut usize, bytes: &[u8]) -> Result<(), Failure> {
	for b in bytes {
		if *b == 0 {
			append(buffer, used, &[0, 255])?;
		} else {
			append(buffer, used, &[*b])?;
		}
	}
	append(buffer, used, &[0, 0])
}

// Generated typed cells only. No SQL semantics/source authority is asserted.
pub(super) fn sample(table: &Table) -> Vec<Cell<'static>> {
	table
		.columns
		.iter()
		.map(|c| {
			if c.nullable {
				Cell::Null
			} else {
				match c.kind {
					Kind::Bool => Cell::Bool(true),
					Kind::I16 => Cell::I16(-1),
					Kind::I32 => Cell::I32(1),
					Kind::I64 => Cell::I64(-1),
					Kind::F64 => Cell::F64(-0.0),
					Kind::Text => Cell::Text("Δ"),
					Kind::World => Cell::Text("unknown"),
					Kind::GameId => Cell::Text("18446744073709551615"),
					Kind::Instant => Cell::Text("0001-01-01T00:00:00.000000001Z"),
					Kind::Bytes => Cell::Bytes(&[0, 255]),
					Kind::JsonbText => {
						Cell::JsonbText("{\"source-json-v1\": \"1.234567890123456789e-20\"}")
					}
					Kind::TimestampMicros => Cell::TimestampMicros(-1),
					Kind::Cube3Bounds => Cell::Cube3Bounds {
						lower: [-0.0, -2.0, -3.0],
						upper: [1.0, 2.0, 3.0],
					},
				}
			}
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	fn bounds() -> Bounds {
		Bounds {
			rows: 64,
			row_bytes: 32768,
			total_bytes: 2 * 1024 * 1024,
			key_bytes: 1024,
		}
	}
	fn hex(b: [u8; 32]) -> String {
		format!("{:x}", sha2::digest::Output::<sha2::Sha256>::from(b))
	}
	#[test]
	fn ordered_framer_reconstructs_six_independent_goldens() {
		let fixture: serde_json::Value = serde_json::from_str(include_str!(
			"../../../tests/fixtures/tiered-state-frames-v1.json"
		))
		.unwrap();
		assert_eq!(fixture["registry_sha256"], hex(registry_hash()));
		let check = |name: &str, t: &'static Table, row: Option<&[Cell<'_>]>| {
			let mut f = Framer::new(t, bounds()).unwrap();
			if let Some(r) = row {
				f.push(r).unwrap();
			}
			let r = f.finish().unwrap();
			let g = &fixture["vectors"][name];
			assert_eq!(g["rows"], r.rows);
			assert_eq!(g["framed_bytes"], r.framed_bytes);
			assert_eq!(g["sha256"], hex(r.sha256));
		};
		check("empty_migration", &TABLES[0], None);
		let mut index = [
			Cell::Text("live"),
			Cell::Text("18446744073709551615"),
			Cell::Text("Δ synthetic"),
			Cell::F64(0.0),
			Cell::F64(1.0),
			Cell::F64(2.0),
		];
		check("one_system_index", &TABLES[8], Some(&index));
		index[3] = Cell::F64(-0.0);
		check("negative_zero_system_index", &TABLES[8], Some(&index));
		check(
			"one_metadata",
			&TABLES[12],
			Some(&[
				Cell::Text("live"),
				Cell::Text("1"),
				Cell::Null,
				Cell::Bool(false),
				Cell::JsonbText("1.2300"),
				Cell::Null,
				Cell::Null,
				Cell::JsonbText("{\"source-json-v1\": \"1.234567890123456789e+20\"}"),
			]),
		);
		let bytes: Vec<u8> = (0..20).collect();
		check(
			"one_chunk",
			&TABLES[13],
			Some(&[
				Cell::Text("live"),
				Cell::Bytes(&bytes),
				Cell::Text("synthetic-cell"),
				Cell::I16(0),
				Cell::Cube3Bounds {
					lower: [-0.0, -1.0, -2.0],
					upper: [1.0, 2.0, 3.0],
				},
				Cell::Text("unpacked"),
				Cell::I32(1),
				Cell::Null,
				Cell::I32(0),
			]),
		);
		let digest = "a".repeat(64);
		check(
			"one_evidence",
			&TABLES[1],
			Some(&[
				Cell::Text(&digest),
				Cell::TimestampMicros(-1),
				Cell::Text("synthetic"),
				Cell::I64(0),
				Cell::TimestampMicros(0),
			]),
		);
	}
	#[test]
	fn ordered_framer_keys_follow_c_composite_bytea_and_signed_order() {
		let mut f = Framer::new(&TABLES[0], bounds()).unwrap();
		for i in [i32::MIN, -1, 0, 1, i32::MAX] {
			let mut r = sample(&TABLES[0]);
			r[0] = Cell::I32(i);
			f.push(&r).unwrap();
			if i == i32::MIN {
				assert_eq!(&f.previous[..f.key_len], &[0, 0, 0, 0]);
			}
		}
		assert_eq!(f.finish().unwrap().rows, 5);
		let mut f = Framer::new(&TABLES[7], bounds()).unwrap();
		for b in [&[][..], &[0], &[0, 0], &[0, 255], &[1], &[255]] {
			for n in [i64::MIN, -1, 0, i64::MAX] {
				let mut r = sample(&TABLES[7]);
				r[0] = Cell::Bytes(b);
				r[1] = Cell::I64(n);
				f.push(&r).unwrap();
				if b == [0] && n == i64::MIN {
					assert_eq!(
						&f.previous[..f.key_len],
						&[0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
					);
				}
			}
		}
		assert_eq!(f.finish().unwrap().rows, 24);
		let mut f = Framer::new(&TABLES[8], bounds()).unwrap();
		for world in ["legacy", "live", "unknown"] {
			for address in ["1", "10", "18446744073709551615", "2"] {
				let mut r = sample(&TABLES[8]);
				r[0] = Cell::Text(world);
				r[1] = Cell::Text(address);
				f.push(&r).unwrap();
			}
		}
		assert_eq!(f.finish().unwrap().rows, 12);
		let mut f = Framer::new(&TABLES[2], bounds()).unwrap();
		for (a, b, c) in [
			("a", "a", ""),
			("a", "a", "z"),
			("a", "b", ""),
			("aa", "a", ""),
			("Δ", "a", ""),
		] {
			let mut r = sample(&TABLES[2]);
			r[..3].copy_from_slice(&[Cell::Text(a), Cell::Text(b), Cell::Text(c)]);
			f.push(&r).unwrap();
		}
		assert_eq!(f.finish().unwrap().rows, 5);
		let mut f = Framer::new(&TABLES[18], bounds()).unwrap();
		for b in [false, true] {
			let mut r = sample(&TABLES[18]);
			r[0] = Cell::Bool(b);
			f.push(&r).unwrap();
		}
		assert_eq!(f.finish().unwrap().rows, 2);
	}
	#[test]
	fn ordered_framer_refusals_poison_without_advancing_prefix() {
		let t = &TABLES[8];
		let row = sample(t);
		let mut changed = row.clone();
		changed[0] = Cell::Null;
		let mut bad_type = row.clone();
		bad_type[1] = Cell::I64(1);
		let mut nonfinite = row.clone();
		nonfinite[3] = Cell::F64(f64::NAN);
		let mut nul = row.clone();
		nul[2] = Cell::Text("a\0b");
		for bad in [&changed[..], &bad_type, &nonfinite, &nul, &row[..5], &row] {
			let mut f = Framer::new(t, bounds()).unwrap();
			f.push(&row).unwrap();
			let before = (
				f.hash.clone().finalize(),
				f.rows,
				f.bytes,
				f.previous.clone(),
				f.key_len,
			);
			assert!(f.push(bad).is_err());
			assert_eq!(
				before,
				(
					f.hash.clone().finalize(),
					f.rows,
					f.bytes,
					f.previous.clone(),
					f.key_len
				)
			);
			assert_eq!(f.push(&row), Err(Failure::Poisoned));
			assert_eq!(f.finish(), Err(Failure::Poisoned));
		}
		let mut reversed = row.clone();
		reversed[0] = Cell::Text("a");
		let mut f = Framer::new(t, bounds()).unwrap();
		f.push(&row).unwrap();
		assert_eq!(f.push(&reversed), Err(Failure::Order));
		assert_eq!(f.finish(), Err(Failure::Poisoned));
		for t in [&TABLES[1], &TABLES[13]] {
			let mut r = sample(t);
			let i = if t.name.ends_with("evidence") { 1 } else { 4 };
			r[i] = if i == 1 {
				Cell::TimestampMicros(i64::MAX)
			} else {
				Cell::Cube3Bounds {
					lower: [1.0; 3],
					upper: [0.0; 3],
				}
			};
			let mut f = Framer::new(t, bounds()).unwrap();
			assert_eq!(f.push(&r), Err(Failure::Row));
			assert_eq!(f.finish(), Err(Failure::Poisoned));
		}
	}
	#[test]
	#[expect(
		clippy::too_many_lines,
		reason = "the fixture carries one owned state through the proof and its intermediate assertions"
	)]
	fn ordered_framer_fixed_buffers_and_all_bounds_refuse_whole_rows() {
		static FAKE: Table = Table {
			name: "edda_galaxy.migration",
			persistence: Persistence::Durable,
			columns: &[],
			key: &["version"],
		};
		let b = bounds();
		for invalid in [
			Bounds { rows: 0, ..b },
			Bounds { row_bytes: 0, ..b },
			Bounds {
				total_bytes: 0,
				..b
			},
			Bounds { key_bytes: 0, ..b },
			Bounds {
				rows: u64::MAX,
				..b
			},
			Bounds {
				key_bytes: 65537,
				..b
			},
			Bounds {
				total_bytes: 236_990_713_147,
				..b
			},
			Bounds {
				row_bytes: b.total_bytes + 1,
				..b
			},
			Bounds {
				row_bytes: 10,
				key_bytes: 11,
				..b
			},
		] {
			assert!(matches!(
				Framer::new(&TABLES[0], invalid),
				Err(Failure::Bounds)
			));
		}
		assert!(matches!(Framer::new(&TABLES[26], b), Err(Failure::Table)));
		assert!(matches!(Framer::new(&FAKE, b), Err(Failure::Table)));
		let r = sample(&TABLES[0]);
		let mut h = table_hasher(&TABLES[0]);
		let size = frame(&mut h, &TABLES[0], &r, b.row_bytes).unwrap();
		let exact = Bounds {
			rows: 1,
			row_bytes: size,
			total_bytes: size,
			key_bytes: 4,
		};
		let mut f = Framer::new(&TABLES[0], exact).unwrap();
		f.push(&r).unwrap();
		assert_eq!(f.finish().unwrap().framed_bytes, size);
		for limited in [
			Bounds {
				row_bytes: size - 1,
				..exact
			},
			Bounds {
				key_bytes: 3,
				..exact
			},
		] {
			let mut f = Framer::new(&TABLES[0], limited).unwrap();
			assert!(f.push(&r).is_err());
			assert_eq!(f.rows, 0);
			assert_eq!(f.finish(), Err(Failure::Poisoned));
		}
		for limited in [
			Bounds { rows: 1, ..b },
			Bounds {
				row_bytes: size,
				total_bytes: size,
				..b_with_key(b, 4)
			},
		] {
			let mut f = Framer::new(&TABLES[0], limited).unwrap();
			f.push(&r).unwrap();
			let mut next = r.clone();
			next[0] = Cell::I32(2);
			assert_eq!(f.push(&next), Err(Failure::Limit));
			assert_eq!(f.rows, 1);
			assert_eq!(f.bytes, size);
			assert_eq!(f.finish(), Err(Failure::Poisoned));
		}
		let mut f = Framer::new(&TABLES[0], b).unwrap();
		let capacities = (f.previous.capacity(), f.pending.capacity());
		assert!(capacities.0 <= b.key_bytes && capacities.1 <= b.key_bytes);
		for i in 0..64 {
			let mut r = r.clone();
			r[0] = Cell::I32(i);
			f.push(&r).unwrap();
			assert_eq!(capacities, (f.previous.capacity(), f.pending.capacity()));
		}
		assert_eq!(f.finish().unwrap().rows, 64);
		// Defensive checked-arithmetic controls inject unreachable counters; no
		// claim is made that valid bounded input could reach these states.
		for overflow_rows in [false, true] {
			let mut f = Framer::new(&TABLES[0], b).unwrap();
			if overflow_rows {
				f.rows = u64::MAX;
			} else {
				f.bytes = u64::MAX;
			}
			let before = (f.rows, f.bytes, f.hash.clone().finalize());
			assert_eq!(f.push(&r), Err(Failure::Limit));
			assert_eq!(before, (f.rows, f.bytes, f.hash.clone().finalize()));
			assert_eq!(f.finish(), Err(Failure::Poisoned));
		}
	}
	fn b_with_key(mut b: Bounds, k: usize) -> Bounds {
		b.key_bytes = k;
		b
	}
	#[test]
	fn ordered_framer_all_durable_prefixes_preserve_representation_only() {
		for t in TABLES
			.iter()
			.filter(|t| t.persistence == Persistence::Durable)
		{
			let mut f = Framer::new(t, bounds()).unwrap();
			let row = sample(t);
			f.push(&row).unwrap();
			let prefix = f.finish().unwrap();
			let mut hash = table_hasher(t);
			let bytes = frame(&mut hash, t, &row, bounds().row_bytes).unwrap();
			assert_eq!(prefix, report(hash, t, 1, bytes));
		}
		let row = sample(&TABLES[8]);
		let digest = |r: &[Cell<'_>]| {
			let mut f = Framer::new(&TABLES[8], bounds()).unwrap();
			f.push(r).unwrap();
			f.finish().unwrap().sha256
		};
		let mut changed = row.clone();
		changed[3] = Cell::F64(f64::from_bits(1));
		assert_ne!(digest(&row), digest(&changed));
		let empty = Framer::new(&TABLES[8], bounds()).unwrap().finish().unwrap();
		assert_eq!(empty.rows, 0);
		assert_ne!(empty.sha256, digest(&row));
	}
}
