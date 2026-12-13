use crate::parser;
use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use edda_galaxy::tiered::{SPANSH_TRANSFORMATION, spansh_directory_with_raw_digest};
use edda_galaxy_contract::{CLASSIFIER, VERSION, World, contract_fingerprint, region};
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

#[path = "preflight_sampling.rs"]
mod sampling;

const MAX_REPORT: usize = 16 * 1024 * 1024;
const SUMMARY_RESERVE: usize = 64 * 1024;
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SamplePolicy {
	None,
	/// Lowest complete-record SHA ranks over the whole pass; size exclusions apply.
	HashRanked,
	/// Diagnostic only: first selected records in source order, explicitly biased.
	FirstSelected,
}
#[derive(Debug, Parser)]
#[command(about = "Bounded read-only gzip JSON-array preflight; never imports")]
pub struct Args {
	#[arg(long)]
	pub source: PathBuf,
	#[arg(long)]
	pub expected_length: u64,
	#[arg(long)]
	pub expected_sha256: String,
	#[arg(long)]
	pub report: PathBuf,
	#[arg(long)]
	pub report_bound: usize,
	#[arg(long)]
	pub record_bound: usize,
	#[arg(long, value_enum)]
	pub sample_policy: SamplePolicy,
	#[arg(long)]
	pub max_samples: usize,
	#[arg(long)]
	pub sample_byte_bound: usize,
	/// Separate narrow-header allowance, inside the same total report ceiling.
	#[arg(long, default_value_t = 0)]
	pub index_max_samples: usize,
	#[arg(long, default_value_t = 0)]
	pub index_sample_byte_bound: usize,
	#[arg(long, default_value_t = 30)]
	pub progress_seconds: u64,
	#[arg(long, default_value_t = 1_000_000)]
	pub progress_records: u64,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Identity {
	device: u64,
	inode: u64,
	links: u64,
	logical_bytes: u64,
	allocated_bytes: u64,
	mtime: (i64, i64),
	ctime: (i64, i64),
}
fn identity(m: &std::fs::Metadata) -> Identity {
	Identity {
		device: m.dev(),
		inode: m.ino(),
		links: m.nlink(),
		logical_bytes: m.len(),
		allocated_bytes: m.blocks().saturating_mul(512),
		mtime: (m.mtime(), m.mtime_nsec()),
		ctime: (m.ctime(), m.ctime_nsec()),
	}
}
struct Meter<R> {
	inner: R,
	bytes: u64,
	hash: Sha256,
	hash_enabled: bool,
}
impl<R> Meter<R> {
	fn new(inner: R) -> Self {
		Self {
			inner,
			bytes: 0,
			hash: Sha256::new(),
			hash_enabled: true,
		}
	}
}
impl<R: Read> Read for Meter<R> {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		let n = self.inner.read(buf)?;
		self.bytes += n as u64;
		if self.hash_enabled {
			self.hash.update(&buf[..n]);
		}
		Ok(n)
	}
}
struct Bounded {
	bytes: Vec<u8>,
	max: usize,
}
impl Write for Bounded {
	fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
		if buf.len() > self.max.saturating_sub(self.bytes.len()) {
			return Err(io::Error::other("serialized output bound"));
		}
		self.bytes.extend_from_slice(buf);
		Ok(buf.len())
	}
	fn flush(&mut self) -> io::Result<()> {
		Ok(())
	}
}
fn encoded(value: &impl Serialize, max: usize) -> Result<Vec<u8>> {
	let mut out = Bounded {
		bytes: Vec::new(),
		max,
	};
	serde_json::to_writer(&mut out, value)?;
	Ok(out.bytes)
}
#[derive(Default, Serialize)]
struct Counts {
	scanned: u64,
	selected: u64,
	outside: u64,
	invalid_unlocated: u64,
	index_projection_eligible: u64,
	index_projection_rejected: u64,
	regional_index_eligible_details_unverified: u64,
	outside_unclassified: u64,
	original_object_bytes: u64,
	selected_original_object_bytes: u64,
}

pub fn run(args: &Args) -> Result<()> {
	run_with_hook(args, |_| Ok(()))
}

