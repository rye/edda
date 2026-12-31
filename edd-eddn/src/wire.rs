use anyhow::{Result, ensure};
use serde_json::Value;

/// Decompresses an EDDN message, and reads its JSON.
///
/// EDDN sends JSON compressed with zlib. `max` limits the size of the decompressed text in
/// bytes.
///
/// # Errors
/// Returns an error if the compressed data, decoded size, or decoded JSON is invalid.
pub fn decompress(data: &[u8], max: usize) -> Result<Value> {
	use flate2::{Decompress, FlushDecompress, Status};
	let mut d = Decompress::new(true);
	let mut out = Vec::new();
	let mut chunk = [0; 8192];
	loop {
		let before_in = d.total_in();
		let before_out = d.total_out();
		let status = d.decompress(
			&data[usize::try_from(before_in)?..],
			&mut chunk,
			FlushDecompress::None,
		)?;
		let n = usize::try_from(d.total_out() - before_out)?;
		ensure!(
			out.len() + n <= max,
			"decompressed EDDN record exceeds bound"
		);
		out.extend_from_slice(&chunk[..n]);
		if status == Status::StreamEnd {
			break;
		}
		ensure!(
			d.total_in() > before_in || n > 0,
			"truncated compressed EDDN record"
		);
	}
	ensure!(
		d.total_in() == data.len() as u64,
		"trailing compressed data"
	);
	edd_sources::parse_public_json_record(&out, max)
}
