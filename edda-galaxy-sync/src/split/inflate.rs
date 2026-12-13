use crc32fast::Hasher;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read};
use zlib_rs::{InflateConfig, InflateFlush, ReturnCode, c_api::z_stream, inflate};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Point {
	pub compressed: u64,
	pub raw: u64,
	bits: u8,
	crc: u32,
	dictionary: Vec<u8>,
}

impl Point {
	pub fn range_start(&self) -> u64 {
		self.compressed - u64::from(self.bits != 0)
	}
}

struct Stream(Box<z_stream>);

impl Drop for Stream {
	fn drop(&mut self) {
		// The stream stays at its initialized address and owns the inflate state.
		if let Some(state) = unsafe { inflate::InflateStream::from_stream_mut(&raw mut *self.0) } {
			inflate::end(state);
		}
	}
}

pub(super) struct Reader<R> {
	input: R,
	stream: Stream,
	resumed: bool,
	crc: Hasher,
	compressed: u64,
	input_tail: [u8; 8],
	raw: u64,
	position: u64,
	point: Point,
	pending: Option<Point>,
	buffer: Vec<u8>,
	start: usize,
	end: usize,
	done: bool,
}

fn invalid(message: &str) -> io::Error {
	io::Error::new(io::ErrorKind::InvalidData, message)
}

impl<R: BufRead> Reader<R> {
	pub fn new(mut input: R, point: Point) -> io::Result<Self> {
		if point.bits > 7
			|| point.dictionary.len() > 32_768
			|| (point.compressed == 0 && point.bits != 0)
		{
			return Err(invalid("invalid inflate checkpoint"));
		}
		let resumed = point.compressed != 0;
		let mut stream = Stream(Box::default());
		let config = InflateConfig {
			window_bits: if resumed { -15 } else { 31 },
		};
		if inflate::init(&mut stream.0, config) != ReturnCode::Ok {
			return Err(invalid("cannot initialize gzip inflater"));
		}
		if resumed {
			// The initialized stream is exclusively borrowed and its dictionary is copied.
			let state =
				unsafe { inflate::InflateStream::from_stream_mut(&raw mut *stream.0) }.unwrap();
			if point.bits != 0 {
				let mut byte = [0];
				input.read_exact(&mut byte)?;
				if inflate::prime(
					state,
					i32::from(point.bits),
					i32::from(byte[0] >> (8 - point.bits)),
				) != ReturnCode::Ok
				{
					return Err(invalid("cannot restore inflate bits"));
				}
			}
			if inflate::set_dictionary(state, &point.dictionary) != ReturnCode::Ok {
				return Err(invalid("cannot restore inflate dictionary"));
			}
		}
		Ok(Self {
			input,
			stream,
			resumed,
			crc: Hasher::new_with_initial(point.crc),
			compressed: point.compressed,
			input_tail: [0; 8],
			raw: point.raw,
			position: point.raw,
			point,
			pending: None,
			buffer: vec![0; 128 * 1024],
			start: 0,
			end: 0,
			done: false,
		})
	}

	pub fn checkpoint(&self) -> (&Point, u64) {
		(&self.point, self.position)
	}

	fn refill(&mut self) -> io::Result<()> {
		while self.start == self.end && !self.done {
			self.consume(0);
			let input = self.input.fill_buf()?;
			let stream = &mut *self.stream.0;
			stream.next_in = input.as_ptr();
			stream.avail_in = input
				.len()
				.try_into()
				.map_err(|_| invalid("inflate input too large"))?;
			stream.next_out = self.buffer.as_mut_ptr();
			stream.avail_out = u32::try_from(self.buffer.len())
				.map_err(|_| invalid("inflate output too large"))?;
			// The buffers remain valid and disjoint throughout the call.
			let state = unsafe { inflate::InflateStream::from_stream_mut(stream) }.unwrap();
			let status = unsafe { inflate::inflate(state, InflateFlush::Block) };
			let used = input.len()
				- usize::try_from(stream.avail_in)
					.map_err(|_| invalid("invalid inflate input size"))?;
			let produced = self.buffer.len()
				- usize::try_from(stream.avail_out)
					.map_err(|_| invalid("invalid inflate output size"))?;
			let unused = u8::try_from(stream.data_type & 0x3f).expect("six-bit count fits in u8");
			if self.resumed {
				let tail = used.min(self.input_tail.len());
				self.input_tail.rotate_left(tail);
				self.input_tail[8 - tail..].copy_from_slice(&input[used - tail..used]);
			}
			self.input.consume(used);
			self.compressed += used as u64;
			self.raw += produced as u64;
			self.crc.update(&self.buffer[..produced]);
			self.start = 0;
			self.end = produced;
			match status {
				ReturnCode::StreamEnd => {
					if self.resumed {
						let mut trailer = [0; 8];
						let bits = usize::from(unused);
						if !bits.is_multiple_of(8) {
							return Err(invalid("gzip trailer is not byte aligned"));
						}
						let buffered = bits / 8;
						trailer[..buffered].copy_from_slice(&self.input_tail[8 - buffered..]);
						self.input.read_exact(&mut trailer[buffered..])?;
						let crc = u32::from_le_bytes(trailer[..4].try_into().unwrap());
						let size = u32::from_le_bytes(trailer[4..].try_into().unwrap());
						// The gzip trailer stores the uncompressed size modulo 2^32.
						if crc != self.crc.clone().finalize()
							|| u64::from(size) != self.raw % (1_u64 << 32)
						{
							return Err(invalid("gzip trailer does not match resumed stream"));
						}
					}
					if !self.input.fill_buf()?.is_empty() {
						return Err(invalid("expected one gzip member"));
					}
					self.done = true;
				}
				ReturnCode::Ok if used != 0 || produced != 0 => {}
				ReturnCode::Ok | ReturnCode::BufError if stream.data_type & 0x80 != 0 => {}
				_ => return Err(invalid("invalid or truncated gzip stream")),
			}
			// Keep a sparse access point. Its dictionary is materialized only when
			// crossing a block boundary at least 1 MiB beyond the last point.
			if stream.data_type & 0xc0 == 0x80 && self.raw - self.point.raw >= 1024 * 1024 {
				let mut dictionary = vec![0; 32_768];
				// zlib's maximum window is 32 KiB and the destination is writable.
				let state = unsafe { inflate::InflateStream::from_stream_mut(stream) }.unwrap();
				let len = unsafe { inflate::get_dictionary(state, dictionary.as_mut_ptr()) };
				dictionary.truncate(len);
				self.pending = Some(Point {
					compressed: self.compressed - u64::from(unused / 8),
					raw: self.raw,
					bits: unused % 8,
					crc: self.crc.clone().finalize(),
					dictionary,
				});
			}
		}
		Ok(())
	}
}

impl<R: BufRead> BufRead for Reader<R> {
	fn fill_buf(&mut self) -> io::Result<&[u8]> {
		self.refill()?;
		Ok(&self.buffer[self.start..self.end])
	}

	fn consume(&mut self, amount: usize) {
		self.start += amount;
		self.position += amount as u64;
		if self.start == self.end
			&& let Some(point) = self.pending.take()
		{
			self.point = point;
		}
	}
}

impl<R: BufRead> Read for Reader<R> {
	fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
		let count = self.fill_buf()?.read(output)?;
		self.consume(count);
		Ok(count)
	}
}
