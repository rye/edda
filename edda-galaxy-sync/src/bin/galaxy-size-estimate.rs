//! Read-only, constant-population-memory size census; no database connection.
use anyhow::{Context, Result, ensure};
use clap::Parser;
#[cfg(test)]
use edda_galaxy::tiered::spansh_record;
use edda_galaxy::tiered::{spansh_directory_with_raw_digest, spansh_record_with_raw_digest};
use edda_galaxy_contract::{
	DirectoryEntry, DirectoryEvidence, Extensions, MAX_CHUNK_BYTES, MAX_SYSTEM_BYTES,
	PackedDetails, PositionLy, SystemDetails, VERSION, World, encoded_bytes, region, ticks,
	validate_extensions,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	fs::{File, OpenOptions},
	io::{self, BufReader, Read, Write},
	os::unix::fs::MetadataExt,
	path::{Path, PathBuf},
	sync::{
		Arc, Condvar, Mutex,
		atomic::{AtomicBool, Ordering},
		mpsc,
	},
	time::{Duration, Instant},
};

// Reuse the exact production encoders without exporting a new storage API.
#[allow(dead_code)]
#[path = "../../../edda-galaxy/src/tiered/codec.rs"]
mod codec;
#[allow(dead_code)]
#[path = "../parser.rs"]
mod parser;

#[derive(Parser)]
#[command(about = "Read-only index and region18 detail byte census; never imports")]
struct Args {
	#[arg(long)]
	source: PathBuf,
	#[arg(long)]
	expected_length: u64,
	#[arg(long)]
	expected_sha256: String,
	/// Must not exist. Only bounded aggregate reports are written here.
	#[arg(long)]
	output_dir: PathBuf,
	#[arg(long, default_value_t = 86400)]
	max_seconds: u64,
	/// Conversion/counting workers. Decompression and parsing have separate threads.
	#[arg(long, default_value_t = default_workers())]
	workers: usize,
}
fn default_workers() -> usize {
	std::thread::available_parallelism().map_or(4, |n| n.get().saturating_sub(2).clamp(1, 8))
}

#[derive(Default, Clone, Serialize)]
struct JsonBytes {
	serialized_utf8: u64,
	string_values_utf8: u64,
	object_keys_utf8: u64,
	strings: u64,
	keys: u64,
	values: u64,
}
impl JsonBytes {
	fn add(&mut self, value: &Value) -> Result<()> {
		self.serialized_utf8 += encoded_bytes(value, usize::MAX)? as u64;
		self.walk(value);
		Ok(())
	}
	fn walk(&mut self, value: &Value) {
		self.values += 1;
		match value {
			Value::String(s) => {
				self.strings += 1;
				self.string_values_utf8 += s.len() as u64;
			}
			Value::Array(a) => a.iter().for_each(|v| self.walk(v)),
			Value::Object(o) => {
				for (k, v) in o {
					self.keys += 1;
					self.object_keys_utf8 += k.len() as u64;
					self.walk(v);
				}
			}
			_ => {}
		}
	}
}

#[derive(Default, Clone, Serialize)]
struct Scope {
	records: u64,
	original_object_bytes: u64,
	source: JsonBytes,
	index_accepted: u64,
	index_refused: u64,
	index_wire: JsonBytes,
	index_name_utf8: u64,
	index_address_decimal_utf8: u64,
}
impl Scope {
	fn source(&mut self, raw: &Value, bytes: u64) -> Result<()> {
		self.records += 1;
		self.original_object_bytes += bytes;
		self.source.add(raw)
	}
	fn index(&mut self, entry: &DirectoryEntry, evidence: &DirectoryEvidence) -> Result<()> {
		self.index_accepted += 1;
		self.index_name_utf8 += entry.name.len() as u64;
		self.index_address_decimal_utf8 += entry.key.address.to_string().len() as u64;
		self.index_wire
			.add(&serde_json::to_value((entry, evidence))?)
	}
}

