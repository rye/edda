//! PostgreSQL's binary `COPY` format. It saves the server from parsing dozens of
//! decimal numbers per row.
use edd_galaxy_model::report::Time;

const HEADER: &[u8] = b"PGCOPY\n\xff\r\n\0\0\0\0\0\0\0\0\0";
/// Seconds from the Unix epoch to 2000-01-01, where PostgreSQL starts counting.
const POSTGRES_EPOCH: i64 = 946_684_800;
const INT2_OID: u32 = 21;
const INT4_OID: u32 = 23;
const FLOAT4_OID: u32 = 700;

/// Rows of one table, ready to be sent.
#[derive(Debug)]
pub(crate) struct Rows {
	data: Vec<u8>,
	columns: i16,
	/// Fields written to the current row.
	filled: i16,
	pub count: u64,
}

impl Rows {
	pub(crate) fn new(columns: usize) -> Self {
		Self {
			data: HEADER.to_vec(),
			columns: i16::try_from(columns).unwrap_or(i16::MAX),
			filled: 0,
			count: 0,
		}
	}

	/// Starts a row. Each of its columns needs one [`Rows::put`].
	pub(crate) fn row(&mut self) -> &mut Self {
		self.assert_full();
		self.data.extend(self.columns.to_be_bytes());
		self.filled = 0;
		self.count += 1;
		self
	}

	pub(crate) fn put(&mut self, value: impl Field) -> &mut Self {
		self.filled += 1;
		let start = self.data.len();
		self.data.extend([0; 4]);
		let length = if value.write(&mut self.data) {
			i32::try_from(self.data.len() - start - 4).unwrap_or(i32::MAX)
		} else {
			-1
		};
		self.data[start..start + 4].copy_from_slice(&length.to_be_bytes());
		self
	}

	/// The data to send. The rows are empty afterward.
	pub(crate) fn take(&mut self) -> Vec<u8> {
		self.assert_full();
		self.data.extend((-1_i16).to_be_bytes());
		self.count = 0;
		std::mem::replace(&mut self.data, HEADER.to_vec())
	}

	fn assert_full(&self) {
		assert!(
			self.count == 0 || self.filled == self.columns,
			"a row has {} of {} columns",
			self.filled,
			self.columns
		);
	}
}

/// A value of a column. `false` stands for `NULL`.
pub(crate) trait Field {
	fn write(&self, out: &mut Vec<u8>) -> bool;
}

impl<T: Field> Field for Option<T> {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		self.as_ref().is_some_and(|value| value.write(out))
	}
}

impl<T: Field + ?Sized> Field for &T {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		(**self).write(out)
	}
}

macro_rules! number {
	($($type:ty)*) => {$(
		impl Field for $type {
			fn write(&self, out: &mut Vec<u8>) -> bool {
				out.extend(self.to_be_bytes());
				true
			}
		}
	)*};
}
number!(i16 i32 i64 f32);

impl Field for bool {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		out.push(u8::from(*self));
		true
	}
}

impl Field for str {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		// PostgreSQL has no NUL in text.
		out.extend(self.bytes().filter(|&byte| byte != 0));
		true
	}
}

impl Field for Time {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		let micros = self.timestamp_micros() - POSTGRES_EPOCH * 1_000_000;
		micros.write(out)
	}
}

impl Field for [i16] {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		write_array(self, INT2_OID, out)
	}
}

impl Field for [i32] {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		write_array(self, INT4_OID, out)
	}
}

impl Field for [f32] {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		write_array(self, FLOAT4_OID, out)
	}
}

impl<T> Field for Vec<T>
where
	[T]: Field,
{
	fn write(&self, out: &mut Vec<u8>) -> bool {
		self.as_slice().write(out)
	}
}

fn write_array(items: &[impl Field], oid: u32, out: &mut Vec<u8>) -> bool {
	let Ok(length) = i32::try_from(items.len()) else {
		return false;
	};
	// An empty array has no dimensions.
	out.extend(i32::from(length > 0).to_be_bytes());
	out.extend(0_i32.to_be_bytes());
	out.extend(oid.to_be_bytes());
	if length > 0 {
		out.extend(length.to_be_bytes());
		out.extend(1_i32.to_be_bytes());
	}
	for item in items {
		let start = out.len();
		out.extend([0; 4]);
		item.write(out);
		let length = i32::try_from(out.len() - start - 4).unwrap_or_default();
		out[start..start + 4].copy_from_slice(&length.to_be_bytes());
	}
	true
}

/// JSON for a `jsonb` column.
pub(crate) struct Json<'a>(pub &'a serde_json::Value);

impl Field for Json<'_> {
	fn write(&self, out: &mut Vec<u8>) -> bool {
		// The version of the format, and then text, which must not name NUL either.
		out.push(1);
		out.extend(self.0.to_string().replace("\\u0000", "").as_bytes());
		true
	}
}
