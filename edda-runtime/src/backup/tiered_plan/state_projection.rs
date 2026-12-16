//! Unused test-only single-row projection. Not capture or physical authority.
use super::*;
use sqlx::postgres::{PgArguments, PgRow, PgTypeInfo, PgValueFormat};
use sqlx::{Arguments, Column as _, Postgres, Row, Transaction, Type, ValueRef};

type Result<T> = std::result::Result<T, &'static str>;
pub(super) const MAX_COLUMNS: usize = 32;
#[derive(Clone, Copy)]
#[expect(
	clippy::struct_field_names,
	reason = "each independent projection bound explicitly names its unit"
)]
pub(super) struct Limits {
	pub field_bytes: u64,
	pub framed_bytes: u64,
	pub key_bytes: usize,
	pub data_row_bytes: u64,
}
impl Limits {
	pub(super) fn valid(self) -> bool {
		self.field_bytes > 0
			&& self.field_bytes <= 65536
			&& self.framed_bytes >= self.field_bytes
			&& self.framed_bytes <= 1_048_576
			&& self.key_bytes > 0
			&& self.key_bytes <= 65536
			&& self.key_bytes as u64 <= self.framed_bytes
			&& self.data_row_bytes >= 1024
			&& self.data_row_bytes <= 2_097_152
	}
}
pub(super) struct Projection {
	table: &'static Table,
	sql: String,
	types: Vec<PgTypeInfo>,
	offsets: [usize; MAX_COLUMNS],
}
fn scalar(kind: Kind) -> PgTypeInfo {
	match kind {
		Kind::Bool => bool::type_info(),
		Kind::I16 => i16::type_info(),
		Kind::I32 => i32::type_info(),
		Kind::I64 => i64::type_info(),
		Kind::F64 => f64::type_info(),
		Kind::Bytes | Kind::TimestampMicros => <&[u8]>::type_info(),
		_ => <&str>::type_info(),
	}
}
fn variable(kind: Kind) -> bool {
	matches!(
		kind,
		Kind::Text
			| Kind::World
			| Kind::GameId
			| Kind::Instant
			| Kind::JsonbText
			| Kind::Bytes
			| Kind::TimestampMicros
	)
}
impl Projection {
	pub(super) fn table(&self) -> &'static Table {
		self.table
	}
	pub(super) fn new(name: &str) -> Result<Self> {
		let table = TABLES
			.iter()
			.find(|t| t.name == name && t.persistence == Persistence::Durable)
			.ok_or("projection table refused")?;
		if table.columns.len() > MAX_COLUMNS {
			return Err("projection layout refused");
		}
		let ColumnProjection {
			types,
			offsets,
			projections,
			lengths,
			frames,
			fields,
		} = project_columns(table);
		let mut order = Vec::new();
		let mut cursor = Vec::new();
		let mut keys = Vec::new();
		for (i, name) in table.key.iter().enumerate() {
			let ci = table
				.columns
				.iter()
				.position(|c| c.name == *name)
				.ok_or("projection key refused")?;
			let kind = table.columns[ci].kind;
			let v = format!("p.v{}", offsets[ci] - 4);
			let raw = format!("pg_catalog.octet_length({v})::pg_catalog.int8");
			let len = match kind {
				Kind::Text | Kind::World | Kind::GameId | Kind::Instant => format!("({raw})+2"),
				Kind::Bytes => format!(
					"CASE WHEN ({raw})<=$1 THEN ({raw})+2+(SELECT count(*) FROM pg_catalog.generate_series(0,pg_catalog.octet_length({v})-1) z(n) WHERE pg_catalog.get_byte({v},z.n)=0) ELSE $3+1 END"
				),
				Kind::Bool => "1".into(),
				Kind::I16 => "2".into(),
				Kind::I32 => "4".into(),
				Kind::I64 => "8".into(),
				_ => return Err("projection key refused"),
			};
			keys.push(format!("CASE WHEN {v} IS NULL THEN $3+1 ELSE {len} END"));
			let (expr, cast) = match kind {
				Kind::Text | Kind::World | Kind::GameId | Kind::Instant => (
					format!("{name}::pg_catalog.text COLLATE \"C\""),
					"pg_catalog.text",
				),
				_ => (name.to_string(), kind.sql_type()),
			};
			order.push(expr);
			cursor.push(format!(
				"${}::{cast}{}",
				i + 6,
				if cast == "pg_catalog.text" {
					" COLLATE \"C\""
				} else {
					""
				}
			));
		}
		let select = table
			.columns
			.iter()
			.map(|c| c.name)
			.collect::<Vec<_>>()
			.join(",");
		let order = order.join(",");
		let cursor = cursor.join(",");
		let data = format!(
			"{}::pg_catalog.int8+{}",
			7 + 4 * types.len() + 25,
			lengths.join("+")
		);
		let mut output = vec![
			"admitted".to_string(),
			"framed_bytes".into(),
			"key_bytes".into(),
			"data_row_bytes".into(),
		];
		for i in 0..types.len() - 4 {
			output.push(format!("CASE WHEN admitted THEN v{i} END AS v{i}"));
		}
		let sql = format!(
			"WITH s AS MATERIALIZED (SELECT {select} FROM {} WHERE $5::pg_catalog.bool OR ({order})>({cursor}) ORDER BY {order} LIMIT 1),p AS MATERIALIZED (SELECT {} FROM s),l AS MATERIALIZED (SELECT p.*,5::pg_catalog.int8+{} AS framed_bytes,0::pg_catalog.int8+{} AS key_bytes,{data} AS data_row_bytes,{} AS fields_fit FROM p),a AS MATERIALIZED (SELECT l.*,fields_fit AND framed_bytes<=$2 AND key_bytes<=$3 AND data_row_bytes<=$4 AS admitted FROM l) SELECT {} FROM a",
			table.relation(),
			projections.join(","),
			frames.join("+"),
			keys.join("+"),
			fields.join(" AND "),
			output.join(",")
		);
		if sql.len() > 65536 || types.len() > u16::MAX as usize {
			return Err("projection plan limit");
		}
		Ok(Self {
			table,
			sql,
			types,
			offsets,
		})
	}
	pub(super) async fn next(
		&self,
		tx: &mut Transaction<'_, Postgres>,
		after: Option<&[Cell<'_>]>,
		limits: Limits,
	) -> Result<Option<PgRow>> {
		if !limits.valid() || after.is_some_and(|k| k.len() != self.table.key.len()) {
			return Err("projection input refused");
		}
		let mut args = PgArguments::default();
		for n in [
			limits.field_bytes,
			limits.framed_bytes,
			limits.key_bytes as u64,
			limits.data_row_bytes,
		] {
			args.add(i64::try_from(n).map_err(|_| "projection argument refused")?)
				.map_err(|_| "projection argument refused")?;
		}
		args.add(after.is_none())
			.map_err(|_| "projection argument refused")?;
		let mut key_bytes = 0usize;
		for (i, name) in self.table.key.iter().enumerate() {
			let kind = self
				.table
				.columns
				.iter()
				.find(|c| c.name == *name)
				.ok_or("projection key refused")?
				.kind;
			macro_rules! add {
				($v:expr) => {
					args.add($v).map_err(|_| "projection argument refused")?
				};
			}
			match (kind, after.map(|k| k[i])) {
				(Kind::Text | Kind::World | Kind::GameId | Kind::Instant, Some(Cell::Text(v))) => {
					if v.len() > limits.key_bytes || v.contains('\0') {
						return Err("projection cursor limit");
					}
					key_bytes = key_bytes
						.checked_add(v.len() + 2)
						.ok_or("projection cursor limit")?;
					if key_bytes > limits.key_bytes {
						return Err("projection cursor limit");
					}
					add!(Some(v));
				}
				(Kind::Bytes, Some(Cell::Bytes(v))) => {
					if v.len() > limits.key_bytes {
						return Err("projection cursor limit");
					}
					let escaped_len = v
						.iter()
						.fold(v.len() + 2, |n, &byte| n + usize::from(byte == 0));
					key_bytes = key_bytes
						.checked_add(escaped_len)
						.ok_or("projection cursor limit")?;
					if key_bytes > limits.key_bytes {
						return Err("projection cursor limit");
					}
					add!(Some(v));
				}
				(Kind::Bool, Some(Cell::Bool(v))) => {
					key_bytes += 1;
					add!(Some(v));
				}
				(Kind::I16, Some(Cell::I16(v))) => {
					key_bytes += 2;
					add!(Some(v));
				}
				(Kind::I32, Some(Cell::I32(v))) => {
					key_bytes += 4;
					add!(Some(v));
				}
				(Kind::I64, Some(Cell::I64(v))) => {
					key_bytes += 8;
					add!(Some(v));
				}
				(Kind::Text | Kind::World | Kind::GameId | Kind::Instant, None) => {
					add!(None::<&str>);
				}
				(Kind::Bytes, None) => add!(None::<&[u8]>),
				(Kind::Bool, None) => add!(None::<bool>),
				(Kind::I16, None) => add!(None::<i16>),
				(Kind::I32, None) => add!(None::<i32>),
				(Kind::I64, None) => add!(None::<i64>),
				_ => return Err("projection cursor type refused"),
			}
		}
		if key_bytes > limits.key_bytes {
			return Err("projection cursor limit");
		}
		sqlx::query_with(sqlx::AssertSqlSafe(self.sql.as_str()), args)
			.fetch_optional(&mut **tx)
			.await
			.map_err(|_| "projection SQL refused")
	}
	/// Validated binary `DataRow` size, including a refused row's NULL projections.
	pub(super) fn data_row_bytes(&self, row: &PgRow) -> Result<u64> {
		if row.len() != self.types.len() {
			return Err("projection result layout refused");
		}
		let mut wire = 7u64 + 4 * row.len() as u64;
		for (i, (col, ty)) in row.columns().iter().zip(&self.types).enumerate() {
			let name = if i < 4 {
				["admitted", "framed_bytes", "key_bytes", "data_row_bytes"][i].to_string()
			} else {
				format!("v{}", i - 4)
			};
			if col.name() != name || col.type_info() != ty {
				return Err("projection result type refused");
			}
			let raw = row
				.try_get_raw(i)
				.map_err(|_| "projection result refused")?;
			if raw.format() != PgValueFormat::Binary {
				return Err("projection binary result required");
			}
			if !raw.is_null() {
				wire = wire
					.checked_add(
						raw.as_bytes()
							.map_err(|_| "projection bytes refused")?
							.len() as u64,
					)
					.ok_or("projection transfer overflow")?;
			}
		}
		Ok(wire)
	}
	pub(super) fn decode<'r>(
		&self,
		row: &'r PgRow,
		limits: Limits,
	) -> Result<[Cell<'r>; MAX_COLUMNS]> {
		if !limits.valid() {
			return Err("projection result layout refused");
		}
		let wire = self.data_row_bytes(row)?;
		if wire > limits.data_row_bytes
			|| !row
				.try_get::<bool, _>(0)
				.map_err(|_| "projection admission refused")?
		{
			return Err("projection row refused");
		}
		let framed = row
			.try_get::<i64, _>(1)
			.map_err(|_| "projection lengths refused")?;
		let key = row
			.try_get::<i64, _>(2)
			.map_err(|_| "projection lengths refused")?;
		let reported_wire = row
			.try_get::<i64, _>(3)
			.map_err(|_| "projection lengths refused")?;
		let framed = u64::try_from(framed).map_err(|_| "projection length mismatch")?;
		let key = u64::try_from(key).map_err(|_| "projection length mismatch")?;
		if framed > limits.framed_bytes
			|| key > limits.key_bytes as u64
			|| u64::try_from(reported_wire) != Ok(wire)
		{
			return Err("projection length mismatch");
		}
		let mut cells = [Cell::Null; MAX_COLUMNS];
		let mut expected = 5u64;
		for (i, c) in self.table.columns.iter().enumerate() {
			let at = self.offsets[i];
			let value = decode_cell(row, at, c.kind)?;
			let n = payload_len(*c, value).ok_or("projection representation refused")?;
			if n > limits.field_bytes {
				return Err("projection field limit");
			}
			expected = expected
				.checked_add(9)
				.and_then(|bytes| bytes.checked_add(n))
				.ok_or("projection frame overflow")?;
			cells[i] = value;
		}
		if expected != framed {
			return Err("projection frame mismatch");
		}
		Ok(cells)
	}
}

