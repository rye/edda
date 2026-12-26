//! Bounded source normalization and quarantine diagnostics; publication is separate.
use super::{
	Args, BufRead, BufReader, ContainerEvidence, Context, Digest, EdsmPairContext, File,
	HashReader, Instant, MultiGzDecoder, OpenOptions, OutputWriter, Path, PathBuf, PreparedExtract,
	QuarantineLimits, Read, Result, Sha256, Source, SourceCapabilities, SourceContainer,
	SourceRecord, Staging, StreamFailure, Uuid, Write, acquisition, bounded_json, center, ensure,
	fs, json, normalizer_revision, read_edsm_pair, stream_spansh, stream_spansh_quarantined,
	validate_args,
};
#[expect(
	clippy::too_many_lines,
	reason = "walk, budgets and file staging share one failure fence until all output is prepared"
)]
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
		"output directory already exists; choose a new name"
	);
	let (center_json, center_sha) = bounded_json(&args.center_file, 1024 * 1024)?;
	acquisition::check(guard)?;
	let center = center(&center_json)?;
	let parent = args
		.output_dir
		.parent()
		.filter(|p| !p.as_os_str().is_empty())
		.unwrap_or(Path::new("."));
	fs::create_dir_all(parent)?;
	let stage_path =
		stage_path.unwrap_or_else(|| parent.join(format!(".edd-extract-{}.tmp", Uuid::new_v4())));
	if let Some(parent) = stage_path.parent() {
		fs::create_dir_all(parent)?;
	}
	let staging = Staging::create(stage_path)?;
	let output_file = OpenOptions::new()
		.create_new(true)
		.write(true)
		.open(staging.path.join("systems.jsonl"))?;
	let quarantine_file = if quarantine.is_some() {
		let mut options = OpenOptions::new();
		options.create_new(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600);
		}
		Some(options.open(staging.path.join("quarantine.jsonl"))?)
	} else {
		None
	};
	let started = Instant::now();
	let mut writer = OutputWriter::new(
		args,
		guard,
		center,
		staged_offset,
		output_file,
		quarantine_file,
	);
	let mut input = HashReader {
		inner: File::open(&args.input).context("open source artifact")?,
		hash: Sha256::new(),
		bytes: 0,
		guard,
	};
	let mut buffered = BufReader::new(&mut input);
	let gzip = buffered.fill_buf()?.starts_with(&[0x1f, 0x8b]);
	let decoded: Box<dyn Read + '_> = if gzip {
		Box::new(MultiGzDecoder::new(buffered))
	} else {
		Box::new(buffered)
	};
	let mut decoded = BufReader::with_capacity(64 * 1024, decoded);
	let mut public_system_sha = None;
	let mut disposition = None;
	match args.source {
		Source::Spansh => {
			if let Some(limits) = quarantine {
				let mut seen = 0u64;
				let result = stream_spansh_quarantined(
					&mut decoded,
					args.max_record_bytes,
					&edd_sources::ArtifactContext::default(),
					limits,
					|record| -> Result<()> {
						acquisition::check(guard)?;
						seen += 1;
						ensure!(
							seen <= args.max_systems,
							"source record budget reached; no extract published"
						);
						match record {
							SourceRecord::Accepted(system) => writer.accept(system),
							SourceRecord::Quarantined(error) => writer.quarantine(&error, limits),
						}
					},
				);
				disposition = Some(match result {
					Ok(report) => report,
					Err(StreamFailure::Source(error)) => return Err(error.into()),
					Err(StreamFailure::Consumer { error, .. }) => return Err(error),
				});
			} else {
				stream_spansh(&mut decoded, args.max_record_bytes, |system| {
					writer.accept(system)
				})?;
			}
		}
		Source::Edsm => {
			let path = args
				.public_system
				.as_ref()
				.context("EDSM preparation needs the public system file")?;
			let mut public_system = HashReader {
				inner: File::open(path)?,
				hash: Sha256::new(),
				bytes: 0,
				guard,
			};
			let pair = read_edsm_pair(
				&mut public_system,
				&mut decoded,
				args.max_record_bytes,
				&EdsmPairContext::default(),
			)?;
			public_system_sha = Some(pair.public_system_json_sha256.as_str().to_owned());
			writer.accept(pair.observation)?;
		}
	}
	drop(decoded);
	writer.sync_diagnostics()?;
	let quarantined = disposition.map_or(0, |report| report.quarantined);
	let scanned = disposition.map_or(writer.scanned, |report| report.seen);
	if quarantine.is_some() && quarantined == 0 {
		fs::remove_file(staging.path.join("quarantine.jsonl"))?;
	}
	acquisition::check(guard)?;
	writer.sync_output()?;
	let mut manifest = json!({
		"format_version":2,"normalizer_revision":normalizer_revision(args.source.adapter()),"projection_families":["system","body"],"source":format!("{:?}",args.source).to_ascii_lowercase(),
		"source_capabilities":SourceCapabilities::for_adapter(args.source.adapter()),
		"source_container":ContainerEvidence{container:if gzip {SourceContainer::Gzip}else{SourceContainer::PlainJson},full_decoded_eof_checked:true,gzip_trailer_checked:gzip,decoder_buffer_bytes:64*1024,max_record_bytes:args.max_record_bytes},
		"source_label":args.source_label,"source_sha256":format!("{:x}",input.hash.finalize()),
		"source_bytes":input.bytes,"source_scan_complete":true,"gzip_integrity_checked":gzip,
		"center_ly":center,"center_input_sha256":center_sha,"public_system_sha256":public_system_sha,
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
	let mut metadata = OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(staging.path.join("manifest.json"))?;
	let manifest_bytes = edd_prepared_source::encode_manifest(&manifest)?;
	writer.check_reservation(manifest_bytes.len() as u64)?;
	metadata.write_all(&manifest_bytes)?;
	metadata.sync_all()?;
	drop(metadata);
	acquisition::check(guard)?;
	#[cfg(unix)]
	File::open(&staging.path)?.sync_all()?;
	Ok(PreparedExtract {
		stage: staging,
		output: args.output_dir.clone(),
		parent: parent.into(),
		scanned,
		selected: writer.selected,
		bodies: writer.bodies,
	})
}
