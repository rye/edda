//! Commands that turn public data into extracts, and bring them into the material catalog.
//!
//! The *material catalog* is the database schema `edda_catalog`, with the bodies and raw
//! materials of a chosen part of the galaxy. This crate reads the files of two public
//! providers, Spansh and EDSM. The large schema `galaxy` is filled by other programs. The
//! documentation of the program `eddington` explains both stores.
//!
//! # The commands
//!
//! The program `eddington` calls one function per command, with the whole command line:
//!
//! | Command | Function | What it does |
//! | --- | --- | --- |
//! | `import` | [`run_cli`] | Reads a local Spansh dump, or the answers of EDSM for one system, and writes an extract of the systems around a place |
//! | `region-prepare` | [`prepare_region_cli`] | Downloads a few systems from EDSM, and writes one extract for each |
//! | `import-work` | [`import_work::run_cli`] | Registers extracts, queues jobs, and runs the jobs that merge them into the catalog |
//! | `broad-scan` | [`broad::run_cli`] | Reads one Spansh dump of up to 1 GiB, and merges it into the catalog part by part |
//!
//! Each function parses its arguments and does the work. For wrong arguments, or `--help`, it
//! prints a text and ends the process.
//!
//! A Spansh dump is a JSON array of systems, plain or gzip, such as `galaxy_1day.json.gz`. From
//! EDSM, `import` reads the answer of `/api-system-v1/bodies`, and with `--public-system` the
//! one of `/api-v1/system` for the same system.
//!
//! # From a file to the catalog
//!
//! 1. `import` or `region-prepare` writes a *prepared extract*: a directory in the format of
//!    [`edd_prepared_source`]. The directory appears at its final place only when it is
//!    complete.
//! 2. `import-work register` makes the extract known. It accepts at most 64 systems per
//!    extract, and each needs an address. `import` can write others.
//! 3. `import-work enqueue` asks for systems, and `import-work work` merges them. See
//!    [`edd_ingestion`], which does this part. A job needs one extract that has all its
//!    systems, so after `region-prepare` ask for one system per job.
//!
//! `broad-scan` needs none of these steps.
//!
//! # What goes on after an interruption
//!
//! `import` and `region-prepare` start over. The jobs of `import-work` are tried again as a
//! whole. Only `broad-scan` keeps what it has merged, with `--resume-run`, but it reads the
//! file from its start again.
//!
//! # What a person has to provide
//!
//! - The files. Only `region-prepare` downloads something, and only when a person runs it. No
//!   program looks at the waiting jobs and gets the data for them.
//! - A PostgreSQL database for this purpose, named by `--database`. The other connection
//!   settings are those of `libpq` in the environment, such as `PGHOST` and `PGUSER`.
//! - A resource policy and a recent measurement. The commands that write or register files
//!   reserve room under them, and refuse to work without, except with a flag for development.
//!   See [`acquisition`].
mod output_writer;
mod preparation;
mod publication;
use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use edd_domain::PositionLy;
use edd_sources::{AdapterKind, DEFAULT_MAX_RECORD_BYTES, QuarantineLimits};
use preparation::prepare_extract;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
};

pub mod acquisition;
pub mod broad;
pub mod import_work;
mod region;
pub use region::prepare_region_cli;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Source {
	Spansh,
	Edsm,
}
impl Source {
	fn adapter(self) -> AdapterKind {
		match self {
			Self::Spansh => AdapterKind::SpanshSystemArray,
			Self::Edsm => AdapterKind::EdsmSystemBodyPair,
		}
	}
}