struct ColumnProjection {
	types: Vec<PgTypeInfo>,
	offsets: [usize; MAX_COLUMNS],
	projections: Vec<String>,
	lengths: Vec<String>,
	frames: Vec<String>,
	fields: Vec<String>,
}

fn project_columns(table: &Table) -> ColumnProjection {
	let mut types = vec![
		bool::type_info(),
		i64::type_info(),
		i64::type_info(),
		i64::type_info(),
	];
	let mut offsets = [0; MAX_COLUMNS];
	let mut projections = Vec::new();
	let mut lengths = Vec::new();
	let mut frames = Vec::new();
	let mut fields = Vec::new();
	for (i, c) in table.columns.iter().enumerate() {
		offsets[i] = types.len();
		let col = format!("s.{}", c.name);
		let start = types.len() - 4;
		let expressions = match c.kind {
			Kind::Text | Kind::World | Kind::GameId | Kind::Instant | Kind::JsonbText => {
				vec![format!("{col}::pg_catalog.text")]
			}
			Kind::TimestampMicros => vec![format!(
				"pg_catalog.timestamptz_send({col}::pg_catalog.timestamptz)"
			)],
			Kind::Cube3Bounds => {
				let mut v = vec![format!(
					"public.cube_dim({col}::public.cube)::pg_catalog.int4"
				)];
				for fun in ["cube_ll_coord", "cube_ur_coord"] {
					for axis in 1..=3 {
						v.push(format!(
							"public.{fun}({col}::public.cube,{axis})::pg_catalog.float8"
						));
					}
				}
				v
			}
			_ => vec![format!("{col}::{}", c.kind.sql_type())],
		};
		for (j, e) in expressions.iter().enumerate() {
			projections.push(format!("{e} AS v{}", start + j));
			types.push(if c.kind == Kind::Cube3Bounds {
				if j == 0 {
					i32::type_info()
				} else {
					f64::type_info()
				}
			} else {
				scalar(c.kind)
			});
		}
		let v = format!("p.v{start}");
		let present = if variable(c.kind) {
			format!("pg_catalog.octet_length({v})::pg_catalog.int8")
		} else {
			match c.kind {
				Kind::Bool => 1,
				Kind::I16 => 2,
				Kind::I32 => 4,
				Kind::Cube3Bounds => 49,
				_ => 8,
			}
			.to_string()
		};
		let len = format!("CASE WHEN {v} IS NULL THEN 0::pg_catalog.int8 ELSE {present} END");
		lengths.push(if c.kind == Kind::Cube3Bounds {
			format!("CASE WHEN {v} IS NULL THEN 0::pg_catalog.int8 ELSE 52 END")
		} else {
			len.clone()
		});
		// The frozen frame always writes tag + u64 length, including NULL.
		frames.push(format!("9::pg_catalog.int8+({len})"));
		fields.push(format!("({len})<=$1"));
	}

	ColumnProjection {
		types,
		offsets,
		projections,
		lengths,
		frames,
		fields,
	}
}