// Private deterministic fixture seam, never exposed as a CLI operation.
#[expect(
	clippy::too_many_lines,
	reason = "a single scan owns the digest, identity checks, sample bounds and partial report lifecycle"
)]
fn run_with_hook(
	args: &Args,
	before_final_identity: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
	let started = Instant::now();
	ensure!(
		(SUMMARY_RESERVE..=MAX_REPORT).contains(&args.report_bound),
		"report bound must be 65536..=16777216"
	);
	ensure!(
		(1..=64 * 1024 * 1024).contains(&args.record_bound),
		"record bound must be 1..=67108864"
	);
	ensure!(
		args.max_samples <= 128
			&& args.index_max_samples <= 10_000
			&& args
				.sample_byte_bound
				.checked_add(args.index_sample_byte_bound)
				.is_some_and(|n| n <= args.report_bound - SUMMARY_RESERVE),
		"sample bounds exceed report allowance"
	);
	ensure!(
		!matches!(args.sample_policy, SamplePolicy::None) || args.max_samples == 0,
		"none policy requires max-samples 0"
	);
	ensure!(
		args.expected_sha256.len() == 64
			&& args.expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
		"expected SHA256 must be 64 hex digits"
	);
	ensure!(
		args.progress_seconds > 0 && args.progress_records > 0,
		"positive progress intervals required"
	);
	// Open an existing regular source before creating output, including when paths alias.
	let file = File::open(&args.source).context("open existing source")?;
	ensure!(file.metadata()?.is_file(), "source must be a regular file");
	// Reserve evidence destination before reading any source. Never overwrite it.
	let mut output = OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&args.report)
		.context("create new report (existing destinations refused)")?;
	let mut report = json!({
		"report_version":"galaxy-preflight-v2", "parser":parser::VERSION,
		"classifier":CLASSIFIER,"transformation":SPANSH_TRANSFORMATION,"contract":VERSION,
		"contract_fingerprint":contract_fingerprint()?, "world":"live",
		"index_scope":"dump-wide", "detail_selection":"region-18",
		"duplicates":"unverified; no uniqueness state retained", "database_coverage":"not measured or published",
		"original_bytes_definition":"object opening brace through closing brace, including internal whitespace; excluding array separators and surrounding whitespace",
		"decompressed_bytes_definition":"bytes delivered by gzip decoder, including framing/whitespace; prefix only on failure",
		"source":args.source, "expected_length":args.expected_length,
		"expected_sha256":args.expected_sha256.to_ascii_lowercase(),
		"record_bound":args.record_bound,"report_bound":args.report_bound,
		"sample_policy":format!("{:?}",args.sample_policy),
		"sampling_limits":"fixed encoded slots; size/zero-allowance exclusions precede SHA ranking; neither representativeness nor capacity established; first-selected is biased diagnostic only",
		"raw_sample_encoding":"exact original object bytes as UTF-8 JSON string; no reserialization of source object",
		"index_sample_policy":"whole-pass bottom-k complete original-record SHA; minimal source headers only",
		"index_max_samples":args.index_max_samples,"index_sample_byte_bound":args.index_sample_byte_bound,
		"max_samples":args.max_samples,"sample_byte_bound":args.sample_byte_bound,
		"parser_eof":false,"gzip_eof":false,"compressed_eof":false,"identity_verified":false,
		"samples":[],"index_samples":[],"exception_examples":[],"exception_examples_omitted":0,
		"validation_scope":"strict JSON and directory only; body/station/commerce conversion unverified",
		"accounting":"scanned = selected + outside + invalid_unlocated; outside_unclassified is a subset of outside; scanned = index_projection_eligible + index_projection_rejected; selected_original_object_bytes counts XYZ-region18 regardless of header validity; counts are records, not unique systems",
	});
	let mut counts = Counts::default();
	let expected_sha256 = args.expected_sha256.to_ascii_lowercase();
	let mut samples =
		sampling::Sampler::new(args.sample_policy, args.max_samples, args.sample_byte_bound);
	let mut index_samples = sampling::Sampler::new(
		SamplePolicy::HashRanked,
		args.index_max_samples,
		args.index_sample_byte_bound,
	);
	let mut progress = Vec::<Value>::new();
	let mut next_progress = Duration::from_secs(args.progress_seconds);
	let result = (|| -> Result<()> {
		let initial = identity(&file.metadata()?);
		report["initial_identity"] = serde_json::to_value(&initial)?;
		ensure!(
			initial.logical_bytes == args.expected_length,
			"initial source length mismatch"
		);
		let mut compressed = Meter::new(file);
		let mut buffered = BufReader::new(&mut compressed);
		let mut decoder = flate2::bufread::MultiGzDecoder::new(&mut buffered);
		let mut decompressed = Meter::new(&mut decoder);
		decompressed.hash_enabled = false;
		let parsed = parser::array_with_raw_record(
			&mut BufReader::new(&mut decompressed),
			args.record_bound,
			|meta, raw, raw_bytes| {
				counts.scanned += 1;
				counts.original_object_bytes += meta.original_object_bytes;
				// Actual numeric XYZ, independent of identity/name/time projection.
				let position = serde_json::from_value::<edda_galaxy_contract::PositionLy>(
					raw["coords"].clone(),
				)
				.ok()
				.filter(|p| edda_galaxy_contract::ticks(*p).is_ok());
				let selected = match position {
					None => {
						counts.invalid_unlocated += 1;
						false
					}
					Some(p) => match region(p) {
						Some(18) => {
							counts.selected += 1;
							counts.selected_original_object_bytes += meta.original_object_bytes;
							true
						}
						other => {
							counts.outside += 1;
							if other.is_none() {
								counts.outside_unclassified += 1;
							}
							false
						}
					},
				};
				let projection = spansh_directory_with_raw_digest(
					&raw,
					World::Live,
					Some(&expected_sha256),
					&meta.original_object_sha256,
				);
				if projection.is_err() {
					counts.index_projection_rejected += 1;
					if report["exception_examples"].as_array().unwrap().len() < 128 {
						report["exception_examples"].as_array_mut().unwrap().push(json!({"record":meta,"reason":"directory projection rejected; detail conversion unverified"}));
					} else {
						report["exception_examples_omitted"] =
							json!(report["exception_examples_omitted"].as_u64().unwrap() + 1);
					}
				} else {
					counts.index_projection_eligible += 1;
					if selected {
						counts.regional_index_eligible_details_unverified += 1;
					}
					// Preserve only relevant original field-clock overrides.
					let header_size = ["id64", "name", "coords", "date"]
						.iter()
						.filter_map(|key| raw[*key].as_str())
						.map(str::len)
						.sum::<usize>();
					index_samples.offer(&meta, header_size, || {
						let mut header = serde_json::Map::new();
						for field in ["id64", "name", "coords", "date"] {
							if let Some(value) = raw.get(field) {
								header.insert(field.into(), value.clone());
							}
						}
						let clocks: serde_json::Map<String, Value> = ["name", "coords"]
							.iter()
							.filter_map(|field| {
								raw["timestamps"]
									.get(*field)
									.map(|v| ((*field).into(), v.clone()))
							})
							.collect();
						if !clocks.is_empty() {
							header.insert("timestamps".into(), clocks.into());
						}
						json!({"record":meta,"source_header":header})
					});
				}
				if selected && !matches!(args.sample_policy, SamplePolicy::None) {
					samples.offer(&meta, raw_bytes.len(), || json!({"record":meta,"raw_record_utf8":std::str::from_utf8(raw_bytes).expect("strict JSON UTF8")}));
				}
				let elapsed = started.elapsed();
				if progress.len() < 32
					&& (elapsed >= next_progress || counts.scanned % args.progress_records == 0)
				{
					let point = json!({"elapsed_millis":u64::try_from(elapsed.as_millis())?,"scanned":counts.scanned,"original_object_bytes":counts.original_object_bytes});
					eprintln!("galaxy-preflight progress {point}");
					progress.push(point);
					next_progress =
						elapsed.saturating_add(Duration::from_secs(args.progress_seconds));
				}
				Ok(())
			},
		);
		report["decompressed_bytes"] = json!(decompressed.bytes);
		report["parser_eof"] = json!(parsed.is_ok());
		let parsed_ok = parsed.is_ok();
		// The strict parser reads decoded EOF, which validates the gzip CRC/trailer.
		report["gzip_eof"] = json!(parsed_ok);
		drop(decoder);
		// MultiGzDecoder validates all member trailers and consumes compressed EOF.
		report["compressed_eof"] = json!(parsed_ok);
		drop(buffered);
		report["compressed_bytes_read"] = json!(compressed.bytes);
		report["compressed_sha256_of_read_bytes"] =
			json!(format!("{:x}", compressed.hash.clone().finalize()));
		before_final_identity(&args.source)?;
		let final_fd = identity(&compressed.inner.metadata()?);
		let final_path = identity(&std::fs::metadata(&args.source)?);
		report["final_descriptor_identity"] = serde_json::to_value(&final_fd)?;
		report["final_path_identity"] = serde_json::to_value(&final_path)?;
		let stable = initial == final_fd && initial == final_path;
		report["identity_verified"] = json!(stable);
		parsed?;
		ensure!(stable, "source identity changed during scan");
		ensure!(
			compressed.bytes == args.expected_length,
			"compressed length mismatch"
		);
		ensure!(
			format!("{:x}", compressed.hash.finalize())
				== args.expected_sha256.to_ascii_lowercase(),
			"compressed SHA256 mismatch"
		);
		Ok(())
	})();
	report["counts"] = serde_json::to_value(counts)?;
	report["samples"] = json!(samples.values());
	report["whole_sampling"] = json!(samples.stats);
	report["index_samples"] = json!(index_samples.values());
	report["index_sampling"] = json!(index_samples.stats);
	report["elapsed_millis"] = json!(u64::try_from(started.elapsed().as_millis())?);
	report["progress"] = json!(progress);
	report["progress_limits"] = json!({"max_snapshots_and_stderr_lines":32,"seconds":args.progress_seconds,"records":args.progress_records});
	report["integrity_verified"] = json!(result.is_ok());
	report["sampling_scope"] = json!(if result.is_ok() {
		"complete verified artifact traversal"
	} else {
		"scanned prefix; artifact integrity incomplete"
	});
	// Errors are library-controlled; truncate to preserve the summary reserve.
	if let Err(ref error) = result {
		report["failure"] = json!(format!("{error:#}").chars().take(2048).collect::<String>());
	}
	let bytes = encoded(&report, args.report_bound)?;
	output.write_all(&bytes)?;
	output.sync_all()?;
	result
}

#[cfg(test)]
#[path = "preflight_tests.rs"]
mod tests;