#[derive(Default, Clone, Serialize)]
struct Census {
	whole_galaxy: Scope,
	region18: Scope,
	unlocated: u64,
	detail_adapter_accepted: u64,
	detail_adapter_refused: u64,
	detail_adapter_refused_source_bytes: u64,
	detail_codec_accepted: u64,
	detail_codec_refused: u64,
	detail_codec_refused_source_bytes: u64,
	region18_metadata_wire: JsonBytes,
	region18_single_system_packed_wire: JsonBytes,
	region18_commerce_wire: JsonBytes,
	region18_bodies: u64,
	region18_stations: u64,
}
impl Census {
	fn record(&mut self, meta: &parser::RecordMetadata, raw: &Value, artifact: &str) -> Result<()> {
		self.whole_galaxy.source(raw, meta.original_object_bytes)?;
		let position = serde_json::from_value::<PositionLy>(raw["coords"].clone())
			.ok()
			.filter(|p| ticks(*p).is_ok());
		let selected = position.is_some_and(|p| region(p) == Some(18));
		self.unlocated += u64::from(position.is_none());
		if selected {
			self.region18.source(raw, meta.original_object_bytes)?;
		}
		if let Ok((entry, evidence)) = spansh_directory_with_raw_digest(
			raw,
			World::Live,
			Some(artifact),
			&meta.original_object_sha256,
		) {
			self.whole_galaxy.index(&entry, &evidence)?;
			if selected {
				self.region18.index(&entry, &evidence)?;
			}
		} else {
			self.whole_galaxy.index_refused += 1;
			self.region18.index_refused += u64::from(selected);
		}
		if !selected {
			return Ok(());
		}
		let Ok(input) = spansh_record_with_raw_digest(
			raw,
			World::Live,
			Some(artifact),
			&meta.original_object_sha256,
		) else {
			self.detail_adapter_refused += 1;
			self.detail_adapter_refused_source_bytes += meta.original_object_bytes;
			return Ok(());
		};
		self.detail_adapter_accepted += 1;
		self.region18_bodies += input.details.bodies.len() as u64;
		self.region18_stations += input.details.stations.len() as u64;
		let (metadata, tree) = input.details.into_parts();
		// One-system envelopes deliberately include a repeated envelope overhead.
		// No spatial grouping, global reconciliation or database compression implied.
		let packed = PackedDetails {
			contract: VERSION.into(),
			systems: vec![tree],
		};
		let encoded = (|| -> Result<_> {
			let mut metadata = serde_json::to_value(metadata)?;
			metadata["extensions"] =
				codec::extensions(&serde_json::from_value(metadata["extensions"].clone())?)?;
			Ok((metadata, codec::packed(&packed)?))
		})();
		if let Ok((metadata, packed)) = encoded {
			self.detail_codec_accepted += 1;
			self.region18_metadata_wire.add(&metadata)?;
			self.region18_single_system_packed_wire.add(&packed)?;
			self.region18_commerce_wire
				.add(&serde_json::to_value(input.commerce)?)?;
		} else {
			self.detail_codec_refused += 1;
			self.detail_codec_refused_source_bytes += meta.original_object_bytes;
		}
		Ok(())
	}
}

