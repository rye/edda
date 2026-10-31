//! Actual thin-collector capture rather than harness-created HTTP batches.
use super::*;

struct SourceProof {
    digest: String,
    offset: u64,
    source_file: String,
}

fn archive(
    f: &Fixture,
    expected: &[SourceProof],
) -> Result<(BTreeMap<String, String>, Vec<Proof>)> {
    let mut seen = vec![false; expected.len()];
    let mut transport: Vec<Option<Proof>> = (0..expected.len()).map(|_| None).collect();
    let mut identities = BTreeMap::new();
    let mut artifacts = BTreeMap::new();
    let mut bytes = 0u64;
    ensure!(fs::read_dir(f.raw.join("records"))?.next().is_none());
    for entry in fs::read_dir(f.raw.join("batches"))? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file());
        let key = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid artifact key"))?;
        ensure!(edda_journal_archive::valid_artifact_key("batch", &key));
        let raw = read_bytes(&mut File::open(entry.path())?, MAX_ARTIFACT_BYTES)?;
        bytes += raw.len() as u64;
        ensure!(bytes <= 100663296 && artifacts.len() < ARTIFACTS as usize);
        for stored in decode_batch(&raw, DecodeMode::Strict)?.records {
            let record = stored.record;
            let index = usize::try_from(record.sequence.checked_sub(1).context("zero sequence")?)?;
            let proof = expected
                .get(index)
                .context("collector captured extra input")?;
            ensure!(
                !seen[index]
                    && proof.offset == record.byte_offset
                    && proof.digest == format!("{:x}", Sha256::digest(record.raw_line.as_bytes()))
                    && record.event_id
                        == event_id(&record.file_id, record.byte_offset, &record.raw_line),
                "collector changed source bytes, order, offset or digest"
            );
            let file_id = identities
                .entry(proof.source_file.clone())
                .or_insert_with(|| record.file_id.clone());
            ensure!(
                file_id == &record.file_id,
                "one unchanged source acquired multiple file identities"
            );
            seen[index] = true;
            transport[index] = Some(Proof {
                event_id: record.event_id,
                file_id: record.file_id,
                offset: record.byte_offset,
            });
        }
        artifacts.insert(key, format!("{:x}", Sha256::digest(&raw)));
    }
    ensure!(
        seen.iter().all(|present| *present),
        "collector omitted complete source lines"
    );
    let distinct: std::collections::HashSet<_> = identities.values().collect();
    ensure!(
        distinct.len() == identities.len(),
        "different sources share a file identity"
    );
    Ok((
        artifacts,
        transport
            .into_iter()
            .map(|proof| proof.context("missing transport identity"))
            .collect::<Result<_>>()?,
    ))
}

async fn binary() -> Result<PathBuf> {
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--offline",
                "--no-deps",
                "--format-version",
                "1",
            ])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(
        output.status.success(),
        "cannot inspect local target metadata"
    );
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let path = PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .context("target directory absent")?,
    )
    .join("debug/edda-collector");
    ensure!(
        path.is_file(),
        "build sibling binary first: cargo build --offline -p edda-collector --bin edda-collector"
    );
    Ok(path)
}

