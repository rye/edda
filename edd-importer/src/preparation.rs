//! Bounded source normalization and quarantine diagnostics; publication is separate.
use crate::{
	Args, HashReader, Source, acquisition, bounded_json, center,
	output_writer::OutputWriter,
	publication::{PreparedExtract, Staging},
	validate_args,
};
use anyhow::{Context, Result, ensure};
use edd_domain::PositionLy;
use edd_sources::{
	ContainerEvidence, EdsmPairContext, QuarantineLimits, SourceCapabilities, SourceContainer,
	SourceRecord, StreamFailure, StreamReport, normalizer_revision, read_edsm_pair, stream_spansh,
	stream_spansh_quarantined,
};
use flate2::read::MultiGzDecoder;
use serde_json::{Value, json};
use sha2::Digest;
use std::{
	fs::{self, File, OpenOptions},
	io::{BufRead, BufReader, Read, Write},
	path::{Path, PathBuf},
	time::Instant,
};

const DECODER_BUFFER: usize = 64 * 1024;

/// What a source had besides its systems.
struct Reading {
	gzip: bool,
	sha256: String,
	bytes: u64,
	/// Only if faulty records were allowed.
	report: Option<StreamReport>,
	/// Only for EDSM.
	public_system_sha256: Option<String>,
}

/// Reads the whole source into `writer`.
fn read_source(
	args: &Args,
	guard: Option<&edd_ingestion::AcquisitionReservation>,
	quarantine: Option<QuarantineLimits>,
	writer: &mut OutputWriter<'_>,
) -> Result<Reading> {
	let mut input = HashReader::new(
		File::open(&args.input)
			.with_context(|| format!("cannot open the source file {}", args.input.display()))?,
		guard,
	);
	let mut buffered = BufReader::new(&mut input);
	let gzip = buffered.fill_buf()?.starts_with(&[0x1f, 0x8b]);
	let decoded: Box<dyn Read + '_> = if gzip {
		Box::new(MultiGzDecoder::new(buffered))
	} else {
		Box::new(buffered)
	};
	let mut decoded = BufReader::with_capacity(DECODER_BUFFER, decoded);
	let mut report = None;
	let mut public_system_sha256 = None;
	match (args.source, quarantine) {
		(Source::Spansh, Some(limits)) => {
			report = Some(read_quarantined(args, guard, limits, &mut decoded, writer)?);
		}
		(Source::Spansh, None) => {
			stream_spansh(&mut decoded, args.max_record_bytes, |system| {
				writer.accept(system)
			})?;
		}
		(Source::Edsm, _) => {
			let path = args
				.public_system
				.as_ref()
				.context("EDSM preparation needs the public system file")?;
			let pair = read_edsm_pair(
				&mut HashReader::new(File::open(path)?, guard),
				&mut decoded,
				args.max_record_bytes,
				&EdsmPairContext::default(),
			)?;
			public_system_sha256 = Some(pair.public_system_json_sha256.as_str().to_owned());
			writer.accept(pair.observation)?;
		}
	}
	drop(decoded);
	Ok(Reading {
		gzip,
		sha256: format!("{:x}", input.hash.finalize()),
		bytes: input.bytes,
		report,
		public_system_sha256,
	})
}

/// Sets faulty records aside, up to the limits.
fn read_quarantined(
	args: &Args,
	guard: Option<&edd_ingestion::AcquisitionReservation>,
	limits: QuarantineLimits,
	source: &mut impl BufRead,
	writer: &mut OutputWriter<'_>,
) -> Result<StreamReport> {
	let mut seen = 0;
	stream_spansh_quarantined(
		source,
		args.max_record_bytes,
		&edd_sources::ArtifactContext::default(),
		limits,
		|record| -> Result<()> {
			acquisition::check(guard)?;
			seen += 1;
			ensure!(
				seen <= args.max_systems,
				"the source has more systems than --max-systems allows ({}); no extract was written",
				args.max_systems
			);
			match record {
				SourceRecord::Accepted(system) => writer.accept(system),
				SourceRecord::Quarantined(error) => writer.quarantine(&error, limits),
			}
		},
	)
	.map_err(|failure| match failure {
		StreamFailure::Source(error) => error.into(),
		StreamFailure::Consumer { error, .. } => error,
	})
}

/// Where the extract is centered, and the hash of the file that says so.
struct Center {
	position: PositionLy,
	sha256: String,
}