macro_rules! sum_fields {
	($into:ident, $other:ident; $($field:ident),+ $(,)?) => {$(
		$into.$field = $into.$field.checked_add($other.$field).context("census counter overflow")?;
	)+};
}
impl JsonBytes {
	fn merge(&mut self, other: &Self) -> Result<()> {
		sum_fields!(self, other; serialized_utf8, string_values_utf8, object_keys_utf8, strings, keys, values);
		Ok(())
	}
}
impl Scope {
	fn merge(&mut self, other: &Self) -> Result<()> {
		sum_fields!(self, other; records, original_object_bytes, index_accepted, index_refused, index_name_utf8, index_address_decimal_utf8);
		self.source.merge(&other.source)?;
		self.index_wire.merge(&other.index_wire)
	}
}
impl Census {
	fn merge(&mut self, other: &Self) -> Result<()> {
		self.whole_galaxy.merge(&other.whole_galaxy)?;
		self.region18.merge(&other.region18)?;
		sum_fields!(self, other; unlocated, detail_adapter_accepted, detail_adapter_refused,
			detail_adapter_refused_source_bytes, detail_codec_accepted, detail_codec_refused,
			detail_codec_refused_source_bytes, region18_bodies, region18_stations);
		self.region18_metadata_wire
			.merge(&other.region18_metadata_wire)?;
		self.region18_single_system_packed_wire
			.merge(&other.region18_single_system_packed_wire)?;
		self.region18_commerce_wire
			.merge(&other.region18_commerce_wire)
	}
}
const QUEUED_SOURCE_BYTES: usize = 128 * 1024 * 1024;
struct Inflight {
	bytes: Mutex<usize>,
	available: Condvar,
	failed: AtomicBool,
}
impl Inflight {
	fn acquire(&self, bytes: usize) -> Result<()> {
		ensure!(bytes <= QUEUED_SOURCE_BYTES, "record exceeds work budget");
		let mut used = self.bytes.lock().unwrap();
		while *used + bytes > QUEUED_SOURCE_BYTES && !self.failed.load(Ordering::Relaxed) {
			used = self.available.wait(used).unwrap();
		}
		ensure!(
			!self.failed.load(Ordering::Relaxed),
			"measurement worker failed"
		);
		*used += bytes;
		Ok(())
	}
	fn release(&self, bytes: usize) {
		*self.bytes.lock().unwrap() -= bytes;
		self.available.notify_all();
	}
	fn fail(&self) {
		self.failed.store(true, Ordering::Relaxed);
		self.available.notify_all();
	}
}
fn snapshot(slots: &[Mutex<Census>]) -> Result<Census> {
	let mut total = Census::default();
	for slot in slots {
		let guard = slot
			.lock()
			.map_err(|_| anyhow::anyhow!("measurement worker panicked"))?;
		total.merge(&guard)?;
	}
	Ok(total)
}
fn parallel_census(
	reader: &mut impl io::BufRead,
	workers: usize,
	artifact: &str,
	start: Instant,
	max_seconds: u64,
	mut progress: impl FnMut(&Census) -> Result<()>,
) -> (Census, Result<u64>) {
	let slots: Vec<_> = (0..workers)
		.map(|_| Mutex::new(Census::default()))
		.collect();
	let inflight = Inflight {
		bytes: Mutex::new(0),
		available: Condvar::new(),
		failed: AtomicBool::new(false),
	};
	let result = std::thread::scope(|scope| {
		let (tx, rx) = mpsc::sync_channel::<(parser::RecordMetadata, Value)>(workers * 2);
		let rx = Arc::new(Mutex::new(rx));
		let mut handles = Vec::new();
		for slot in &slots {
			let rx = rx.clone();
			let inflight = &inflight;
			handles.push(scope.spawn(move || -> Result<()> {
				let mut local = Census::default();
				let mut published = Instant::now();
				while !inflight.failed.load(Ordering::Relaxed) {
					let job = rx.lock().unwrap().recv();
					let Ok((meta, raw)) = job else { break };
					let bytes = usize::try_from(meta.original_object_bytes)?;
					let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
						local.record(&meta, &raw, artifact)
					}))
					.unwrap_or_else(|_| Err(anyhow::anyhow!("measurement worker panicked")));
					inflight.release(bytes);
					if result.is_err() {
						inflight.fail();
					}
					if result.is_err() || published.elapsed() >= Duration::from_secs(1) {
						*slot.lock().unwrap() = local.clone();
						published = Instant::now();
					}
					result?;
				}
				*slot.lock().unwrap() = local;
				Ok(())
			}));
		}
		drop(rx);
		let mut next = Duration::from_secs(60);
		let parsed = parser::array_with_metadata(reader, MAX_SYSTEM_BYTES, |meta, raw| {
			ensure!(
				start.elapsed().as_secs() < max_seconds,
				"size census deadline exceeded"
			);
			let bytes = usize::try_from(meta.original_object_bytes)?;
			inflight.acquire(bytes)?;
			if tx.send((meta, raw)).is_err() {
				inflight.release(bytes);
				anyhow::bail!("measurement workers stopped");
			}
			if start.elapsed() >= next {
				progress(&snapshot(&slots)?)?;
				next = start.elapsed() + Duration::from_secs(60);
			}
			Ok(())
		});
		drop(tx);
		let mut result = parsed;
		for handle in handles {
			match handle.join() {
				Ok(Ok(())) => {}
				Ok(Err(e)) => {
					result = Err(e);
				}
				Err(_) => {
					result = Err(anyhow::anyhow!("measurement worker panicked"));
				}
			}
		}
		result
	});
	match snapshot(&slots) {
		Ok(census) => {
			let result = result.and_then(|n| {
				ensure!(
					census.whole_galaxy.records == n,
					"worker record accounting mismatch"
				);
				Ok(n)
			});
			(census, result)
		}
		Err(e) => (Census::default(), Err(e)),
	}
}

