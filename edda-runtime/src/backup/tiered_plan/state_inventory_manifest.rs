//! Strict descriptive section. No SQL, file, snapshot or allocation authority.
use super::*;
use serde::{Deserialize, Serialize};
const DURABLE: usize = DURABLE_WIRE as usize;
const DURABLE_WIRE: u32 = 26;
const METADATA_BYTES: usize = 65_536;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableReport {
	table: String,
	rows: u64,
	framed_bytes: u64,
	sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sequence {
	name: String,
	owned_by: String,
	last_value: i64,
	is_called: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateSection {
	state_inventory_version: u32,
	registry_sha256: String,
	tables: [TableReport; DURABLE],
	sequence: Sequence,
	aggregate_sha256: String,
}
#[derive(Clone, Copy)]
struct Limits {
	table_rows: u64,
	table_framed_bytes: u64,
	total_rows: u64,
	total_framed_bytes: u64,
}
impl Limits {
	fn valid(self) -> bool {
		self.table_rows > 0
			&& self.table_rows <= self.total_rows
			&& i64::try_from(self.total_rows).is_ok()
			&& self.table_framed_bytes > 0
			&& self.table_framed_bytes <= self.total_framed_bytes
			&& self.total_framed_bytes <= 236_990_713_146
	}
}
type Failure = &'static str;
fn digest(text: &str) -> Result<[u8; 32], Failure> {
	if text.len() != 64 {
		return Err("invalid state digest");
	}
	let digit = |b: u8| match b {
		b'0'..=b'9' => Ok(b - b'0'),
		b'a'..=b'f' => Ok(b - b'a' + 10),
		_ => Err("invalid state digest"),
	};
	let mut bytes = [0; 32];
	for (v, pair) in bytes.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
		*v = (digit(pair[0])? << 4) | digit(pair[1])?;
	}
	Ok(bytes)
}
fn hex(bytes: [u8; 32]) -> String {
	format!("{:x}", sha2::digest::Output::<sha2::Sha256>::from(bytes))
}
fn minimum(table: &Table) -> Option<u64> {
	table.columns.iter().copied().try_fold(5u64, |n, c| {
		let cell = if c.nullable {
			Cell::Null
		} else {
			match c.kind {
				Kind::Bool => Cell::Bool(false),
				Kind::I16 => Cell::I16(0),
				Kind::I32 => Cell::I32(0),
				Kind::I64 => Cell::I64(0),
				Kind::F64 => Cell::F64(0.0),
				Kind::Text | Kind::World | Kind::GameId | Kind::Instant => Cell::Text(""),
				Kind::Bytes => Cell::Bytes(&[]),
				Kind::JsonbText => Cell::JsonbText("0"),
				Kind::TimestampMicros => Cell::TimestampMicros(0),
				Kind::Cube3Bounds => Cell::Cube3Bounds {
					lower: [0.0; 3],
					upper: [0.0; 3],
				},
			}
		};
		n.checked_add(9)?.checked_add(payload_len(c, cell)?)
	})
}
impl StateSection {
	fn decode(raw: &[u8], limits: Limits) -> Result<Self, Failure> {
		if raw.len() > METADATA_BYTES {
			return Err("state metadata byte limit");
		}
		if !limits.valid() {
			return Err("invalid state logical limits");
		}
		let section: Self = serde_json::from_slice(raw).map_err(|_| "invalid state section")?;
		section.validate(limits)?;
		Ok(section)
	}
	fn validate(&self, limits: Limits) -> Result<(), Failure> {
		if !limits.valid() {
			return Err("invalid state logical limits");
		}
		if self.state_inventory_version != 1 || digest(&self.registry_sha256)? != registry_hash() {
			return Err("state version or registry mismatch");
		}
		let mut rows = 0u64;
		let mut bytes = 0u64;
		for (r, t) in self.tables.iter().zip(
			TABLES
				.iter()
				.filter(|t| t.persistence == Persistence::Durable),
		) {
			if r.table != t.name {
				return Err("state table order mismatch");
			}
			let hash = digest(&r.sha256)?;
			if r.rows > limits.table_rows || r.framed_bytes > limits.table_framed_bytes {
				return Err("state table logical limit");
			}
			let floor = minimum(t)
				.ok_or("state frame size overflow")?
				.checked_mul(r.rows)
				.ok_or("state frame size overflow")?;
			if r.framed_bytes < floor {
				return Err("infeasible state framed bytes");
			}
			if r.rows == 0
				&& (r.framed_bytes != 0 || hash != report(table_hasher(t), t, 0, 0).sha256)
			{
				return Err("invalid empty state report");
			}
			rows = rows.checked_add(r.rows).ok_or("state row sum overflow")?;
			bytes = bytes
				.checked_add(r.framed_bytes)
				.ok_or("state byte sum overflow")?;
		}
		if rows > limits.total_rows || bytes > limits.total_framed_bytes {
			return Err("state aggregate logical limit");
		}
		if self.sequence.name != SEQUENCE
			|| self.sequence.owned_by != SEQUENCE_OWNER
			|| !(SequenceState {
				last_value: self.sequence.last_value,
				is_called: self.sequence.is_called,
			})
			.validate()
		{
			return Err("invalid state sequence");
		}
		if digest(&self.aggregate_sha256)? != self.aggregate()? {
			return Err("state aggregate mismatch");
		}
		Ok(())
	}
	fn aggregate(&self) -> Result<[u8; 32], Failure> {
		let mut hash = Sha256::new();
		sized(&mut hash, b"edda-tiered-backup-state-v1");
		hash.update(registry_hash());
		hash.update(DURABLE_WIRE.to_be_bytes());
		for r in &self.tables {
			sized(&mut hash, r.table.as_bytes());
			hash.update(r.rows.to_be_bytes());
			hash.update(r.framed_bytes.to_be_bytes());
			hash.update(digest(&r.sha256)?);
		}
		sized(&mut hash, self.sequence.name.as_bytes());
		sized(&mut hash, self.sequence.owned_by.as_bytes());
		hash.update(self.sequence.last_value.to_be_bytes());
		hash.update([u8::from(self.sequence.is_called)]);
		Ok(hash.finalize().into())
	}
}

#[cfg(test)]
mod tests {
	use super::super::state_ordered_rows::{Framer, sample};
	use super::*;
	fn limits() -> Limits {
		Limits {
			table_rows: 64,
			table_framed_bytes: 2 * 1024 * 1024,
			total_rows: 64,
			total_framed_bytes: 2 * 1024 * 1024,
		}
	}
	fn section(nonempty: bool) -> StateSection {
		let tables: Vec<_> = TABLES
			.iter()
			.filter(|t| t.persistence == Persistence::Durable)
			.map(|t| {
				let mut f = Framer::new(
					t,
					Bounds {
						rows: 64,
						row_bytes: 32768,
						total_bytes: 2 * 1024 * 1024,
						key_bytes: 1024,
					},
				)
				.unwrap();
				if nonempty {
					f.push(&sample(t)).unwrap();
				}
				let r = f.finish().unwrap();
				TableReport {
					table: r.table.into(),
					rows: r.rows,
					framed_bytes: r.framed_bytes,
					sha256: hex(r.sha256),
				}
			})
			.collect();
		let mut s = StateSection {
			state_inventory_version: 1,
			registry_sha256: hex(registry_hash()),
			tables: tables.try_into().unwrap(),
			sequence: Sequence {
				name: SEQUENCE.into(),
				owned_by: SEQUENCE_OWNER.into(),
				last_value: 2_147_483_647,
				is_called: false,
			},
			aggregate_sha256: String::new(),
		};
		s.aggregate_sha256 = hex(s.aggregate().unwrap());
		s
	}
	fn bytes(s: &StateSection) -> Vec<u8> {
		let b = serde_json::to_vec(s).unwrap();
		assert!(b.len() <= 2 * 1024 * 1024);
		b
	}
	fn seal(s: &mut StateSection) {
		s.aggregate_sha256 = hex(s.aggregate().unwrap());
	}
	#[test]
	fn state_section_round_trips_all_reports_and_independent_aggregate() {
		for nonempty in [false, true] {
			let s = section(nonempty);
			assert_eq!(StateSection::decode(&bytes(&s), limits()).unwrap(), s);
			// Independent wire reconstruction; shared sized/aggregate helpers are not used.
			let mut wire = Vec::new();
			let sized = |b: &mut Vec<u8>, v: &[u8]| {
				b.extend_from_slice(&u32::try_from(v.len()).unwrap().to_be_bytes());
				b.extend_from_slice(v);
			};
			sized(&mut wire, b"edda-tiered-backup-state-v1");
			wire.extend_from_slice(&registry_hash());
			wire.extend_from_slice(&26u32.to_be_bytes());
			for r in &s.tables {
				sized(&mut wire, r.table.as_bytes());
				wire.extend_from_slice(&r.rows.to_be_bytes());
				wire.extend_from_slice(&r.framed_bytes.to_be_bytes());
				let h: Vec<u8> = (0..32)
					.map(|i| u8::from_str_radix(&r.sha256[i * 2..i * 2 + 2], 16).unwrap())
					.collect();
				wire.extend_from_slice(&h);
			}
			sized(&mut wire, SEQUENCE.as_bytes());
			sized(&mut wire, SEQUENCE_OWNER.as_bytes());
			wire.extend_from_slice(&s.sequence.last_value.to_be_bytes());
			wire.push(u8::from(s.sequence.is_called));
			assert!(wire.len() < 8192);
			assert_eq!(s.aggregate_sha256, hex(Sha256::digest(wire).into()));
		}
	}
	#[test]
	fn state_section_strict_metadata_and_exact_table_count() {
		let s = section(false);
		let raw = String::from_utf8(bytes(&s)).unwrap();
		let mut padded = raw.as_bytes().to_vec();
		padded.resize(METADATA_BYTES, b' ');
		assert!(StateSection::decode(&padded, limits()).is_ok());
		padded.push(b' ');
		assert_eq!(
			StateSection::decode(&padded, limits()),
			Err("state metadata byte limit")
		);
		for bad in [
			raw.replacen('{', "{\"unknown\":1,", 1),
			raw.replacen('{', "{\"state_inventory_version\":1,", 1),
			raw.replace("\"rows\":", "\"rows\":0,\"rows\":"),
			raw.replace("\"owned_by\":", "\"owned_by\":\"duplicate\",\"owned_by\":"),
			format!("{raw} []"),
		] {
			assert!(StateSection::decode(bad.as_bytes(), limits()).is_err());
		}
		let base = serde_json::to_value(&s).unwrap();
		for mutation in 0..8 {
			let mut v = base.clone();
			match mutation {
				0 => {
					v["tables"].as_array_mut().unwrap().pop();
				}
				1 => {
					let first = v["tables"][0].clone();
					v["tables"].as_array_mut().unwrap().push(first);
				}
				2 => {
					v.as_object_mut().unwrap().remove("sequence");
				}
				3 => {
					v["sequence"]["is_called"] = serde_json::Value::Null;
				}
				4 => {
					v["tables"][0]["unknown"] = serde_json::json!(true);
				}
				5 => {
					v["tables"][0].as_object_mut().unwrap().remove("sha256");
				}
				6 => {
					v["sequence"]["unknown"] = serde_json::json!(true);
				}
				_ => {
					v["tables"][0]["rows"] = serde_json::json!(-1);
				}
			}
			assert!(StateSection::decode(&serde_json::to_vec(&v).unwrap(), limits()).is_err());
		}
	}
	#[test]
	fn state_section_rejects_identity_hash_sequence_and_empty_substitution() {
		let s = section(false);
		for i in 0..15 {
			let mut bad = s.clone();
			match i {
				0 => bad.state_inventory_version = 2,
				1 => bad.registry_sha256 = "ab".repeat(32),
				2 => bad.registry_sha256 = "AB".repeat(32),
				3 => bad.tables.swap(0, 1),
				4 => bad.tables[0].table = "edda_galaxy_v1.import_seen".into(),
				5 => bad.tables[0].sha256 = "00".repeat(32),
				6 => bad.tables[0].framed_bytes = 1,
				7 => bad.tables[0].rows = 1,
				8 => bad.sequence.name = "other".into(),
				9 => bad.sequence.owned_by = "other".into(),
				10 => bad.sequence.last_value = 0,
				11 => bad.sequence.last_value = i64::from(i32::MAX) + 1,
				12 => bad.sequence.is_called = true,
				13 => bad.aggregate_sha256 = "00".repeat(32),
				_ => bad.tables[0].sha256.truncate(63),
			}
			assert!(
				StateSection::decode(&bytes(&bad), limits()).is_err(),
				"case {i}"
			);
		}
		let mut ahead = s.clone();
		ahead.sequence.last_value = 99;
		seal(&mut ahead);
		assert!(StateSection::decode(&bytes(&ahead), limits()).is_ok());
		assert_ne!(ahead.aggregate_sha256, s.aggregate_sha256);
		ahead.sequence.is_called = true;
		seal(&mut ahead);
		assert!(StateSection::decode(&bytes(&ahead), limits()).is_ok());
		assert_ne!(ahead.aggregate_sha256, s.aggregate_sha256);
	}
	#[test]
	fn state_section_logical_limits_minimums_and_overflow_refuse() {
		let s = section(true);
		let raw = bytes(&s);
		let rows = s.tables.iter().map(|r| r.rows).sum();
		let total = s.tables.iter().map(|r| r.framed_bytes).sum();
		let max = s.tables.iter().map(|r| r.framed_bytes).max().unwrap();
		let exact = Limits {
			table_rows: 1,
			total_rows: rows,
			table_framed_bytes: max,
			total_framed_bytes: total,
		};
		assert!(StateSection::decode(&raw, exact).is_ok());
		for b in [
			Limits {
				table_rows: 0,
				..exact
			},
			Limits {
				table_framed_bytes: 0,
				..exact
			},
			Limits {
				total_rows: rows - 1,
				..exact
			},
			Limits {
				total_framed_bytes: total - 1,
				..exact
			},
			Limits {
				table_framed_bytes: max - 1,
				..exact
			},
			Limits {
				total_framed_bytes: 236_990_713_147,
				..exact
			},
			Limits {
				total_rows: u64::MAX,
				..exact
			},
		] {
			assert!(StateSection::decode(&raw, b).is_err());
		}
		let mut min = section(true);
		min.tables[0].framed_bytes = minimum(&TABLES[0]).unwrap() - 1;
		seal(&mut min);
		assert_eq!(
			StateSection::decode(&bytes(&min), limits()),
			Err("infeasible state framed bytes")
		);
		let mut overflow = section(true);
		overflow.tables[0].rows = i64::MAX as u64;
		seal(&mut overflow);
		let huge = Limits {
			table_rows: i64::MAX as u64,
			total_rows: i64::MAX as u64,
			table_framed_bytes: 236_990_713_146,
			total_framed_bytes: 236_990_713_146,
		};
		assert_eq!(
			StateSection::decode(&bytes(&overflow), huge),
			Err("state frame size overflow")
		);
		let mut payload = section(true);
		payload.tables[0].framed_bytes = u64::MAX;
		seal(&mut payload);
		assert!(StateSection::decode(&bytes(&payload), limits()).is_err());
	}
}