async fn collect(f: &Fixture, source: &Path, binary: &Path, run: usize) -> Result<String> {
    let mut command = Command::new(binary);
    command
        .env_clear()
        .args([
            "--no-config",
            "--server",
            &f.base,
            "--collector-id",
            COLLECTOR,
            "--allow-insecure-http",
            "--once",
            "--max-spool-bytes",
            "2097152",
        ])
        .arg("--journal-dir")
        .arg(source)
        .arg("--state-dir")
        .arg(f.root.join("collector"))
        .arg("--token-file")
        .arg(f.root.join("transport.token"));
    let mut child =
        LoggedChild::spawn(command, f.root.join(format!("collector-history-{run}.log")))?;
    tokio::time::timeout(Duration::from_secs(480), async {
        loop {
            child.log()?;
            if let Some(status) = child.child.try_wait()? {
                ensure!(
                    status.success(),
                    "actual collector failed; inspect its owned redacted diagnostics"
                );
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await??;
    child.log()
}

#[tokio::test]
#[ignore = "actual collector and isolated SQL API history proof; build collector first; optional explicit EDDA_SQL_REPLAY_JOURNAL_DIR"]
async fn actual_collector_preserves_history_and_restart_never_reuploads() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(600), run(false)).await??;
    Ok(())
}
#[tokio::test]
#[ignore = "actual collector SQL history plus audited backup, closed restore, physical rebind and one resumed delta; build collector first"]
async fn actual_collector_history_survives_backup_restore_rebind_and_one_delta() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(600), run(true)).await??;
    Ok(())
}
async fn run(with_recovery: bool) -> Result<()> {
    let started = Instant::now();
    let binary = binary().await?;
    let mut f = Fixture::with_collector_history(RECORDS, ARTIFACTS, 1024, 256, true).await?;
    let source = match std::env::var_os("EDDA_SQL_REPLAY_JOURNAL_DIR") {
        Some(path) => {
            let path = PathBuf::from(path);
            ensure!(path.is_absolute(), "copied journal source must be absolute");
            path
        }
        None => synthetic_sources(&f.root)?,
    };
    let mut history = History::open(&source)?;
    let mut baseline = Projection {
        parser_version: 3,
        ..Default::default()
    };
    let mut expected = Vec::new();
    let profile = read_profile(&mut f.admin).await?;
    while let Some(record) = history.next_record()? {
        expected.push(SourceProof {
            digest: format!("{:x}", Sha256::digest(record.raw_line.as_bytes())),
            offset: record.byte_offset,
            source_file: record.file_id.clone(),
        });
        let stored = StoredRecord {
            record,
            received_at_unix: 0,
        };
        match serde_json::from_str::<Value>(&stored.record.raw_line) {
            Ok(value) => {
                baseline.apply_parsed(&value, &stored);
            }
            Err(_) => {
                baseline.malformed_record();
            }
        }
        baseline.processed_through = stored.record.sequence;
        if baseline.processed_through.is_multiple_of(256) {
            encode_checkpoint(&baseline, &profile.checkpoint)?;
        }
    }
    ensure!(!expected.is_empty());
    ensure!(
        !with_recovery || expected.len() < RECORDS as usize,
        "recovery proof requires capacity for one generated record"
    );
    encode_checkpoint(&baseline, &profile.checkpoint)?;
    println!(
        "actual collector preflight: {} complete records",
        expected.len()
    );
    upgrade_empty_authority(&mut f).await?;
    f.start().await?;
    collect(&f, &source, &binary, 1).await?;
    tokio::time::timeout(Duration::from_secs(480), async {
        loop {
            let context = f.get("/v1/commander/context", READER).await?;
            if context["processed_through"] == expected.len() as u64 {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await??;
    let context = read_runtime_context(&mut f.admin, &profile.checkpoint)
        .await?
        .context("checkpoint absent")?;
    ensure!(
        context.received_through == expected.len() as u64
            && !context.transport_gap
            && comparable(&context.projection)? == comparable(&baseline)?,
        "actual collector SQL projection differs from ordered source replay"
    );
    let checkpoint = encode_checkpoint(&context.projection, &profile.checkpoint)?;
    let (artifacts, transport) = archive(&f, &expected)?;
    let indexed: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut f.admin)
        .await?;
    ensure!(
        indexed == expected.len() as i64,
        "collector SQL index count differs from source"
    );
    let before = {
        let store = edda_collector::Store::open_existing(&f.root.join("collector"))?;
        ensure!(store.state.pending.is_empty() && store.state.stream_id == profile.stream_id);
        ensure!(store.status()["next_sequence"] == expected.len() as u64 + 1);
        serde_json::to_value(&store.state)?
    };
    f.stop(false).await?;
    f.start().await?;
    let restarted = collect(&f, &source, &binary, 2).await?;
    ensure!(
        !restarted.contains("sending "),
        "collector restart attempted acknowledged-input upload"
    );
    ensure!(
        archive(&f, &expected)?.0 == artifacts,
        "collector restart rewrote raw artifacts"
    );
    let store = edda_collector::Store::open_existing(&f.root.join("collector"))?;
    ensure!(
        serde_json::to_value(&store.state)? == before,
        "collector restart changed its acknowledged checkpoint"
    );
    drop(store);
    let context = read_runtime_context(&mut f.admin, &profile.checkpoint)
        .await?
        .context("restarted checkpoint absent")?;
    ensure!(
        encode_checkpoint(&context.projection, &profile.checkpoint)? == checkpoint,
        "API/collector restart changed durable checkpoint bytes"
    );
    let mut after = History::open(&source)?;
    while after.next_record()?.is_some() {}
    ensure!(
        after.paths == history.paths && after.hashes == history.hashes,
        "collector modified source history"
    );
    if with_recovery {
        recovery::seed_companions(&f).await?;
    }
    f.stop(true).await?;
    let recovered = if with_recovery {
        Some(recovery::verify(&mut f, &profile, &transport, &context.projection).await?)
    } else {
        None
    };
    f.cluster.assert_storage_bound()?;
    let mut report = json!({"schema_version":1,"status":"passed","complete_records":expected.len(),"files":history.paths.len(),
        "source_bytes":history.source_bytes,"partial_tail_bytes":history.partial_tail_bytes,"archive_artifacts":artifacts.len(),
        "checkpoint_bytes":checkpoint.len(),"raw_source_fidelity_verified":true,"collector_restart_reupload":false,
        "sql_api_crash_restart_verified":true,"collector_stream_initialized_once":true,"max_spool_bytes":2097152,
        "parser_version":3,"malformed_events":baseline.malformed_events,"unknown_events":baseline.unknown_events,
        "elapsed_seconds":started.elapsed().as_secs_f64(),
        "scope":"Actual collector capture/delivery and isolated SQL API. No live service, independent game count validation, handover, backup, throughput or Windows claim."});
    if let Some(recovered) = recovered {
        report["backup_restore"] = recovered;
        report["scope"] = json!(
            "Actual collector, isolated SQL API, audited backup/closed restore/rebind and one generated delta. No live service, independent game count validation, handover, service activation, throughput or Windows claim."
        );
    }
    if let Some(path) = std::env::var_os("EDDA_SQL_REPLAY_REPORT") {
        let path = PathBuf::from(path);
        ensure!(path.is_absolute(), "report path must be absolute");
        write(&path, &serde_json::to_vec_pretty(&report)?)?;
    }
    println!("{report}");
    Ok(())
}