fn manifest(
	args: &Args,
	center: &Center,
	quarantine: Option<QuarantineLimits>,
	reading: &Reading,
	writer: &OutputWriter<'_>,
	started: Instant,
) -> Value {
	let adapter = args.source.adapter();
	let gzip = reading.gzip;
	let quarantined = reading.report.map_or(0, |report| report.quarantined);
	let scanned = reading.report.map_or(writer.scanned, |report| report.seen);
	let mut manifest = json!({
		"format_version":2,"normalizer_revision":normalizer_revision(adapter),"projection_families":["system","body"],"source":format!("{:?}",args.source).to_ascii_lowercase(),
		"source_capabilities":SourceCapabilities::for_adapter(adapter),
		"source_container":ContainerEvidence{container:if gzip {SourceContainer::Gzip}else{SourceContainer::PlainJson},full_decoded_eof_checked:true,gzip_trailer_checked:gzip,decoder_buffer_bytes:DECODER_BUFFER,max_record_bytes:args.max_record_bytes},
		"source_label":args.source_label,"source_sha256":reading.sha256,
		"source_bytes":reading.bytes,"source_scan_complete":true,"gzip_integrity_checked":gzip,
		"center_ly":center.position,"center_input_sha256":center.sha256,"public_system_sha256":reading.public_system_sha256,
		"radius_ly":args.radius_ly,"systems_scanned":scanned,"systems_located":writer.located,
		"systems_unlocated":scanned-writer.located,"systems_selected":writer.selected,"bodies_selected":writer.bodies,
		"output_bytes":writer.output_bytes,"output_sha256":format!("{:x}",writer.output_hash.clone().finalize()),
		"elapsed_ms":started.elapsed().as_millis(),
		"coverage":{"status":"partial","reason":"input artifact processed; geographic/source completeness not established",
					"empty_result_means":"no matches in supplied artifact; not absence in the galaxy"},
		"limits":{"max_record_bytes":args.max_record_bytes,"max_output_bytes":args.max_output_bytes,"max_systems":args.max_systems}
	});
	if quarantined > 0 {
		manifest["format_version"] = json!(3);
		manifest["source_scan_complete"] = json!(false);
		manifest["source_eof_verified"] = json!(true);
		manifest["normalization_complete"] = json!(false);
		manifest["systems_accepted"] = json!(writer.scanned);
		manifest["quarantined_records"] = json!(quarantined);
		manifest["quarantine"] = json!({"version":1,"bytes":writer.diagnostic_bytes,"sha256":format!("{:x}",writer.diagnostic_hash.clone().finalize())});
		manifest["coverage"]["reason"] =
			json!("source_records_quarantined; input EOF verified but normalization incomplete");
	}
	if let Some(limits) = quarantine {
		manifest["limits"]["max_quarantined_records"] = json!(limits.max_records);
		manifest["limits"]["max_quarantine_bytes"] = json!(limits.max_diagnostic_bytes);
	}
	manifest
}

fn new_file(path: &Path) -> std::io::Result<File> {
	OpenOptions::new().create_new(true).write(true).open(path)
}

/// Creates a file that only its owner may read, where the system has such permissions.
fn new_private_file(path: &Path) -> std::io::Result<File> {
	let mut options = OpenOptions::new();
	options.create_new(true).write(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600);
	}
	options.open(path)
}

pub(crate) fn prepare_extract(
	args: &Args,
	guard: Option<&edd_ingestion::AcquisitionReservation>,
	stage_path: Option<PathBuf>,
	staged_offset: u64,
	quarantine: Option<QuarantineLimits>,
) -> Result<PreparedExtract> {
	validate_args(args)?;
	if let Some(limits) = quarantine {
		ensure!(
			matches!(args.source, Source::Spansh)
				&& (1..=1024).contains(&limits.max_records)
				&& (1..=1_048_576).contains(&limits.max_diagnostic_bytes),
			"invalid bounded Spansh quarantine policy"
		);
	}
	acquisition::check(guard)?;
	ensure!(
		edd_files::entry_absent(&args.output_dir)?,
		"the output directory {} already exists; choose a new name",
		args.output_dir.display()
	);
	let (json, sha256) = bounded_json(&args.center_file, 1024 * 1024)?;
	acquisition::check(guard)?;
	let center = Center {
		position: center(&json)?,
		sha256,
	};
	let stage = Staging::beside(&args.output_dir, stage_path, "extract")?;
	let output_file = new_file(&stage.path.join("systems.jsonl"))?;
	let quarantine_path = stage.path.join("quarantine.jsonl");
	let quarantine_file = quarantine
		.map(|_| new_private_file(&quarantine_path))
		.transpose()?;
	let started = Instant::now();
	let mut writer = OutputWriter::new(
		args,
		guard,
		center.position,
		staged_offset,
		output_file,
		quarantine_file,
	);
	let reading = read_source(args, guard, quarantine, &mut writer)?;
	writer.sync_diagnostics()?;
	if reading.report.is_some_and(|report| report.quarantined == 0) {
		fs::remove_file(quarantine_path)?;
	}
	acquisition::check(guard)?;
	writer.sync_output()?;
	let manifest = edd_prepared_source::encode_manifest(&manifest(
		args, &center, quarantine, &reading, &writer, started,
	))?;
	let mut metadata = new_file(&stage.path.join("manifest.json"))?;
	writer.check_reservation(manifest.len() as u64)?;
	metadata.write_all(&manifest)?;
	metadata.sync_all()?;
	drop(metadata);
	acquisition::check(guard)?;
	#[cfg(unix)]
	File::open(&stage.path)?.sync_all()?;
	Ok(PreparedExtract {
		stage,
		output: args.output_dir.clone(),
		scanned: reading.report.map_or(writer.scanned, |report| report.seen),
		selected: writer.selected,
		bodies: writer.bodies,
	})
}
