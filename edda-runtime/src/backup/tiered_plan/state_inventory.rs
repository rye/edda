//! Closed test-only storage inventory. No SQL capture or completeness authority.
use sha2::{Digest, Sha256};

const CODEC: &str = "edda-tiered-state-frame-v1";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
	Bool = 1,
	I16 = 2,
	I32 = 3,
	I64 = 4,
	F64 = 5,
	Text = 6,
	Bytes = 7,
	JsonbText = 8,
	TimestampMicros = 9,
	Cube3Bounds = 10,
	World = 11,
	GameId = 12,
	Instant = 13,
}
impl Kind {
	fn sql_type(self) -> &'static str {
		match self {
			Self::Bool => "pg_catalog.bool",
			Self::I16 => "pg_catalog.int2",
			Self::I32 => "pg_catalog.int4",
			Self::I64 => "pg_catalog.int8",
			Self::F64 => "pg_catalog.float8",
			Self::Text => "pg_catalog.text",
			Self::Bytes => "pg_catalog.bytea",
			Self::JsonbText => "pg_catalog.jsonb",
			Self::TimestampMicros => "pg_catalog.timestamptz",
			Self::Cube3Bounds => "public.cube",
			Self::World => "edda_galaxy_v1.world",
			Self::GameId => "edda_galaxy_v1.game_id",
			Self::Instant => "edda_market.instant",
		}
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Persistence {
	Durable,
	Rebuildable,
}
#[derive(Clone, Copy)]
struct Column {
	name: &'static str,
	kind: Kind,
	nullable: bool,
}
struct Table {
	name: &'static str,
	persistence: Persistence,
	columns: &'static [Column],
	key: &'static [&'static str],
}
impl Table {
	/// The relation to read. `name` identifies a table in the row frames and in
	/// the registry digest, so it keeps the name a table was registered with.
	fn relation(&self) -> &'static str {
		match self.name {
			"edda_galaxy.baseline_chunk" => "edda_galaxy.system_record_chunk",
			"edda_galaxy.baseline_system" => "edda_galaxy.system_record_location",
			name => name,
		}
	}
}
macro_rules! nullable {
	(!) => {
		false
	};
	(?) => {
		true
	};
}
macro_rules! table {
	($name:literal,$p:ident,[$($key:ident),+],[$($col:ident:$kind:ident $null:tt),+ $(,)?]) => {
		Table { name:$name, persistence:Persistence::$p, key:&[$(stringify!($key)),+],
			columns:&[$(Column { name:stringify!($col),kind:Kind::$kind,nullable:nullable!($null) }),+] }
	};
}
const TABLES: &[Table] = &[
	table!("edda_galaxy.migration",Durable,[version],[version:I32!,checksum:Text!,shape:JsonbText!]),
	table!("edda_galaxy.evidence",Durable,[hash],[hash:Text!,observed_at:TimestampMicros!,source:Text!,refs:I64!,received_at:TimestampMicros!]),
	table!("edda_galaxy.entity",Durable,[world,kind,key],[world:Text!,kind:Text!,key:Text!,data:JsonbText!,provenance:JsonbText!]),
	table!("edda_galaxy.baseline_chunk",Durable,[hash],[hash:Text!,payload:Bytes!,raw_bytes:I32!,raw_system_bytes:I32!,entries:I32!,refs:I32!]),
	table!("edda_galaxy.baseline_system",Durable,[address],[address:Text!,chunk:Text!,ordinal:I32!]),
	table!("edda_galaxy_v1.migration",Durable,[version],[version:I32!,checksum:Text!,shape:JsonbText!]),
	table!("edda_galaxy_v1.import_run",Durable,[binding_hash],[binding_hash:Bytes!,binding:JsonbText!,progress:JsonbText!,last_ordinal:I64!,parser_eof:Bool!,decompressor_eof:Bool!,complete:Bool!]),
	table!("edda_galaxy_v1.import_deferred",Durable,[binding_hash,ordinal],[binding_hash:Bytes!,ordinal:I64!,address:GameId?,raw_record_sha256:Bytes!,index_reason:Text?,detail_reason:Text?]),
	table!("edda_galaxy_v1.system_index",Durable,[world,address],[world:World!,address:GameId!,name:Text!,x:F64!,y:F64!,z:F64!]),
	table!("edda_galaxy_v1.source_descriptor",Durable,[id],[id:I32!,descriptor_hash:Bytes!,source:Text!,source_schema:Text!,transformation:Text!,artifact_sha256:Bytes?,record_digest_scope:Text!]),
	table!("edda_galaxy_v1.directory_evidence",Durable,[world,address],[world:World!,address:GameId!,base_source:I32!,base_record_sha256:Bytes!,base_observed_seconds:I64?,base_observed_nanos:I32?,base_original_timestamp:Text?,exceptions:JsonbText!,source_coordinates:JsonbText?]),
	table!("edda_galaxy_v1.conversion_progress",Durable,[world,address],[world:World!,address:GameId!,legacy_chunk:Text!,legacy_ordinal:I32!,conversion_binding:Bytes?]),
	table!("edda_galaxy_v1.system_metadata",Durable,[world,address],[world:World!,address:GameId!,primary_star_class:JsonbText?,primary_star_class_ambiguous:Bool!,population:JsonbText?,allegiance:JsonbText?,government:JsonbText?,extensions:JsonbText!]),
	table!("edda_galaxy_v1.chunk",Durable,[world,cell],[world:World!,cell:Bytes!,address:Text!,depth:I16!,bounds:Cube3Bounds!,state:Text!,members:I32!,payload:JsonbText?,canonical_bytes:I32!]),
	table!("edda_galaxy_v1.membership",Durable,[world,address],[world:World!,address:GameId!,cell:Bytes!]),
	table!("edda_galaxy_v1.system_detail",Durable,[world,address],[world:World!,address:GameId!,body_count:I32!,station_count:I32!]),
	table!("edda_galaxy_v1.body_detail",Durable,[world,system_address,identity_kind,identity_id],[world:World!,system_address:GameId!,identity_kind:Text!,identity_id:GameId!,identity_support:JsonbText!,body_address:GameId?,name:JsonbText?,body_type:JsonbText?,sub_type:JsonbText?,main_star:JsonbText?,spectral_class:JsonbText?,landable:JsonbText?,temperature_k:JsonbText?,materials_percent:JsonbText?,parents:JsonbText?,extensions:JsonbText!]),
	table!("edda_galaxy_v1.station_detail",Durable,[world,system_address,market_id],[world:World!,system_address:GameId!,market_id:GameId!,identity_support:JsonbText!,parent_kind:Text?,parent_id:GameId?,parent_stamp:JsonbText?,name:JsonbText?,station_type:JsonbText?,carrier_docking_access:JsonbText?,services:JsonbText?,extensions:JsonbText!]),
	table!("edda_market.control",Durable,[singleton],[singleton:Bool!,budget_bytes:I64!,clock_high_water:Instant!,head_count:I64!]),
	table!("edda_market.identity",Durable,[world,market_id],[world:World!,market_id:GameId!]),
	table!("edda_market.observation",Durable,[world,market_id,kind,observed_at,digest],[world:World!,market_id:GameId!,kind:Text!,observed_at:Instant!,digest:Bytes!,system_address:GameId!,payload:JsonbText!,canonical_bytes:I32!,support:JsonbText!]),
	table!("edda_market.head",Durable,[world,market_id,kind],[world:World!,market_id:GameId!,kind:Text!,observed_at:Instant!,digest:Bytes!,payload_time:Instant?,payload_digest:Bytes?,gap_first:Instant?,gap_last:Instant?]),
	table!("edda_market.position",Durable,[world,market_id],[world:World!,market_id:GameId!,system_address:GameId!,observed_at:Instant?,digest:Bytes!,support:JsonbText!]),
	table!("edda_market.access",Durable,[world,market_id],[world:World!,market_id:GameId!,last_access:Instant!]),
	table!("edda_market.station_context",Durable,[world,market_id],[world:World!,market_id:GameId!,name:JsonbText?,station_type:JsonbText?,carrier_docking_access:JsonbText?]),
	table!("edda_market.receipt",Durable,[source_digest,world,market_id,kind,observed_at,observation_digest],[source_digest:Bytes!,world:World!,market_id:GameId!,kind:Text!,observed_at:Instant!,observation_digest:Bytes!,captured_at:Instant?,received_at:Instant?]),
	table!("edda_galaxy_v1.import_seen",Rebuildable,[address_bits],[address_bits:I64!,first_ordinal:I64!,first_selected_ordinal:I64?,index_committed:Bool!,details_committed:Bool!]),
	table!("edda_galaxy_v1.import_seen_lease",Rebuildable,[singleton],[singleton:Bool!,binding_hash:Bytes!,world:World!]),
];
const SEQUENCE: &str = "edda_galaxy_v1.source_descriptor_id_seq";
const SEQUENCE_OWNER: &str = "edda_galaxy_v1.source_descriptor.id";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SequenceState {
	last_value: i64,
	is_called: bool,
}
impl SequenceState {
	fn validate(self) -> bool {
		(1..=i64::from(i32::MAX)).contains(&self.last_value)
	}
}
#[derive(Clone, Copy)]
enum Cell<'a> {
	Null,
	Bool(bool),
	I16(i16),
	I32(i32),
	I64(i64),
	F64(f64),
	Text(&'a str),
	Bytes(&'a [u8]),
	JsonbText(&'a str),
	TimestampMicros(i64),
	Cube3Bounds { lower: [f64; 3], upper: [f64; 3] },
}
/// Checks representability only, not source truth, SQL constraints or authority.
fn payload_len(column: Column, cell: Cell<'_>) -> Option<u64> {
	match (column.kind, cell) {
		(_, Cell::Null) => column.nullable.then_some(0),
		(Kind::Bool, Cell::Bool(_)) => Some(1),
		(Kind::I16, Cell::I16(_)) => Some(2),
		(Kind::I32, Cell::I32(_)) => Some(4),
		(Kind::I64, Cell::I64(_)) => Some(8),
		(Kind::F64, Cell::F64(n)) if n.is_finite() => Some(8),
		(Kind::Text | Kind::World | Kind::GameId | Kind::Instant, Cell::Text(s))
			if !s.contains('\0') =>
		{
			Some(s.len() as u64)
		}
		(Kind::Bytes, Cell::Bytes(b)) => Some(b.len() as u64),
		(Kind::JsonbText, Cell::JsonbText(s)) if !s.is_empty() && !s.contains('\0') => {
			Some(s.len() as u64)
		}
		(Kind::TimestampMicros, Cell::TimestampMicros(n)) if n != i64::MIN && n != i64::MAX => {
			Some(8)
		}
		(Kind::Cube3Bounds, Cell::Cube3Bounds { lower, upper })
			if lower
				.iter()
				.zip(upper)
				.all(|(a, b)| a.is_finite() && b.is_finite() && *a <= b) =>
		{
			Some(49)
		}
		_ => None,
	}
}
#[derive(Clone, Copy)]
struct Bounds {
	rows: u64,
	row_bytes: u64,
	total_bytes: u64,
	key_bytes: usize,
}
impl Bounds {
	fn valid(self) -> bool {
		self.rows > 0
			&& i64::try_from(self.rows).is_ok()
			&& self.row_bytes > 0
			&& self.row_bytes <= self.total_bytes
			&& self.total_bytes <= 236_990_713_146
			&& self.key_bytes > 0
			&& self.key_bytes <= 65_536
			&& self.key_bytes as u64 <= self.row_bytes
	}
}
#[derive(Debug, PartialEq, Eq)]
struct RowReport {
	table: &'static str,
	rows: u64,
	framed_bytes: u64,
	sha256: [u8; 32],
}
fn sized(hash: &mut Sha256, bytes: &[u8]) {
	hash.update(
		u32::try_from(bytes.len())
			.expect("compiled metadata length")
			.to_be_bytes(),
	);
	hash.update(bytes);
}
#[expect(
	clippy::cast_possible_truncation,
	reason = "only compiled registry tables supply these column and key counts"
)]
fn table_header(hash: &mut Sha256, table: &Table) {
	sized(hash, table.name.as_bytes());
	hash.update([u8::from(table.persistence == Persistence::Durable)]);
	hash.update((table.columns.len() as u32).to_be_bytes());
	for c in table.columns {
		sized(hash, c.name.as_bytes());
		hash.update([c.kind as u8, u8::from(c.nullable)]);
		sized(hash, c.kind.sql_type().as_bytes());
	}
	hash.update((table.key.len() as u32).to_be_bytes());
	for key in table.key {
		sized(hash, key.as_bytes());
	}
}
#[expect(
	clippy::cast_possible_truncation,
	reason = "TABLES is the finite compiled registry"
)]
fn registry_hash() -> [u8; 32] {
	let mut hash = Sha256::new();
	sized(&mut hash, b"edda-tiered-backup-registry-v1");
	sized(&mut hash, CODEC.as_bytes());
	hash.update((TABLES.len() as u32).to_be_bytes());
	for table in TABLES {
		table_header(&mut hash, table);
	}
	sized(&mut hash, SEQUENCE.as_bytes());
	sized(&mut hash, SEQUENCE_OWNER.as_bytes());
	hash.finalize().into()
}
fn table_hasher(table: &Table) -> Sha256 {
	let mut hash = Sha256::new();
	sized(&mut hash, CODEC.as_bytes());
	hash.update(registry_hash());
	table_header(&mut hash, table);
	hash
}
fn report(mut hash: Sha256, table: &'static Table, rows: u64, framed_bytes: u64) -> RowReport {
	hash.update(b"F");
	hash.update(rows.to_be_bytes());
	hash.update(framed_bytes.to_be_bytes());
	RowReport {
		table: table.name,
		rows,
		framed_bytes,
		sha256: hash.finalize().into(),
	}
}
fn encoded_len(cell: Cell<'_>) -> u64 {
	match cell {
		Cell::Null => 0,
		Cell::Bool(_) => 1,
		Cell::I16(_) => 2,
		Cell::I32(_) => 4,
		Cell::I64(_) | Cell::F64(_) | Cell::TimestampMicros(_) => 8,
		Cell::Text(s) | Cell::JsonbText(s) => s.len() as u64,
		Cell::Bytes(b) => b.len() as u64,
		Cell::Cube3Bounds { .. } => 49,
	}
}
fn payload(hash: &mut Sha256, cell: Cell<'_>) {
	match cell {
		Cell::Null => {}
		Cell::Bool(v) => hash.update([u8::from(v)]),
		Cell::I16(v) => hash.update(v.to_be_bytes()),
		Cell::I32(v) => hash.update(v.to_be_bytes()),
		Cell::I64(v) | Cell::TimestampMicros(v) => hash.update(v.to_be_bytes()),
		Cell::F64(v) => hash.update(v.to_bits().to_be_bytes()),
		Cell::Text(s) | Cell::JsonbText(s) => hash.update(s.as_bytes()),
		Cell::Bytes(b) => hash.update(b),
		Cell::Cube3Bounds { lower, upper } => {
			hash.update([3]);
			for v in lower.into_iter().chain(upper) {
				hash.update(v.to_bits().to_be_bytes());
			}
		}
	}
}
/// One already-extracted row. All checks precede the first hash mutation.
/// This never proves that cells came from SQL or that enumeration is complete.
fn frame(hash: &mut Sha256, table: &Table, cells: &[Cell<'_>], max_row_bytes: u64) -> Option<u64> {
	if cells.len() != table.columns.len() {
		return None;
	}
	let bytes = table
		.columns
		.iter()
		.copied()
		.zip(cells.iter().copied())
		.try_fold(5u64, |n, (c, v)| {
			n.checked_add(9)?.checked_add(payload_len(c, v)?)
		})?;
	if bytes > max_row_bytes {
		return None;
	}
	let cell_count = u32::try_from(cells.len()).ok()?;
	hash.update(b"R");
	hash.update(cell_count.to_be_bytes());
	for cell in cells.iter().copied() {
		hash.update([u8::from(!matches!(cell, Cell::Null))]);
		hash.update(encoded_len(cell).to_be_bytes());
		payload(hash, cell);
	}
	Some(bytes)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn closed_registry_keeps_all_columns_nonnull_keys_and_only_two_scratch_relations() {
		assert_eq!(TABLES.len(), 28);
		assert_eq!(
			TABLES
				.iter()
				.filter(|t| t.persistence == Persistence::Durable)
				.count(),
			26
		);
		assert_eq!(
			TABLES
				.iter()
				.filter(|t| t.persistence == Persistence::Rebuildable)
				.map(|t| t.name)
				.collect::<Vec<_>>(),
			vec![
				"edda_galaxy_v1.import_seen",
				"edda_galaxy_v1.import_seen_lease"
			]
		);
		let mut names = std::collections::BTreeSet::new();
		for table in TABLES {
			assert!(names.insert(table.name));
			assert!(!table.columns.is_empty());
			let mut columns = std::collections::BTreeSet::new();
			for c in table.columns {
				assert!(columns.insert(c.name));
				assert!(c.kind.sql_type().contains('.'));
			}
			for key in table.key {
				let c = table.columns.iter().find(|c| c.name == *key).unwrap();
				assert!(!c.nullable);
				assert!(matches!(
					c.kind,
					Kind::Bool
						| Kind::I16
						| Kind::I32
						| Kind::I64
						| Kind::Text
						| Kind::World
						| Kind::GameId
						| Kind::Instant
						| Kind::Bytes
				));
			}
		}
		assert_eq!(
			TABLES
				.iter()
				.find(|t| t.name == "edda_galaxy_v1.body_detail")
				.unwrap()
				.columns
				.len(),
			16
		);
		assert_eq!(
			TABLES
				.iter()
				.find(|t| t.name == "edda_galaxy_v1.conversion_progress")
				.unwrap()
				.columns
				.last()
				.unwrap()
				.name,
			"conversion_binding"
		);
	}
	#[test]
	fn representation_and_transfer_bounds_do_not_invent_semantics_or_reservations() {
		let cases = [
			(Kind::Bool, Cell::Bool(true), 1),
			(Kind::I16, Cell::I16(-2), 2),
			(Kind::I32, Cell::I32(-3), 4),
			(Kind::I64, Cell::I64(-4), 8),
			(Kind::F64, Cell::F64(-0.0), 8),
			(Kind::Text, Cell::Text("Δ"), 2),
			(Kind::World, Cell::Text("legacy"), 6),
			(Kind::GameId, Cell::Text("18446744073709551615"), 20),
			(Kind::Instant, Cell::Text("stored-clock"), 12),
			(Kind::Bytes, Cell::Bytes(&[0, 255]), 2),
			(Kind::JsonbText, Cell::JsonbText("1.2300"), 6),
			(Kind::TimestampMicros, Cell::TimestampMicros(-1), 8),
			(
				Kind::Cube3Bounds,
				Cell::Cube3Bounds {
					lower: [-0.0, -1.0, -2.0],
					upper: [1.0, 2.0, 3.0],
				},
				49,
			),
		];
		for (kind, cell, expected) in cases {
			let c = Column {
				name: "v",
				kind,
				nullable: false,
			};
			assert_eq!(payload_len(c, cell), Some(expected));
			assert_eq!(encoded_len(cell), expected);
		}
		let required = Column {
			name: "v",
			kind: Kind::JsonbText,
			nullable: false,
		};
		assert_eq!(payload_len(required, Cell::Null), None);
		assert_eq!(
			payload_len(
				Column {
					nullable: true,
					..required
				},
				Cell::Null
			),
			Some(0)
		);
		assert_eq!(payload_len(required, Cell::JsonbText("null")), Some(4));
		for n in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
			assert_eq!(
				payload_len(
					Column {
						kind: Kind::F64,
						..required
					},
					Cell::F64(n)
				),
				None
			);
		}
		for n in [i64::MIN, i64::MAX] {
			assert_eq!(
				payload_len(
					Column {
						kind: Kind::TimestampMicros,
						..required
					},
					Cell::TimestampMicros(n)
				),
				None
			);
		}
		let b = Bounds {
			rows: 64,
			row_bytes: 2 * 1024 * 1024,
			total_bytes: 4 * 1024 * 1024,
			key_bytes: 4096,
		};
		assert!(b.valid());
		assert!(!Bounds { rows: 0, ..b }.valid());
		assert!(
			!Bounds {
				key_bytes: 65537,
				..b
			}
			.valid()
		);
		assert!(
			!Bounds {
				total_bytes: 236_990_713_147,
				..b
			}
			.valid()
		);
	}
	#[test]
	fn explicit_sequence_and_empty_table_digest_are_not_snapshot_or_completeness_proof() {
		assert_eq!(SEQUENCE, "edda_galaxy_v1.source_descriptor_id_seq");
		assert_eq!(SEQUENCE_OWNER, "edda_galaxy_v1.source_descriptor.id");
		assert!(
			SequenceState {
				last_value: 1,
				is_called: false
			}
			.validate()
		);
		assert!(
			SequenceState {
				last_value: i64::from(i32::MAX),
				is_called: true
			}
			.validate()
		);
		assert!(
			!SequenceState {
				last_value: 0,
				is_called: true
			}
			.validate()
		);
		let a = SequenceState {
			last_value: 99,
			is_called: false,
		};
		let b = SequenceState {
			is_called: true,
			..a
		};
		assert_ne!(a, b);
		let table = &TABLES[0];
		let empty = report(table_hasher(table), table, 0, 0);
		assert_eq!(empty.table, table.name);
		assert_eq!(empty.rows, 0);
		assert_eq!(empty.framed_bytes, 0);
		assert_eq!(empty, report(table_hasher(table), table, 0, 0));
		assert_ne!(
			empty.sha256,
			report(table_hasher(&TABLES[1]), &TABLES[1], 0, 0).sha256
		);
	}
	#[test]
	fn row_frames_preserve_signed_zero_precise_json_null_and_utf8() {
		fn digest(table: &'static Table, cells: &[Cell<'_>]) -> [u8; 32] {
			let mut h = table_hasher(table);
			let n = frame(&mut h, table, cells, 4096).unwrap();
			report(h, table, 1, n).sha256
		}
		let table = &TABLES[8];
		let row = [
			Cell::Text("live"),
			Cell::Text("18446744073709551615"),
			Cell::Text("Δ synthetic"),
			Cell::F64(0.0),
			Cell::F64(1.0),
			Cell::F64(2.0),
		];
		let original = digest(table, &row);
		let mut changed = row;
		changed[3] = Cell::F64(-0.0);
		assert_ne!(original, digest(table, &changed));
		changed = row;
		changed[4] = Cell::F64(f64::from_bits(1f64.to_bits() + 1));
		assert_ne!(original, digest(table, &changed));
		let table = &TABLES[12];
		let row = [
			Cell::Text("live"),
			Cell::Text("1"),
			Cell::Null,
			Cell::Bool(false),
			Cell::JsonbText("1.2300"),
			Cell::Null,
			Cell::Null,
			Cell::JsonbText("{\"source-json-v1\": \"1.234567890123456789e+20\"}"),
		];
		let original = digest(table, &row);
		let mut changed = row;
		changed[4] = Cell::JsonbText("1.23");
		assert_ne!(original, digest(table, &changed));
		changed = row;
		changed[2] = Cell::JsonbText("null");
		assert_ne!(original, digest(table, &changed));
		let mut h = table_hasher(table);
		let before = h.clone().finalize();
		assert!(frame(&mut h, table, &row, 1).is_none());
		assert_eq!(before, h.clone().finalize());
		assert!(frame(&mut h, table, &row[..7], 4096).is_none());
		assert_eq!(before, h.finalize());
	}
	#[test]
	fn registry_and_six_frame_vectors_match_independent_source_only_reference() {
		fn hex(bytes: [u8; 32]) -> String {
			format!("{:x}", sha2::digest::Output::<sha2::Sha256>::from(bytes))
		}
		let raw = include_str!("../../../tests/fixtures/tiered-state-frames-v1.json");
		assert!(raw.len() < 8192);
		let fixture: serde_json::Value = serde_json::from_str(raw).unwrap();
		assert_eq!(fixture["registry_sha256"], hex(registry_hash()));
		assert_eq!(fixture["schema_source_only"]["columns"], 171);
		let check = |name: &str, table: &'static Table, cells: Option<&[Cell<'_>]>| {
			let mut h = table_hasher(table);
			let (rows, bytes) = if let Some(cells) = cells {
				(1, frame(&mut h, table, cells, 4096).unwrap())
			} else {
				(0, 0)
			};
			let out = report(h, table, rows, bytes);
			let v = &fixture["vectors"][name];
			assert_eq!(v["table"], out.table);
			assert_eq!(v["rows"], out.rows);
			assert_eq!(v["framed_bytes"], out.framed_bytes);
			assert_eq!(v["sha256"], hex(out.sha256));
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
		let metadata = [
			Cell::Text("live"),
			Cell::Text("1"),
			Cell::Null,
			Cell::Bool(false),
			Cell::JsonbText("1.2300"),
			Cell::Null,
			Cell::Null,
			Cell::JsonbText("{\"source-json-v1\": \"1.234567890123456789e+20\"}"),
		];
		check("one_metadata", &TABLES[12], Some(&metadata));
		let cell: Vec<u8> = (0..20).collect();
		let chunk = [
			Cell::Text("live"),
			Cell::Bytes(&cell),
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
		];
		check("one_chunk", &TABLES[13], Some(&chunk));
		let hash = "a".repeat(64);
		let evidence = [
			Cell::Text(&hash),
			Cell::TimestampMicros(-1),
			Cell::Text("synthetic"),
			Cell::I64(0),
			Cell::TimestampMicros(0),
		];
		check("one_evidence", &TABLES[1], Some(&evidence));
	}
}

#[cfg(test)]
#[path = "state_ordered_rows.rs"]
mod state_ordered_rows;

#[cfg(test)]
#[path = "state_inventory_manifest.rs"]
mod state_inventory_manifest;

#[cfg(test)]
#[path = "state_catalog.rs"]
mod state_catalog;

#[cfg(test)]
#[path = "state_projection.rs"]
mod state_projection;

#[cfg(test)]
#[path = "state_read_budget.rs"]
mod state_read_budget;

#[cfg(test)]
#[path = "state_direct_settings.rs"]
mod state_direct_settings;

#[cfg(test)]
#[path = "state_sql_rows.rs"]
mod state_sql_rows;
