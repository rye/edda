use crate::parser;
use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use edda_galaxy::tiered::{SPANSH_TRANSFORMATION, spansh_directory};
use edda_galaxy_contract::{CLASSIFIER, VERSION, World, contract_fingerprint, region};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	fs::{File, OpenOptions},
	io::{self, BufReader, Read, Write},
	os::unix::fs::MetadataExt,
	path::PathBuf,
};

const MAX_REPORT: usize = 16 * 1024 * 1024;
const SUMMARY_RESERVE: usize = 64 * 1024;
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SamplePolicy {
	None,
	/// First selected records in source order; explicitly biased, not representative.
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
	exceptions: u64,
	original_object_bytes: u64,
	selected_original_object_bytes: u64,
}

pub fn run(args: Args) -> Result<()> {
	ensure!(
		(SUMMARY_RESERVE..=MAX_REPORT).contains(&args.report_bound),
		"report bound must be 65536..=16777216"
	);
	ensure!(
		(1..=64 * 1024 * 1024).contains(&args.record_bound),
		"record bound must be 1..=67108864"
	);
	ensure!(
		args.max_samples <= 128 && args.sample_byte_bound <= args.report_bound - SUMMARY_RESERVE,
		"sample bounds exceed report allowance"
	);
	ensure!(
		matches!(args.sample_policy, SamplePolicy::FirstSelected) || args.max_samples == 0,
		"none policy requires max-samples 0"
	);
	ensure!(
		args.expected_sha256.len() == 64
			&& args.expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
		"expected SHA256 must be 64 hex digits"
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
		"report_version":"galaxy-preflight-v1", "parser":parser::VERSION,
		"classifier":CLASSIFIER,"transformation":SPANSH_TRANSFORMATION,"contract":VERSION,
		"contract_fingerprint":contract_fingerprint()?, "world":"live",
		"index_scope":"dump-wide", "detail_selection":"region-18",
		"duplicates":"unverified; no uniqueness state retained", "database_coverage":"not measured or published",
		"original_bytes_definition":"object opening brace through closing brace, including internal whitespace; excluding array separators and surrounding whitespace",
		"decompressed_bytes_definition":"bytes delivered by gzip decoder, including framing/whitespace; prefix only on failure",
		"source":args.source, "expected_length":args.expected_length,
		"expected_sha256":args.expected_sha256.to_ascii_lowercase(),
		"record_bound":args.record_bound,"report_bound":args.report_bound,
		"sample_policy":format!("{:?}; source-order biased, not representative",args.sample_policy),
		"max_samples":args.max_samples,"sample_byte_bound":args.sample_byte_bound,
		"parser_eof":false,"gzip_eof":false,"compressed_eof":false,"identity_verified":false,
		"samples":[],"exception_examples":[],"exception_examples_omitted":0,"sample_candidates_omitted_byte_bound":0,
		"validation_scope":"strict JSON and directory only; body/station/commerce conversion unverified",
		"accounting":"scanned = selected + outside + invalid_unlocated + exceptions; all are record counts, not unique systems",
	});
	let mut counts = Counts::default();
	let expected_sha256 = args.expected_sha256.to_ascii_lowercase();
	let mut samples = Vec::<Value>::new();
	let mut sample_bytes = 0;
	let result = (|| -> Result<()> {
		let initial = identity(&file.metadata()?);
		report["initial_identity"] = serde_json::to_value(&initial)?;
		ensure!(
			initial.logical_bytes == args.expected_length,
			"initial source length mismatch"
		);
		let mut compressed = Meter::new(file);
		let mut buffered = BufReader::new(&mut compressed);
		let mut decoder = flate2::bufread::GzDecoder::new(&mut buffered);
		let mut decompressed = Meter::new(&mut decoder);
		decompressed.hash_enabled = false;
		let parsed = parser::array_with_metadata(
			&mut BufReader::new(&mut decompressed),
			args.record_bound,
			|meta, raw| {
				counts.scanned += 1;
				counts.original_object_bytes += meta.original_object_bytes;
				let projection = spansh_directory(&raw, World::Live, Some(&expected_sha256));
				match projection {
					Err(_) => {
						let coords = serde_json::from_value::<edda_galaxy_contract::PositionLy>(
							raw["coords"].clone(),
						);
						if coords.is_err()
							|| coords.is_ok_and(|p| edda_galaxy_contract::ticks(p).is_err())
						{
							counts.invalid_unlocated += 1;
						} else {
							counts.exceptions += 1;
						}
						if samples.len() + report["exception_examples"].as_array().unwrap().len()
							< 128
						{
							report["exception_examples"].as_array_mut().unwrap().push(json!({"record":meta,"reason":"directory projection rejected; no detail validation attempted"}));
						} else {
							report["exception_examples_omitted"] =
								json!(report["exception_examples_omitted"].as_u64().unwrap() + 1);
						}
					}
					Ok((entry, _)) => match region(entry.position_ly) {
						None => {
							counts.invalid_unlocated += 1;
							if samples.len()
								+ report["exception_examples"].as_array().unwrap().len()
								< 128
							{
								report["exception_examples"].as_array_mut().unwrap().push(
									json!({"record":meta,"reason":"pinned classifier returned no region"}),
								);
							} else {
								report["exception_examples_omitted"] = json!(
									report["exception_examples_omitted"].as_u64().unwrap() + 1
								);
							}
						}
						Some(18) => {
							counts.selected += 1;
							counts.selected_original_object_bytes += meta.original_object_bytes;
							if matches!(args.sample_policy, SamplePolicy::FirstSelected)
								&& samples.len() < args.max_samples
								&& samples.len()
									+ report["exception_examples"].as_array().unwrap().len()
									< 128
							{
								let sample = json!({"record":meta,"key":entry.key,"source_json":raw,
								"sample_encoding":"semantic source JSON; original bytes identified by record digest"});
								if let Ok(bytes) = encoded(
									&sample,
									args.sample_byte_bound.saturating_sub(sample_bytes + 1),
								) {
									sample_bytes += bytes.len() + 1;
									samples.push(sample);
								} else {
									report["sample_candidates_omitted_byte_bound"] = json!(
										report["sample_candidates_omitted_byte_bound"]
											.as_u64()
											.unwrap()
											+ 1
									);
								}
							}
						}
						Some(_) => counts.outside += 1,
					},
				}
				Ok(())
			},
		);
		report["decompressed_bytes"] = json!(decompressed.bytes);
		drop(decompressed);
		report["parser_eof"] = json!(parsed.is_ok());
		let parsed_ok = parsed.is_ok();
		// The strict parser reads decoded EOF, which validates the gzip CRC/trailer.
		report["gzip_eof"] = json!(parsed_ok);
		drop(decoder);
		let mut trailing = 0;
		if parsed_ok {
			trailing = io::copy(&mut buffered, &mut io::sink())?;
			report["compressed_eof"] = json!(true);
		}
		drop(buffered);
		report["compressed_bytes_read"] = json!(compressed.bytes);
		report["compressed_sha256_of_read_bytes"] =
			json!(format!("{:x}", compressed.hash.clone().finalize()));
		let final_fd = identity(&compressed.inner.metadata()?);
		let final_path = identity(&std::fs::metadata(&args.source)?);
		report["final_descriptor_identity"] = serde_json::to_value(&final_fd)?;
		report["final_path_identity"] = serde_json::to_value(&final_path)?;
		let stable = initial == final_fd && initial == final_path;
		report["identity_verified"] = json!(stable);
		parsed?;
		ensure!(
			trailing == 0,
			"trailing compressed bytes (including additional gzip members) refused"
		);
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
	report["samples"] = json!(samples);
	report["integrity_verified"] = json!(result.is_ok());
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
