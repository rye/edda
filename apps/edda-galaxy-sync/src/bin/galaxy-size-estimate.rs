//! Read-only, constant-population-memory size census; no database connection.
use anyhow::{Context, Result, ensure};
use clap::Parser;
#[cfg(test)]
use edda_galaxy::tiered::spansh_record;
use edda_galaxy::tiered::{spansh_directory_with_raw_digest, spansh_record_with_raw_digest};
use edda_galaxy_contract::*;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	fs::{File, OpenOptions},
	io::{self, BufReader, Read, Write},
	os::unix::fs::MetadataExt,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

// Reuse the exact production encoders without exporting a new storage API.
#[allow(dead_code)]
#[path = "../../../../crates/edda-galaxy/src/tiered/codec.rs"]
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

#[derive(Default, Serialize)]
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
	fn record(&mut self, meta: parser::RecordMetadata, raw: Value, artifact: &str) -> Result<()> {
		self.whole_galaxy.source(&raw, meta.original_object_bytes)?;
		let position = serde_json::from_value::<PositionLy>(raw["coords"].clone())
			.ok()
			.filter(|p| ticks(*p).is_ok());
		let selected = position.is_some_and(|p| region(p) == Some(18));
		self.unlocated += u64::from(position.is_none());
		if selected {
			self.region18.source(&raw, meta.original_object_bytes)?;
		}
		match spansh_directory_with_raw_digest(
			&raw,
			World::Live,
			Some(artifact),
			&meta.original_object_sha256,
		) {
			Ok((entry, evidence)) => {
				self.whole_galaxy.index(&entry, &evidence)?;
				if selected {
					self.region18.index(&entry, &evidence)?;
				}
			}
			Err(_) => {
				self.whole_galaxy.index_refused += 1;
				self.region18.index_refused += u64::from(selected);
			}
		}
		if !selected {
			return Ok(());
		}
		let input = match spansh_record_with_raw_digest(
			&raw,
			World::Live,
			Some(artifact),
			&meta.original_object_sha256,
		) {
			Ok(v) => v,
			Err(_) => {
				self.detail_adapter_refused += 1;
				self.detail_adapter_refused_source_bytes += meta.original_object_bytes;
				return Ok(());
			}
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
		match encoded {
			Ok((metadata, packed)) => {
				self.detail_codec_accepted += 1;
				self.region18_metadata_wire.add(&metadata)?;
				self.region18_single_system_packed_wire.add(&packed)?;
				self.region18_commerce_wire
					.add(&serde_json::to_value(input.commerce)?)?;
			}
			Err(_) => {
				self.detail_codec_refused += 1;
				self.detail_codec_refused_source_bytes += meta.original_object_bytes;
			}
		}
		Ok(())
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
fn run(args: Args) -> Result<()> {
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
	let mut census = Census::default();
	let mut next = Duration::from_secs(60);
	let artifact = args.expected_sha256.to_ascii_lowercase();
	let mut compressed = Meter::new(file);
	let mut buffered = BufReader::new(&mut compressed);
	let decoder = flate2::bufread::MultiGzDecoder::new(&mut buffered);
	let mut decoded = Meter::new(decoder);
	decoded.hashing = false;
	let result = parser::array_with_metadata(
		&mut BufReader::new(&mut decoded),
		MAX_SYSTEM_BYTES,
		|meta, raw| {
			ensure!(
				start.elapsed().as_secs() < args.max_seconds,
				"size census deadline exceeded"
			);
			census.record(meta, raw, &artifact)?;
			if start.elapsed() >= next {
				let summary = json!({"complete":false,"elapsed_seconds":start.elapsed().as_secs(),"census":census});
				save(&args.output_dir, "progress.json", &summary)?;
				eprintln!(
					"size census: {} records, {} region18, {}s",
					census.whole_galaxy.records,
					census.region18.records,
					start.elapsed().as_secs()
				);
				next = start.elapsed() + Duration::from_secs(60);
			}
			Ok(())
		},
	);
	let decompressed_bytes = decoded.bytes;
	drop(decoded);
	drop(buffered);
	let digest = format!("{:x}", compressed.hash.clone().finalize());
	let unchanged = identity(&compressed.inner.metadata()?) == initial
		&& identity(&std::fs::metadata(&args.source)?) == initial;
	let verified = result.is_ok()
		&& unchanged
		&& compressed.bytes == args.expected_length
		&& digest == artifact;
	let report = json!({
		"version":"galaxy-size-census-v1", "complete":verified,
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
	ensure!(verified, "source changed or artifact hash/length mismatch");
	println!("{}", serde_json::to_string(&report)?);
	Ok(())
}
fn main() -> Result<()> {
	run(Args::parse())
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
		let raw = json!({"id64":1,"name":"Generated","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01T00:00:00Z","bodies":[{"bodyId":0,"name":"Generated body","updateTime":"2026-11-01T00:00:00Z","extra":0.000007}]});
		let n = serde_json::to_vec(&raw)?.len() as u64;
		census.record(
			parser::RecordMetadata {
				ordinal: 1,
				original_object_bytes: n,
				original_object_sha256: "1".repeat(64),
			},
			raw,
			&"2".repeat(64),
		)?;
		assert_eq!(census.whole_galaxy.records, 1);
		assert_eq!(census.whole_galaxy.index_accepted, 1);
		assert_eq!(census.region18.records, 1);
		assert_eq!(census.detail_codec_accepted, 1);
		assert!(census.region18_single_system_packed_wire.serialized_utf8 > 0);
		let raw = json!({"id64":2,"name":"Generated","coords":{"x":0,"y":0,"z":0},"bodies":[{"name":"No identity"}]});
		census.record(
			parser::RecordMetadata {
				ordinal: 2,
				original_object_bytes: 100,
				original_object_sha256: "3".repeat(64),
			},
			raw,
			&"2".repeat(64),
		)?;
		assert_eq!(census.detail_adapter_refused, 1);
		assert_eq!(census.detail_adapter_refused_source_bytes, 100);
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
			};
			run(args("valid", format!("{:x}", Sha256::digest(&bytes))))?;
			let report: Value =
				serde_json::from_slice(&std::fs::read(root.join("valid/report.json"))?)?;
			assert_eq!(report["complete"], true);
			assert_eq!(report["census"]["region18"]["records"], 1);
			assert!(run(args("wrong-hash", "0".repeat(64))).is_err());
			let report: Value =
				serde_json::from_slice(&std::fs::read(root.join("wrong-hash/report.json"))?)?;
			assert_eq!(report["complete"], false);
			// Truncation must never produce a successful population census.
			std::fs::write(&source, &bytes[..bytes.len() - 5])?;
			let mut truncated = args("truncated", "0".repeat(64));
			truncated.expected_length -= 5;
			assert!(run(truncated).is_err());
			Ok(())
		})();
		std::fs::remove_dir_all(root)?;
		result
	}
}