// Two bounded chunks let inflate/hash overlap parsing and conversion.
struct DecodedPipe {
	rx: mpsc::Receiver<io::Result<Vec<u8>>>,
	chunk: Vec<u8>,
	at: usize,
}
impl Read for DecodedPipe {
	fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
		if out.is_empty() {
			return Ok(0);
		}
		if self.at == self.chunk.len() {
			match self.rx.recv() {
				Ok(Ok(chunk)) => {
					self.chunk = chunk;
					self.at = 0;
				}
				Ok(Err(e)) => return Err(e),
				Err(_) => return Ok(0),
			}
		}
		let n = out.len().min(self.chunk.len() - self.at);
		out[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
		self.at += n;
		Ok(n)
	}
}

struct Meter<R> {
	inner: R,
	bytes: u64,
	hash: Sha256,
	hashing: bool,
}
impl<R> Meter<R> {
	fn new(inner: R) -> Self {
		Self {
			inner,
			bytes: 0,
			hash: Sha256::new(),
			hashing: true,
		}
	}
}
impl<R: Read> Read for Meter<R> {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		let n = self.inner.read(buf)?;
		self.bytes += n as u64;
		if self.hashing {
			self.hash.update(&buf[..n]);
		}
		Ok(n)
	}
}
fn identity(m: &std::fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
	(
		m.dev(),
		m.ino(),
		m.len(),
		m.mtime(),
		m.mtime_nsec(),
		m.ctime(),
		m.ctime_nsec(),
	)
}
fn save(dir: &Path, name: &str, value: &Value) -> Result<()> {
	let bytes = serde_json::to_vec_pretty(value)?;
	ensure!(bytes.len() <= 65536, "aggregate report exceeds 64KiB");
	let temp = dir.join("writing.tmp");
	let mut file = OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&temp)?;
	file.write_all(&bytes)?;
	file.sync_all()?;
	drop(file);
	std::fs::rename(temp, dir.join(name))?;
	File::open(dir)?.sync_all()?;
	Ok(())
}
fn decode_stream(
	file: File,
	tx: &mpsc::SyncSender<io::Result<Vec<u8>>>,
) -> (Meter<File>, u64, io::Result<()>) {
	let mut compressed = Meter::new(file);
	let mut buffered = BufReader::with_capacity(256 * 1024, &mut compressed);
	let mut decoder = flate2::bufread::MultiGzDecoder::new(&mut buffered);
	let mut decoded_bytes = 0;
	let result = loop {
		let mut chunk = vec![0; 1024 * 1024];
		match decoder.read(&mut chunk) {
			Ok(0) => break Ok(()),
			Ok(n) => {
				decoded_bytes += n as u64;
				chunk.truncate(n);
				if tx.send(Ok(chunk)).is_err() {
					break Err(io::Error::other("parser stopped"));
				}
			}
			Err(e) => {
				let _ = tx.send(Err(io::Error::new(e.kind(), "gzip decode refused")));
				break Err(e);
			}
		}
	};
	drop(decoder);
	drop(buffered);
	(compressed, decoded_bytes, result)
}
fn run(args: &Args) -> Result<()> {
	ensure!(
		args.expected_sha256.len() == 64
			&& args.expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
		"expected SHA must be 64 hex digits"
	);
	ensure!(
		(1..=86400).contains(&args.max_seconds),
		"deadline must be 1..86400s"
	);
	let file = File::open(&args.source).context("open source")?;
	ensure!(file.metadata()?.is_file(), "source is not regular");
	let initial = identity(&file.metadata()?);
	ensure!(
		initial.2 == args.expected_length,
		"source length differs before scan"
	);
	std::fs::create_dir(&args.output_dir).context("create exclusive output directory")?;
	std::fs::write(
		args.output_dir.join("OWNER"),
		"galaxy-size-estimate aggregate reports only\n",
	)?;
	let start = Instant::now();
	ensure!((1..=16).contains(&args.workers), "workers must be 1..16");
	let artifact = args.expected_sha256.to_ascii_lowercase();
	let (census, result, compressed, decompressed_bytes, decode_result) = std::thread::scope(
		|scope| {
			let (tx, rx) = mpsc::sync_channel(2);
			let decoder = scope.spawn(move || decode_stream(file, &tx));
			let mut pipe = BufReader::new(DecodedPipe {
				rx,
				chunk: Vec::new(),
				at: 0,
			});
			let (census, result) = parallel_census(
				&mut pipe,
				args.workers,
				&artifact,
				start,
				args.max_seconds,
				|census| {
					let summary = json!({"complete":false,"parallel_workers":args.workers,"elapsed_seconds":start.elapsed().as_secs(),"census":census,"progress_scope":"completed records; in-flight records may leave gaps"});
					save(&args.output_dir, "progress.json", &summary)?;
					eprintln!(
						"size census: {} records, {} region18, {}s, {} workers",
						census.whole_galaxy.records,
						census.region18.records,
						start.elapsed().as_secs(),
						args.workers
					);
					Ok(())
				},
			);
			drop(pipe);
			let (compressed, bytes, decode_result) = decoder
				.join()
				.map_err(|_| anyhow::anyhow!("decompression thread panicked"))?;
			Ok::<_, anyhow::Error>((census, result, compressed, bytes, decode_result))
		},
	)?;
	let digest = format!("{:x}", compressed.hash.clone().finalize());
	let unchanged = identity(&compressed.inner.metadata()?) == initial
		&& identity(&std::fs::metadata(&args.source)?) == initial;
	let verified = result.is_ok()
		&& decode_result.is_ok()
		&& unchanged
		&& compressed.bytes == args.expected_length
		&& digest == artifact;
	let report = json!({
		"version":"galaxy-size-census-v2", "complete":verified,
		"parallel_workers":args.workers,"queued_source_byte_limit":QUEUED_SOURCE_BYTES,
		"pipeline":"one inflate/hash thread; one parser; bounded conversion/counting workers",
		"source_identity_unchanged":unchanged,"compressed_bytes":compressed.bytes,
		"compressed_sha256":digest,"expected_sha256":artifact,"decompressed_bytes":decompressed_bytes,
		"elapsed_seconds":start.elapsed().as_secs(),"census":census,
		"failure":result.as_ref().err().map(|_| "strict scan or measurement failed; prefix only"),
		"definitions":{
			"string_values_utf8":"decoded UTF8 values; excludes keys, quotes and escaping",
			"object_keys_utf8":"decoded UTF8 property names; excludes quotes and escaping",
			"serialized_utf8":"exact compact JSON serialization including keys, escaping, numbers and punctuation",
			"index_wire":"DirectoryEntry plus full DirectoryEvidence; NOT physical table encoding",
			"detail_wire":"production packed codec in one-system envelopes plus metadata extensions codec; commerce reported separately",
			"population":"record totals; duplicates are NOT deduplicated; all oversized source records fail rather than vanish",
			"refusals":"every refused detail record contributes to explicit count and original source-byte total; accepted detail sums exclude it",
			"disk":"no SQL, no import; JSONB/TOAST/compression/heap/index/page/WAL/scratch/backup costs are NOT measured; string or wire bytes are NOT a physical disk upper bound"
		}
	});
	save(&args.output_dir, "report.json", &report)?;
	result?;
	decode_result?;
	ensure!(verified, "source changed or artifact hash/length mismatch");
	println!("{}", serde_json::to_string(&report)?);
	Ok(())
}
fn main() -> Result<()> {
	run(&Args::parse())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn census_counts_keys_escaping_and_non_ascii_without_guessing_disk() -> Result<()> {
		let raw = json!({"é":"雪\n", "number":123, "null":null});
		let mut stats = JsonBytes::default();
		stats.add(&raw)?;
		assert_eq!(stats.string_values_utf8, 4);
		assert_eq!(stats.object_keys_utf8, 12);
		assert_eq!(
			stats.serialized_utf8,
			serde_json::to_vec(&raw)?.len() as u64
		);
		Ok(())
	}
	#[test]
	fn census_measures_regions_and_explicit_detail_refusals() -> Result<()> {
		let mut census = Census::default();
		let raw = json!({"id64":1,"name":"Generated","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01T00:00:00Z","bodies":[{"bodyId":0,"name":"Generated body","updateTime":"2026-11-01T00:00:00Z","extra":0.000_007}]});
		let n = serde_json::to_vec(&raw)?.len() as u64;
		census.record(
			&parser::RecordMetadata {
				ordinal: 1,
				original_object_bytes: n,
				original_object_sha256: "1".repeat(64),
			},
			&raw,
			&"2".repeat(64),
		)?;
		assert_eq!(census.whole_galaxy.records, 1);
		assert_eq!(census.whole_galaxy.index_accepted, 1);
		assert_eq!(census.region18.records, 1);
		assert_eq!(census.detail_codec_accepted, 1);
		assert!(census.region18_single_system_packed_wire.serialized_utf8 > 0);
		let raw = json!({"id64":2,"name":"Generated","coords":{"x":0,"y":0,"z":0},"bodies":[{"name":"No identity"}]});
		census.record(
			&parser::RecordMetadata {
				ordinal: 2,
				original_object_bytes: 100,
				original_object_sha256: "3".repeat(64),
			},
			&raw,
			&"2".repeat(64),
		)?;
		assert_eq!(census.detail_adapter_refused, 1);
		assert_eq!(census.detail_adapter_refused_source_bytes, 100);
		Ok(())
	}
	#[test]
	fn parallel_counts_equal_serial_for_all_worker_counts_and_partial_input() -> Result<()> {
		let records: Vec<_> = (0..32)
			.map(|i| {
				json!({
					"id64":i,"name":format!("Generated 雪 {i}"),
					"coords":{"x":if i%3==0 {30000}else{0},"y":0,"z":0},
					"date":"2026-11-01T00:00:00Z",
					"padding":if i==1 {"x".repeat(128*1024)}else{String::new()},
					"bodies":[{"bodyId":i,"updateTime":"2026-11-01T00:00:00Z","extra":0.000_007}]
				})
			})
			.collect();
		let bytes = serde_json::to_vec(&records)?;
		ensure!(bytes.len() < 2 * 1024 * 1024, "generated fixture bound");
		let artifact = "4".repeat(64);
		let mut serial = Census::default();
		let count =
			parser::array_with_metadata(&mut bytes.as_slice(), MAX_SYSTEM_BYTES, |meta, raw| {
				serial.record(&meta, &raw, &artifact)
			})?;
		for workers in [1, 2, 4, 8] {
			let (parallel, result) = parallel_census(
				&mut bytes.as_slice(),
				workers,
				&artifact,
				Instant::now(),
				30,
				|_| Ok(()),
			);
			assert_eq!(result?, count);
			assert_eq!(
				serde_json::to_value(&parallel)?,
				serde_json::to_value(&serial)?
			);
			let (partial, result) = parallel_census(
				&mut &bytes[..bytes.len() - 1],
				workers,
				&artifact,
				Instant::now(),
				30,
				|_| Ok(()),
			);
			assert!(result.is_err());
			assert!(partial.whole_galaxy.records <= 32);
		}
		Ok(())
	}

	#[test]
	fn census_checks_complete_gzip_hash_and_marks_mismatched_artifact_incomplete() -> Result<()> {
		let root = std::env::temp_dir().join(format!(
			"edda-size-census-test-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)?
				.as_nanos()
		));
		std::fs::create_dir(&root)?;
		let result = (|| -> Result<()> {
			let mut encoder =
				flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
			encoder.write_all(
				br#"[{"id64":1,"name":"Generated","coords":{"x":0,"y":0,"z":0},"bodies":[]}]"#,
			)?;
			let bytes = encoder.finish()?;
			let source = root.join("source.gz");
			std::fs::write(&source, &bytes)?;
			let args = |name: &str, hash| Args {
				source: source.clone(),
				expected_length: bytes.len() as u64,
				expected_sha256: hash,
				output_dir: root.join(name),
				max_seconds: 30,
				workers: 3,
			};
			run(&args("valid", format!("{:x}", Sha256::digest(&bytes))))?;
			let report: Value =
				serde_json::from_slice(&std::fs::read(root.join("valid/report.json"))?)?;
			assert_eq!(report["complete"], true);
			assert_eq!(report["census"]["region18"]["records"], 1);
			assert!(run(&args("wrong-hash", "0".repeat(64))).is_err());
			let report: Value =
				serde_json::from_slice(&std::fs::read(root.join("wrong-hash/report.json"))?)?;
			assert_eq!(report["complete"], false);
			// Truncation must never produce a successful population census.
			std::fs::write(&source, &bytes[..bytes.len() - 5])?;
			let mut truncated = args("truncated", "0".repeat(64));
			truncated.expected_length -= 5;
			assert!(run(&truncated).is_err());
			Ok(())
		})();
		std::fs::remove_dir_all(root)?;
		result
	}
}