#[derive(clap::Args)]
struct Args {
	/// Which provider the file is from.
	#[arg(long, value_enum)]
	source: Source,
	/// Spansh file with systems (JSON, plain or gzip), or a response of the EDSM bodies API.
	#[arg(long)]
	input: PathBuf,
	/// The EDSM response with the name and position of the same system. Required for EDSM.
	#[arg(long)]
	public_system: Option<PathBuf>,
	/// JSON file with the center: {x,y,z}, an EDSM system response, or saved commander
	/// context.
	#[arg(long)]
	center_file: PathBuf,
	/// Select the systems within this distance of the center, in light-years.
	#[arg(long, default_value_t = 150.0, allow_hyphen_values = true)]
	radius_ly: f64,
	/// New directory for the extract. An existing one is refused.
	#[arg(long)]
	output_dir: PathBuf,
	/// Text for the manifest that says what the file is.
	#[arg(long, default_value = "sample")]
	source_label: String,
	/// Largest record in the source in bytes, up to 256 MiB.
	#[arg(long, default_value_t = DEFAULT_MAX_RECORD_BYTES)]
	max_record_bytes: usize,
	/// Largest size of the extract in bytes. The resource reservation can lower it.
	#[arg(long, default_value_t = 128*1024*1024)]
	max_output_bytes: u64,
	/// Fail if the source has more records than this.
	#[arg(long, default_value_t = 100_000_000)]
	max_systems: u64,
}

#[derive(Parser)]
#[command(
	about = "Select the systems near a point from a local Spansh or EDSM file, and write them as an extract. It downloads nothing, and does not change the catalog"
)]
struct Cli {
	/// Database with the resource policy.
	#[arg(long, default_value = "edda-dev")]
	database: String,
	#[command(flatten)]
	resources: acquisition::ResourceOptions,
	#[command(flatten)]
	extract: Args,
	/// Leave out Spansh records with invalid values instead of failing, and list them in the
	/// extract.
	#[arg(long)]
	quarantine_complete_records: bool,
	/// Fail if more records than this would be left out, from 1 to 1,024.
	#[arg(long, default_value_t = 128)]
	max_quarantined_records: u32,
	/// Fail if the list of these records gets larger than this many bytes, up to 1 MiB.
	#[arg(long, default_value_t = 1048576)]
	max_quarantine_bytes: u64,
}

struct HashReader<'a, R> {
	inner: R,
	hash: Sha256,
	bytes: u64,
	guard: Option<&'a edd_ingestion::AcquisitionReservation>,
}
impl<'a, R> HashReader<'a, R> {
	fn new(inner: R, guard: Option<&'a edd_ingestion::AcquisitionReservation>) -> Self {
		Self {
			inner,
			hash: Sha256::new(),
			bytes: 0,
			guard,
		}
	}
}
impl<R: Read> Read for HashReader<'_, R> {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		acquisition::check(self.guard).map_err(std::io::Error::other)?;
		let n = self.inner.read(buf)?;
		acquisition::check(self.guard).map_err(std::io::Error::other)?;
		self.hash.update(&buf[..n]);
		self.bytes += n as u64;
		Ok(n)
	}
}
fn bounded_json(path: &Path, max: usize) -> Result<(Value, String)> {
	let mut bytes = Vec::new();
	File::open(path)
		.and_then(|file| file.take(max as u64 + 1).read_to_end(&mut bytes))
		.with_context(|| format!("cannot read {}", path.display()))?;
	ensure!(
		bytes.len() <= max,
		"{} is larger than {max} bytes",
		path.display()
	);
	Ok((
		serde_json::from_slice(&bytes)
			.with_context(|| format!("{} is not valid JSON", path.display()))?,
		format!("{:x}", Sha256::digest(&bytes)),
	))
}
fn center(v: &Value) -> Result<PositionLy> {
	if let Some(location) = v.get("confirmed_location") {
		let p = location
			.get("star_pos_ly")
			.and_then(Value::as_array)
			.context("confirmed center unavailable")?;
		ensure!(p.len() == 3, "invalid commander position");
		return PositionLy {
			x: p[0].as_f64().context("invalid center x")?,
			y: p[1].as_f64().context("invalid center y")?,
			z: p[2].as_f64().context("invalid center z")?,
		}
		.validate();
	}
	let v = v.get("coords").unwrap_or(v);
	serde_json::from_value::<PositionLy>(v.clone())?.validate()
}
fn validate_args(args: &Args) -> Result<()> {
	ensure!(
		args.radius_ly.is_finite() && args.radius_ly >= 0.0,
		"--radius-ly must be 0 or more"
	);
	ensure!(
		args.max_record_bytes > 0 && args.max_record_bytes <= 256 * 1024 * 1024,
		"--max-record-bytes must be from 1 to 268435456 (256 MiB)"
	);
	ensure!(
		args.max_output_bytes > 0 && args.max_systems > 0,
		"--max-output-bytes and --max-systems must be at least 1"
	);
	if matches!(args.source, Source::Edsm) {
		ensure!(
			args.public_system.is_some(),
			"EDSM requires --public-system"
		);
	}
	Ok(())
}
#[cfg(test)]
fn run(args: &Args) -> Result<()> {
	prepare_extract(args, None, None, 0, None)?.publish(None)
}
/// Runs `eddington import`: writes an extract of a local source file.
///
/// It selects the systems within a radius around a center. Systems without a position are
/// counted, but not selected. It downloads nothing, and uses the database only for the
/// reservation. If it fails, the reservation stays. See [`acquisition::begin`].
///
/// `input` is the whole command line, with the name of the program first.
///
/// # Errors
///
/// Returns an error if an argument is out of its range, the reservation is refused or runs
/// out, the source is not valid, the extract gets too large, or the output exists.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let Cli {
		database,
		resources,
		mut extract,
		quarantine_complete_records,
		max_quarantined_records,
		max_quarantine_bytes,
	} = Cli::parse_from(input);
	validate_args(&extract)?;
	let quarantine = if quarantine_complete_records {
		ensure!(
			matches!(extract.source, Source::Spansh)
				&& (1..=1024).contains(&max_quarantined_records)
				&& (1..=1_048_576).contains(&max_quarantine_bytes),
			"--quarantine-complete-records works only with --source spansh, with --max-quarantined-records from 1 to 1024 and --max-quarantine-bytes from 1 to 1048576"
		);
		Some(QuarantineLimits {
			max_records: max_quarantined_records,
			max_diagnostic_bytes: max_quarantine_bytes,
		})
	} else {
		None
	};
	if resources.allow_unmeasured_resources_for_development {
		acquisition::warn_unmeasured();
		return prepare_extract(&extract, None, None, 0, quarantine)?.publish(None);
	}
	let mut db = acquisition::connect(&database).await?;
	let guard = acquisition::begin(&mut db, &resources, &extract.output_dir).await?;
	extract.output_dir = guard.source_target().into();
	extract.max_output_bytes = extract.max_output_bytes.min(resources.resource_bytes);
	let prepared = prepare_extract(
		&extract,
		Some(&guard),
		Some(guard.staging_target().into()),
		0,
		quarantine,
	)?;
	edd_ingestion::validate_acquisition(&mut db, &guard).await?;
	prepared.publish(Some(&guard))?;
	edd_ingestion::finish_acquisition(&mut db, guard).await?;
	Ok(())
}

