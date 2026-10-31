//! Bounded source normalization and quarantine diagnostics; publication is separate.
use super::*;
pub(crate) fn prepare_extract(
    args: Args,
    guard: Option<&edda_ingestion::AcquisitionReservation>,
    stage_path: Option<PathBuf>,
    staged_offset: u64,
    quarantine: Option<QuarantineLimits>,
) -> Result<PreparedExtract> {
    validate_args(&args)?;
    if let Some(limits) = quarantine {
        ensure!(
            matches!(args.source, Source::Spansh)
                && (1..=1024).contains(&limits.max_records)
                && (1..=1048576).contains(&limits.max_diagnostic_bytes),
            "invalid bounded Spansh quarantine policy"
        );
    }
    acquisition::check(guard)?;
    ensure!(
        edda_files::entry_absent(&args.output_dir)?,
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
        stage_path.unwrap_or_else(|| parent.join(format!(".edda-extract-{}.tmp", Uuid::new_v4())));
    if let Some(parent) = stage_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let staging = Staging::create(stage_path)?;
    let output_file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(staging.path.join("systems.jsonl"))?;
    let mut output = BufWriter::new(output_file);
    let mut output_hash = Sha256::new();
    let mut scanned = 0u64;
    let mut located = 0u64;
    let mut selected = 0u64;
    let mut bodies = 0u64;
    let mut output_bytes = 0u64;
    let diagnostic_bytes = Cell::new(0u64);
    let current_output_bytes = Cell::new(0u64);
    let mut quarantine_file = if quarantine.is_some() {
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
    let mut quarantine_hash = Sha256::new();
    let started = Instant::now();
    let mut accept = |system: SystemObservation| -> Result<()> {
        acquisition::check(guard)?;
        scanned += 1;
        ensure!(
            scanned <= args.max_systems,
            "source scan reached configured system limit; no extract published"
        );
        if let Some(position) = system.position_ly {
            located += 1;
            let distance = position.distance_ly(center);
            if distance <= args.radius_ly {
                let body_count = system.bodies.as_ref().map_or(0, Vec::len);
                let line = edda_prepared_source::encode_record(&RegionalSystem {
                    distance_ly: distance,
                    system,
                })?;
                ensure!(
                    output_bytes + line.len() as u64 + diagnostic_bytes.get()
                        <= args.max_output_bytes,
                    "extract output byte limit reached; no extract published"
                );
                if let Some(guard) = guard {
                    guard.check_progress(
                        0,
                        staged_offset + output_bytes + line.len() as u64 + diagnostic_bytes.get(),
                    )?;
                }
                output.write_all(&line)?;
                acquisition::check(guard)?;
                output_hash.update(&line);
                output_bytes += line.len() as u64;
                current_output_bytes.set(output_bytes);
                selected += 1;
                bodies += body_count as u64;
            }
        }
        if scanned.is_multiple_of(10_000) {
            eprintln!("scanned={scanned} selected={selected} bodies={bodies}");
        }
        Ok(())
    };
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
                let seen = Cell::new(0u64);
                let result = stream_spansh_quarantined(
                    &mut decoded,
                    args.max_record_bytes,
                    &edda_sources::ArtifactContext::default(),
                    limits,
                    |record| -> Result<()> {
                        acquisition::check(guard)?;
                        seen.set(seen.get() + 1);
                        ensure!(
                            seen.get() <= args.max_systems,
                            "source record budget reached; no extract published"
                        );
                        match record {
                            SourceRecord::Accepted(system) => accept(system),
                            SourceRecord::Quarantined(error) => {
                                let reason = match error.reason {
                                    edda_sources::FailureReason::InvalidValues => {
                                        edda_prepared_source::QuarantineReason::InvalidValues
                                    }
                                    edda_sources::FailureReason::DuplicateObjectKey => {
                                        edda_prepared_source::QuarantineReason::DuplicateObjectKey
                                    }
                                    _ => anyhow::bail!("unexpected quarantine disposition"),
                                };
                                let diagnostic = edda_prepared_source::QuarantineRecord::new(
                                    reason,
                                    error.record_ordinal.context("quarantine ordinal missing")?,
                                    error
                                        .decoded_byte_offset
                                        .context("quarantine offset missing")?,
                                    error
                                        .record_sha256
                                        .context("quarantine digest missing")?
                                        .as_str()
                                        .into(),
                                )?;
                                let line = edda_prepared_source::encode_record(&diagnostic)?;
                                let next = diagnostic_bytes.get() + line.len() as u64;
                                ensure!(
                                    next <= limits.max_diagnostic_bytes
                                        && next + current_output_bytes.get()
                                            <= args.max_output_bytes,
                                    "quarantine/output byte budget reached; no extract published"
                                );
                                if let Some(guard) = guard {
                                    guard.check_progress(
                                        0,
                                        staged_offset + current_output_bytes.get() + next,
                                    )?;
                                }
                                quarantine_file.as_mut().unwrap().write_all(&line)?;
                                quarantine_hash.update(&line);
                                diagnostic_bytes.set(next);
                                Ok(())
                            }
                        }
                    },
                );
                disposition = Some(match result {
                    Ok(report) => report,
                    Err(StreamFailure::Source(error)) => return Err(error.into()),
                    Err(StreamFailure::Consumer { error, .. }) => return Err(error),
                });
            } else {
                stream_spansh(&mut decoded, args.max_record_bytes, &mut accept)?;
            }
        }
        Source::Edsm => {
            let mut public_system = HashReader {
                inner: File::open(args.public_system.as_ref().unwrap())?,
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
            accept(pair.observation)?;
        }
    }
    drop(decoded);
    if let Some(file) = quarantine_file.take() {
        file.sync_all()?;
    }
    let quarantined = disposition.map_or(0, |report| report.quarantined);
    let accepted = scanned;
    if let Some(report) = disposition {
        scanned = report.seen;
    }
    if quarantine.is_some() && quarantined == 0 {
        fs::remove_file(staging.path.join("quarantine.jsonl"))?;
    }
    acquisition::check(guard)?;
    output.flush()?;
    output.get_ref().sync_all()?;
    drop(output);
    let mut manifest = json!({
        "format_version":2,"normalizer_revision":normalizer_revision(args.source.adapter()),"projection_families":["system","body"],"source":format!("{:?}",args.source).to_ascii_lowercase(),
        "source_capabilities":SourceCapabilities::for_adapter(args.source.adapter()),
        "source_container":ContainerEvidence{container:if gzip {SourceContainer::Gzip}else{SourceContainer::PlainJson},full_decoded_eof_checked:true,gzip_trailer_checked:gzip,decoder_buffer_bytes:64*1024,max_record_bytes:args.max_record_bytes},
        "source_label":args.source_label,"source_sha256":format!("{:x}",input.hash.finalize()),
        "source_bytes":input.bytes,"source_scan_complete":true,"gzip_integrity_checked":gzip,
        "center_ly":center,"center_input_sha256":center_sha,"public_system_sha256":public_system_sha,
        "radius_ly":args.radius_ly,"systems_scanned":scanned,"systems_located":located,
        "systems_unlocated":scanned-located,"systems_selected":selected,"bodies_selected":bodies,
        "output_bytes":output_bytes,"output_sha256":format!("{:x}",output_hash.finalize()),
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
        manifest["systems_accepted"] = json!(accepted);
        manifest["quarantined_records"] = json!(quarantined);
        manifest["quarantine"] = json!({"version":1,"bytes":diagnostic_bytes.get(),"sha256":format!("{:x}",quarantine_hash.finalize())});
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
    let manifest_bytes = edda_prepared_source::encode_manifest(&manifest)?;
    if let Some(guard) = guard {
        guard.check_progress(
            0,
            staged_offset + output_bytes + diagnostic_bytes.get() + manifest_bytes.len() as u64,
        )?;
    }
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
        selected,
        bodies,
    })
}