fn decode_cell(row: &PgRow, at: usize, kind: Kind) -> Result<Cell<'_>> {
	let raw = row
		.try_get_raw(at)
		.map_err(|_| "projection value refused")?;
	Ok(if raw.is_null() {
		if kind == Kind::Cube3Bounds {
			for j in 1..7 {
				if !row
					.try_get_raw(at + j)
					.map_err(|_| "projection cube refused")?
					.is_null()
				{
					return Err("projection cube NULL mismatch");
				}
			}
		}
		Cell::Null
	} else {
		match kind {
			Kind::Bool => Cell::Bool(row.try_get(at).map_err(|_| "projection scalar refused")?),
			Kind::I16 => Cell::I16(row.try_get(at).map_err(|_| "projection scalar refused")?),
			Kind::I32 => Cell::I32(row.try_get(at).map_err(|_| "projection scalar refused")?),
			Kind::I64 => Cell::I64(row.try_get(at).map_err(|_| "projection scalar refused")?),
			Kind::F64 => Cell::F64(row.try_get(at).map_err(|_| "projection scalar refused")?),
			Kind::Text | Kind::World | Kind::GameId | Kind::Instant => {
				Cell::Text(row.try_get(at).map_err(|_| "projection text refused")?)
			}
			Kind::Bytes => Cell::Bytes(row.try_get(at).map_err(|_| "projection bytes refused")?),
			Kind::JsonbText => Cell::JsonbText(
				row.try_get(at)
					.map_err(|_| "projection JSON text refused")?,
			),
			Kind::TimestampMicros => {
				let b: &[u8] = row
					.try_get(at)
					.map_err(|_| "projection timestamp refused")?;
				Cell::TimestampMicros(i64::from_be_bytes(
					b.try_into()
						.map_err(|_| "projection timestamp length refused")?,
				))
			}
			Kind::Cube3Bounds => {
				if row
					.try_get::<i32, _>(at)
					.map_err(|_| "projection cube dimension refused")?
					!= 3
				{
					return Err("projection cube dimension refused");
				}
				let mut lower = [0.; 3];
				let mut upper = [0.; 3];
				for j in 0..3 {
					lower[j] = row
						.try_get(at + 1 + j)
						.map_err(|_| "projection cube refused")?;
					upper[j] = row
						.try_get(at + 4 + j)
						.map_err(|_| "projection cube refused")?;
				}
				Cell::Cube3Bounds { lower, upper }
			}
		}
	})
}

#[cfg(test)]
#[path = "state_projection_tests.rs"]
mod tests;