/// Reuse the bounded parser and atomic extract writer for acquired public pairs.
fn extract_edsm(
	input: PathBuf,
	public_system: PathBuf,
	center_file: PathBuf,
	radius_ly: f64,
	output_dir: PathBuf,
	source_label: String,
	control: Option<(&edd_ingestion::AcquisitionReservation, u64)>,
) -> Result<()> {
	let guard = control.map(|(guard, _)| guard);
	prepare_extract(
		&Args {
			source: Source::Edsm,
			input,
			public_system: Some(public_system),
			center_file,
			radius_ly,
			output_dir,
			source_label,
			max_record_bytes: DEFAULT_MAX_RECORD_BYTES,
			max_output_bytes: 128 * 1024 * 1024,
			max_systems: 1,
		},
		guard,
		None,
		control.map_or(0, |(_, offset)| offset),
		None,
	)?
	.publish(guard)
}

#[cfg(test)]
mod tests {
	use super::*;
	use flate2::{Compression, write::GzEncoder};
	use serde_json::json;
	use std::{fs, io::Write};
	use uuid::Uuid;
	struct Temp(PathBuf);
	impl Temp {
		fn new() -> Self {
			let p = std::env::temp_dir().join(format!("edd-extract-test-{}", Uuid::new_v4()));
			fs::create_dir_all(&p).unwrap();
			Self(p)
		}
	}
	impl Drop for Temp {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}
	fn args(t: &Temp) -> Args {
		fs::write(t.0.join("center.json"), br#"{"x":-25,"y":-50,"z":-75}"#).unwrap();
		Args {
			source: Source::Spansh,
			input: t.0.join("input.json.gz"),
			public_system: None,
			center_file: t.0.join("center.json"),
			radius_ly: 150.0,
			output_dir: t.0.join("extract"),
			source_label: "test fixture".into(),
			max_record_bytes: 4096,
			max_output_bytes: 1024 * 1024,
			max_systems: 100,
		}
	}
	fn fixture() -> Vec<u8> {
		serde_json::to_vec(&json!([
			{"id64":3,"name":"outside","coords":{"x":-25,"y":-50,"z":75.001}},
			{
				"id64":18_446_744_073_709_551_615_u64,
				"name":"boundary",
				"coords":{"x":-25,"y":-50,"z":75},
				"bodies":[{"name":"planet","bodyId":1,"materials":{"Polonium":1.1}}]
			},
			{"id64":4,"name":"unlocated"},
			{"id64":1,"name":"center","coords":{"x":-25,"y":-50,"z":-75},"bodies":[]}
		]))
		.unwrap()
	}
	fn gzip_file(path: &Path, bytes: &[u8]) {
		let mut gz = GzEncoder::new(File::create(path).unwrap(), Compression::fast());
		gz.write_all(bytes).unwrap();
		gz.finish().unwrap();
	}
	#[test]
	fn gzip_extract_selects_exact_sphere_with_negative_coordinates_and_preserves_id() {
		let t = Temp::new();
		let args = args(&t);
		gzip_file(&args.input, &fixture());
		run(&args).unwrap();
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			assert_eq!(
				fs::metadata(t.0.join("extract"))
					.unwrap()
					.permissions()
					.mode()
					& 0o077,
				0,
				"private selection manifest was published with group/other access"
			);
		}
		let manifest: Value =
			serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap()).unwrap();
		assert_eq!(manifest["systems_scanned"], 4);
		assert_eq!(manifest["systems_selected"], 2);
		assert_eq!(manifest["systems_unlocated"], 1);
		assert_eq!(manifest["coverage"]["status"], "partial");
		assert_eq!(manifest["gzip_integrity_checked"], true);
		assert_eq!(manifest["normalizer_revision"], 4);
		assert_eq!(manifest["source_capabilities"]["mapping_revision"], 4);
		assert_eq!(
			manifest["source_capabilities"]["complete_baseline"],
			"not_established"
		);
		assert_eq!(manifest["source_container"]["gzip_trailer_checked"], true);
		let text = fs::read_to_string(t.0.join("extract/systems.jsonl")).unwrap();
		let results = text
			.lines()
			.map(|l| serde_json::from_str::<Value>(l).unwrap())
			.collect::<Vec<_>>();
		assert_eq!(results[0]["distance_ly"], 150.0);
		assert_eq!(
			results[0]["system"]["system_address"],
			"18446744073709551615"
		);
		assert_eq!(
			results[0]["system"]["bodies"][0]["material_percent"]["polonium"],
			1.1
		);
	}
	#[test]
	fn a_quarantined_record_is_counted_and_hashed_apart_from_the_output() {
		let t = Temp::new();
		let args = args(&t);
		let mut records: Vec<Value> = serde_json::from_slice(&fixture()).unwrap();
		records.insert(1, json!({"id64": 9, "name": 7}));
		gzip_file(&args.input, &serde_json::to_vec(&records).unwrap());
		let limits = QuarantineLimits {
			max_records: 1,
			max_diagnostic_bytes: 4096,
		};
		prepare_extract(&args, None, None, 0, Some(limits))
			.unwrap()
			.publish(None)
			.unwrap();
		let read = |name: &str| fs::read(t.0.join("extract").join(name)).unwrap();
		let manifest: Value = serde_json::from_slice(&read("manifest.json")).unwrap();
		for (field, expected) in [
			("systems_scanned", 5),
			("systems_accepted", 4),
			("quarantined_records", 1),
			("systems_located", 3),
			("systems_unlocated", 2),
			("systems_selected", 2),
			("bodies_selected", 1),
		] {
			assert_eq!(manifest[field], expected, "{field}");
		}
		let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
		let (output, diagnostics) = (read("systems.jsonl"), read("quarantine.jsonl"));
		assert_eq!(manifest["output_bytes"], output.len());
		assert_eq!(manifest["output_sha256"], digest(&output));
		assert_eq!(manifest["quarantine"]["bytes"], diagnostics.len());
		assert_eq!(manifest["quarantine"]["sha256"], digest(&diagnostics));
	}
	#[test]
	fn truncated_gzip_and_output_budget_never_publish_an_extract() {
		let t = Temp::new();
		let a = args(&t);
		gzip_file(&a.input, &fixture());
		let mut bytes = fs::read(&a.input).unwrap();
		bytes.truncate(bytes.len() - 8);
		fs::write(&a.input, bytes).unwrap();
		let error = run(&a).unwrap_err();
		assert_eq!(
			error
				.downcast_ref::<edd_sources::SourceFailure>()
				.unwrap()
				.code,
			edd_sources::SourceFailureCode::TruncatedStream
		);
		assert!(!t.0.join("extract").exists());
		let mut a = args(&t);
		gzip_file(&a.input, &fixture());
		a.max_output_bytes = 1;
		assert!(run(&a).is_err());
		assert!(!t.0.join("extract").exists());
		assert!(!fs::read_dir(&t.0).unwrap().any(|p| {
			p.unwrap()
				.file_name()
				.to_string_lossy()
				.starts_with(".edd-extract-")
		}));
	}
	#[test]
	fn edsm_wrapper_uses_public_coordinates_and_keeps_unknown_fields_unknown() {
		let t = Temp::new();
		let mut a = args(&t);
		a.source = Source::Edsm;
		a.public_system = Some(t.0.join("public.json"));
		fs::write(
			a.public_system.as_ref().unwrap(),
			br#"{"id64":5,"name":"s","coords":{"x":-25,"y":-50,"z":-75}}"#,
		)
		.unwrap();
		fs::write(
			&a.input,
			br#"{"id64":5,"name":"s","bodies":[{"name":"s 1","distanceToArrival":42.5}]}"#,
		)
		.unwrap();
		run(&a).unwrap();
		let text = fs::read_to_string(t.0.join("extract/systems.jsonl")).unwrap();
		let row: Value = serde_json::from_str(text.trim()).unwrap();
		assert_eq!(row["distance_ly"].as_f64(), Some(0.0));
		assert!(row["system"]["bodies"][0]["landable"].is_null());
		assert_eq!(row["system"]["bodies"][0]["arrival_distance_ls"], 42.5);
		assert!(row["system"]["observed_at"].is_null());
		let manifest: Value =
			serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap()).unwrap();
		assert_eq!(manifest["normalizer_revision"], 5);
		assert_eq!(
			manifest["source_capabilities"]["input_scope"],
			"point_observations"
		);
		assert_eq!(manifest["source_container"]["gzip_trailer_checked"], false);
	}
	#[test]
	fn duplicate_raw_fields_abort_extract_without_publishing_or_resynchronizing() {
		const COORDINATES: &str = r#""name":"s","coords":{"x":-25,"y":-50,"z":-75}"#;
		let same_system_twice =
			format!(r#"[{{"id64":1,{COORDINATES}}},{{"name":"ambiguous","id64":-1,"id64":2}}]"#);
		let bodies = r#"{"id64":5,"name":"s","bodies":[]}"#;
		let same_address_twice = format!(r#"{{"id64":-1,"id64":5,{COORDINATES}}}"#);
		let same_material_twice = r#"{"id64":5,"name":"s","bodies":[
			{"name":"s 1","materials":{"Polonium":101,"Polonium":1.1}}
		]}"#;
		let public = format!(r#"{{"id64":5,{COORDINATES}}}"#);
		for (source, raw, public) in [
			(Source::Spansh, same_system_twice.as_str(), None),
			(Source::Edsm, bodies, Some(same_address_twice)),
			(Source::Edsm, same_material_twice, Some(public)),
		] {
			let t = Temp::new();
			let mut a = args(&t);
			a.source = source;
			fs::write(&a.input, raw).unwrap();
			if let Some(public) = public {
				let path = t.0.join("public.json");
				fs::write(&path, public).unwrap();
				a.public_system = Some(path);
			}
			let error = run(&a).unwrap_err();
			assert_eq!(
				error
					.downcast_ref::<edd_sources::SourceFailure>()
					.unwrap()
					.reason,
				edd_sources::FailureReason::DuplicateObjectKey
			);
			assert!(!t.0.join("extract").exists());
			assert!(!fs::read_dir(&t.0).unwrap().any(|entry| {
				let name = entry.unwrap().file_name();
				name.to_string_lossy().starts_with(".edd-extract-")
			}));
			assert_eq!(fs::read(t.0.join("input.json.gz")).unwrap(), raw.as_bytes());
		}
	}
	#[test]
	#[expect(
		clippy::too_many_lines,
		reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
	)]
	fn quarantine_publication_requires_verified_eof_and_never_hides_budget_failure() {
		let first = r#"{"id64":1,"name":"first","coords":{"x":-25,"y":-50,"z":-75},"bodies":[]}"#;
		let last = r#"{"id64":3,"name":"last","coords":{"x":-25,"y":-50,"z":-75},"bodies":[]}"#;
		let bad = r#"{"id64":2,"name":"PRIVATE-NAME","coords":{"x":"PRIVATE-RAW","y":0,"z":0}}"#;
		let mixed = format!("[{first},{bad},{last}]");
		for (raw, ok, selected) in [
			(mixed.clone(), true, 2),
			(format!("[{bad}]"), true, 0),
			(format!("[{first},{bad},]"), false, 0),
			(format!("[{bad},{bad},{last}]"), false, 0),
		] {
			let t = Temp::new();
			let a = args(&t);
			fs::write(&a.input, raw).unwrap();
			let result = prepare_extract(
				&a,
				None,
				None,
				0,
				Some(QuarantineLimits {
					max_records: 1,
					max_diagnostic_bytes: 16384,
				}),
			)
			.and_then(|prepared| prepared.publish(None));
			assert_eq!(result.is_ok(), ok);
			if ok {
				let manifest: Value =
					serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap())
						.unwrap();
				assert_eq!(manifest["format_version"], 3);
				assert_eq!(manifest["source_scan_complete"], false);
				assert_eq!(manifest["source_eof_verified"], true);
				assert_eq!(manifest["normalization_complete"], false);
				assert_eq!(manifest["systems_selected"], selected);
				assert!(
					!fs::read_to_string(t.0.join("extract/quarantine.jsonl"))
						.unwrap()
						.contains("PRIVATE")
				);
				if selected == 0 {
					edd_prepared_source::PreparedSource::inspect(&t.0.join("extract")).unwrap_err();
				}
			} else {
				assert!(!t.0.join("extract").exists());
			}
			assert!(!fs::read_dir(&t.0).unwrap().any(|entry| {
				entry
					.unwrap()
					.file_name()
					.to_string_lossy()
					.starts_with(".edd-extract-")
			}));
		}
		let t = Temp::new();
		let mut a = args(&t);
		a.max_systems = 1;
		fs::write(&a.input, &mixed).unwrap();
		assert!(
			prepare_extract(
				&a,
				None,
				None,
				0,
				Some(QuarantineLimits {
					max_records: 2,
					max_diagnostic_bytes: 16384
				})
			)
			.is_err()
		);
		assert!(!t.0.join("extract").exists());
		let t = Temp::new();
		let a = args(&t);
		gzip_file(&a.input, mixed.as_bytes());
		let mut compressed = fs::read(&a.input).unwrap();
		compressed.truncate(compressed.len() - 8);
		fs::write(&a.input, compressed).unwrap();
		assert!(
			prepare_extract(
				&a,
				None,
				None,
				0,
				Some(QuarantineLimits {
					max_records: 2,
					max_diagnostic_bytes: 16384
				})
			)
			.is_err()
		);
		assert!(!t.0.join("extract").exists());
		let t = Temp::new();
		let a = args(&t);
		fs::write(&a.input, format!("[{first},{last}]")).unwrap();
		prepare_extract(
			&a,
			None,
			None,
			0,
			Some(QuarantineLimits {
				max_records: 2,
				max_diagnostic_bytes: 16384,
			}),
		)
		.unwrap()
		.publish(None)
		.unwrap();
		assert!(!t.0.join("extract/quarantine.jsonl").exists());
		let manifest: Value =
			serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap()).unwrap();
		assert_eq!(manifest["format_version"], 2);
	}
}
