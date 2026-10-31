//! Opt-in warm synthetic measurement; never connects to the host PostgreSQL.
#![cfg(unix)]
mod combined_workload_support;
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "combined_workload_support/pressure.rs"]
mod pressure;
#[path = "combined_workload_support/recovery.rs"]
mod recovery;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
#[path = "combined_workload_support/storage_failure.rs"]
mod storage_failure;
use anyhow::{Context, Result, ensure};
use combined_workload_support::{Children, CpuSamples, Snapshot, binaries, tree_bytes};
use edda_domain::{CollectorId, CommanderId, PositionLy, SystemAddress};
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const COLLECTOR: &str = "synthetic-combined-transport-token-0001";
const READER: &str = "synthetic-combined-private-reader-0002";
const INTEREST: &str = "synthetic-combined-minimum-interest-0003";
const JOBS: usize = 16;
const SYSTEMS: usize = JOBS * 4;
const BODIES: usize = 16;
const BATCHES: usize = 32;
const EVENTS_PER_BATCH: usize = 10;

fn request(group: usize) -> Request {
    Request {
        systems: (0..4)
            .map(|offset| SystemAddress::new(100 + (group * 4 + offset) as u64))
            .collect(),
        tier: DetailTier::BodyMaterials,
        priority: 50,
        reasons: ["isolated_combined_measurement".into()]
            .into_iter()
            .collect(),
        policy_version: "combined-sample-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 60,
        max_attempts: 2,
        max_bytes: 4 * 1024 * 1024,
        // The worker authenticates the entire source, including discarded rows.
        max_bodies: (SYSTEMS * BODIES) as u64,
    }
}
fn latency(values: &[f64]) -> Value {
    let mut values = values.to_vec();
    values.sort_by(f64::total_cmp);
    let percentile = |fraction: f64| values[((values.len() - 1) as f64 * fraction).ceil() as usize];
    json!({"samples":values.len(),"min_ms":values[0],"median_ms":percentile(0.5),"p95_ms":percentile(0.95),"max_ms":values[values.len()-1]})
}
fn secret_file(path: &Path, bytes: &[u8]) -> Result<()> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL/API/collector/importer combined measurement; builds no binaries, emits aggregate artifact only on success"]
async fn owned_combined_workload_emits_sanitized_sample() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(75), sample(false)).await??;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit owned SQL receipt/reader/interest plus public importer/search combined measurement"]
async fn owned_sql_authority_workload_emits_sanitized_sample() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(75), sample(true)).await??;
    Ok(())
}
async fn prepare_sql(
    db: &mut PgConnection,
    root: &Path,
    cluster: &IsolatedPostgres,
    database: &edda_test_support::IsolatedDatabase,
) -> Result<PathBuf> {
    use edda_commander::{CheckpointBounds, CommanderProfile, CommanderRoles};
    let stream = {
        let mut collector = edda_collector::Store::open(&root.join("collector"))?;
        collector.enroll("combined")?;
        collector.state.stream_id.clone()
    };
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("combined")?,
        stream_id: stream.clone(),
        max_history_records: 5000,
        max_raw_bytes: 67108864,
        max_archive_bytes: 100663296,
        max_artifacts: 1000,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 512,
            max_material_name_bytes: 128,
            max_exploration_systems: 128,
            max_exploration_bodies_per_system: 128,
            max_warning_codes: 64,
        },
    };
    edda_runtime::configure_commander_profile(
        db,
        &profile,
        &CommanderRoles::with_prefix(database.name()),
    )
    .await?;
    let writer = format!("{}_private_writer", database.name());
    let reader = format!("{}_private_reader", database.name());
    let interest = format!("{}_private_interest", database.name());
    for (name, capability) in [
        (&writer, edda_runtime::CommanderCapability::Ingest),
        (&reader, edda_runtime::CommanderCapability::Reader),
        (&interest, edda_runtime::CommanderCapability::Interest),
    ] {
        edda_runtime::authorize_commander_login(db, name, capability, profile.profile_id).await?;
    }
    let archive = root.join("api");
    for path in [&archive, &archive.join("records"), &archive.join("batches")] {
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    secret_file(&archive.join("store.lock"), b"")?;
    secret_file(
        &archive.join("enrollment.json"),
        &serde_json::to_vec(&json!({"collector_id":"combined","stream_id":stream}))?,
    )?;
    edda_commander::bootstrap_archive(db, &archive, 60).await?;
    let generation = edda_commander::new_generation(db, 1, 1).await?;
    edda_commander::replay_generation(db, &archive, generation, 60).await?;
    edda_commander::activate_runtime_generation(db, generation, None).await?;
    let authority = edda_commander::prepare_api(db, &archive, 60).await?;
    let config = root.join("commander-sql.json");
    secret_file(
        &config,
        &serde_json::to_vec(
            &json!({"version":1,"authority":authority,"socket_dir":cluster.socket_dir(),"port":database.options().get_port(),"database":database.name(),"writer":{"username":writer,"password_file":null},"reader":{"username":reader,"password_file":null},"interest":{"username":interest,"password_file":null}}),
        )?,
    )?;
    secret_file(&root.join("interest.token"), INTEREST.as_bytes())?;
    Ok(config)
}
async fn sample(sql_authority: bool) -> Result<()> {
    let bins = binaries().await?;
    let mut cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let resource = resources::ResourceFixture::install(&mut admin).await?;
    let root = &resource.root;
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    let journal_dir = root.join("journals");
    fs::create_dir(&journal_dir)?;
    let journal = journal_dir.join("Journal.2026-10-25T000000.01.log");
    fs::write(&journal,b"{\"timestamp\":\"2026-10-25T00:00:00Z\",\"event\":\"Fileheader\",\"gameversion\":\"4.0\"}\n{\"timestamp\":\"2026-10-25T00:00:01Z\",\"event\":\"Location\",\"SystemAddress\":42,\"StarSystem\":\"Synthetic Private\",\"StarPos\":[1,2,3]}\n")?;
    let initial_journal_bytes = fs::metadata(&journal)?.len();
    secret_file(&root.join("collector.token"), COLLECTOR.as_bytes())?;
    secret_file(&root.join("reader.token"), READER.as_bytes())?;
    let systems:Vec<Value>=(0..SYSTEMS).map(|number|json!({"system_address":(100+number).to_string(),"name":format!("Synthetic Public {number}"),"provider":"edsm","position_ly":{"x":number as f64,"y":0,"z":0},"bodies":(0..BODIES).map(|body|common::body(body as u64,&format!("Synthetic Public {number} {body}"),json!([]),json!({"polonium":0.5}))).collect::<Vec<_>>()})).collect();
    let mut source = common::Extract::from_systems(&systems, "combined-workload-synthetic")?;
    let prepared = root.join("sources/prepared");
    fs::rename(&source.0, &prepared)?;
    source.0 = prepared;
    edda_ingestion::register_prepared_source(&mut admin, &PreparedSource::inspect(&source.0)?)
        .await?;
    for group in 0..JOBS {
        edda_ingestion::enqueue(&mut admin, &request(group)).await?;
    }
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let importer_login = format!("{}_worker", database.name());
    let reader_login = format!("{}_query", database.name());
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &importer_login, "importer").await?;
    edda_runtime::authorize_login(&mut admin, &reader_login, "reader").await?;
    let sql_config = if sql_authority {
        Some(prepare_sql(&mut admin, root, &cluster, &database).await?)
    } else {
        None
    };
    let mut reader = PgConnection::connect_with(
        &database
            .options()
            .username(&reader_login)
            .application_name("edda-combined-reader"),
    )
    .await?;
    ensure!(
        sqlx::query("SELECT * FROM edda_ingestion.work")
            .execute(&mut reader)
            .await
            .is_err(),
        "reader unexpectedly reached private work"
    );
    let mut children = Children::new(root.to_path_buf());
    let base = children.start_api(&bins.api, sql_config.as_deref()).await?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()?;
    ensure!(
        http.get(format!("{base}/v1/commander/context"))
            .bearer_auth(COLLECTOR)
            .send()
            .await?
            .status()
            == reqwest::StatusCode::UNAUTHORIZED
    );
    let before = Snapshot::read(&mut admin, root, &cluster).await?;
    let mut samples = CpuSamples::default();
    samples
        .sample(&mut admin, &cluster, children.pids(), true)
        .await?;
    let started = Instant::now();
    children.start_importer(&bins.importer, &cluster, database.name(), &importer_login)?;
    tokio::time::timeout(Duration::from_secs(5),async {loop {
        let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE application_name='edda-import-work' AND datname=current_database())").fetch_one(&mut admin).await?;
        if active{return Ok::<_,anyhow::Error>(());}
        children.check()?;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }}).await??;
    // Bounded writer future is polled alongside search/sampling, so cancellation
    // cannot leave a detached task touching a dropped fixture.
    let appended = Arc::new(Mutex::new(Vec::<(u64, Instant)>::new()));
    let writer_observations = appended.clone();
    let writer = async {
        for batch in 0..BATCHES {
            let mut file = OpenOptions::new().append(true).open(&journal)?;
            for _ in 0..EVENTS_PER_BATCH {
                writeln!(
                    file,
                    "{{\"timestamp\":\"2026-10-25T00:00:02Z\",\"event\":\"MaterialCollected\",\"Category\":\"Raw\",\"Name\":\"polonium\",\"Count\":1}}"
                )?;
            }
            file.sync_data()?;
            writer_observations
                .lock()
                .unwrap()
                .push((2 + ((batch + 1) * EVENTS_PER_BATCH) as u64, Instant::now()));
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        Ok::<_, anyhow::Error>(())
    };
    children.start_collector(&bins.collector, &base)?;
    let measured = async {
        let mut query_ms = vec![];
        let mut context_ms = vec![];
        let mut receipt_ms = vec![];
        let mut completed_at = vec![None; JOBS];
        let mut received_batches = 0;
        let mut receipt_during_import = false;
        let mut search_during_import = 0;
        let mut search_during_lease = 0;
        let mut old_through = 0;
        let mut max_pipeline_lag = 0;
        let mut next_sample = Instant::now();
        let deadline = started + Duration::from_secs(25);
        loop {
            ensure!(
                Instant::now() < deadline,
                "bounded combined workload did not finish"
            );
            children.check()?;
            let query_started = Instant::now();
            let result = edda_search::search_material(
                &mut reader,
                PositionLy {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                150.0,
                "polonium",
                10,
                false,
            )
            .await?;
            query_ms.push(query_started.elapsed().as_secs_f64() * 1000.0);
            ensure!(
                result["coverage"]["status"] == "partial"
                    && result["results"]
                        .as_array()
                        .context("bounded result missing")?
                        .len()
                        <= 10
            );
            let work = sqlx::query(
                "SELECT count(*) FILTER (WHERE state='complete') AS complete,count(*) FILTER (WHERE state='leased') AS leased FROM edda_ingestion.work",
            )
            .fetch_one(&mut admin)
            .await?;
            let complete: i64 = work.get("complete");
            let leased: i64 = work.get("leased");
            for completion in completed_at.iter_mut().take(complete as usize) {
                completion.get_or_insert(started.elapsed().as_secs_f64() * 1000.0);
            }
            if complete < JOBS as i64 {
                search_during_import += 1;
            }
            if leased > 0 {
                search_during_lease += 1;
            }
            let context_started = Instant::now();
            let context: Value = http
                .get(format!("{base}/v1/commander/context"))
                .bearer_auth(READER)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            context_ms.push(context_started.elapsed().as_secs_f64() * 1000.0);
            let through = context["processed_through"]
                .as_u64()
                .context("private processed prefix missing")?;
            let received = context["received_through"]
                .as_u64()
                .context("received prefix missing")?;
            ensure!(received >= through && received <= (2 + BATCHES * EVENTS_PER_BATCH) as u64);
            if !sql_authority {
                ensure!(received == through && context["transport_gap"] == false);
            }
            max_pipeline_lag = max_pipeline_lag.max(received - through);
            if sql_authority {
                let interest: Value = http
                    .get(format!("{base}/internal/v1/commander-interest"))
                    .bearer_auth(INTEREST)
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                ensure!(
                    interest["schema_version"] == 1
                        && interest["source_revision"]
                            .as_u64()
                            .is_some_and(|n| n <= (2 + BATCHES * EVENTS_PER_BATCH) as u64)
                );
                let keys = interest
                    .as_object()
                    .context("minimum interest object missing")?;
                ensure!(
                    !keys.contains_key("materials")
                        && !keys.contains_key("system_name")
                        && !keys.contains_key("raw_line")
                );
            }
            if through > old_through && leased > 0 {
                receipt_during_import = true;
            }
            old_through = through;
            {
                let appended = appended.lock().unwrap();
                while received_batches < appended.len() && appended[received_batches].0 <= through {
                    receipt_ms.push(appended[received_batches].1.elapsed().as_secs_f64() * 1000.0);
                    received_batches += 1;
                }
            }
            if Instant::now() >= next_sample {
                samples
                    .sample(&mut admin, &cluster, children.pids(), false)
                    .await?;
                next_sample = Instant::now() + Duration::from_millis(75);
            }
            if complete == JOBS as i64
                && through == (2 + BATCHES * EVENTS_PER_BATCH) as u64
                && context["transport_gap"] == false
                && query_ms.len() >= 120
            {
                break;
            }
            ensure!(
                query_ms.len() < 700,
                "bounded query count exceeded: completed_jobs={complete}, processed_records={through}, observed_receipt_batches={received_batches}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        ensure!(
            receipt_during_import && search_during_lease > 0,
            "three workload paths did not overlap"
        );
        ensure!(receipt_ms.len() == BATCHES && query_ms.len() >= 120);
        Ok::<_, anyhow::Error>((
            query_ms,
            context_ms,
            receipt_ms,
            completed_at,
            search_during_import,
            search_during_lease,
            max_pipeline_lag,
        ))
    };
    let (
        _,
        (
            query_ms,
            context_ms,
            receipt_ms,
            job_completion_ms,
            overlap_searches,
            leased_searches,
            max_pipeline_lag,
        ),
    ) = tokio::try_join!(writer, measured)?;
    let elapsed = started.elapsed().as_secs_f64();
    let inventory: Value = http
        .get(format!("{base}/v1/commander/inventory"))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(inventory["materials"]["Raw"]["polonium"] == BATCHES * EVENTS_PER_BATCH);
    if sql_authority {
        let indexed: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
            .fetch_one(&mut admin)
            .await?;
        ensure!(
            indexed == (2 + BATCHES * EVENTS_PER_BATCH) as i64,
            "SQL receipt inventory differs from processed raw"
        );
    }
    let counts = edda_catalog::resource_counts(&mut admin).await?;
    ensure!(counts["systems"] == SYSTEMS && counts["body_observations"] == SYSTEMS * BODIES);
    let final_query = edda_search::search_material(
        &mut reader,
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        150.0,
        "polonium",
        10,
        false,
    )
    .await?;
    ensure!(final_query["results"].as_array().unwrap().len() == 10);
    samples
        .sample(&mut admin, &cluster, children.pids(), false)
        .await?;
    let after = Snapshot::read(&mut admin, root, &cluster).await?;
    let wal_bytes: i64 =
        sqlx::query_scalar("SELECT pg_catalog.pg_wal_lsn_diff($1::pg_lsn,$2::pg_lsn)::bigint")
            .bind(&after.wal_lsn)
            .bind(&before.wal_lsn)
            .fetch_one(&mut admin)
            .await?;
    ensure!(
        wal_bytes > 0
            && after.heap_bytes > before.heap_bytes
            && after.index_bytes > before.index_bytes
    );
    ensure!(tree_bytes(&root.join("staging"))? == 0);
    let mut artifact = json!({
        "schema_version":2,"scope":"owned_isolated_synthetic_warm_sample","commander_authority":if sql_authority{"optional_sql_receipt"}else{"legacy_filesystem"},"recorded_unix_seconds":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        "fixture":{"systems":SYSTEMS,"bodies":SYSTEMS*BODIES,"prepared_jobs":JOBS,"journal_records":2+BATCHES*EVENTS_PER_BATCH,"appended_journal_events":BATCHES*EVENTS_PER_BATCH,"journal_batches":BATCHES,"injected_delays":false,"fsync":true,"synchronous_commit":true,"postgres_max_connections":12,"postgres_shared_buffers_bytes":8388608,"postgres_autovacuum":false},
        "elapsed_seconds":elapsed,
        "latency":{"bounded_material_search":latency(&query_ms),"private_context_lookup":latency(&context_ms),"journal_append_to_observed_processed_prefix":latency(&receipt_ms),"job_completion_since_workload_start_ms":job_completion_ms},
        "throughput":{"searches_per_second":query_ms.len() as f64/elapsed,"journal_events_per_second":(BATCHES*EVENTS_PER_BATCH) as f64/elapsed,"systems_per_second":SYSTEMS as f64/elapsed,"body_observations_per_second":(SYSTEMS*BODIES) as f64/elapsed},
        "overlap":{"receipt_progress_while_import_leased":true,"searches_while_import_incomplete":overlap_searches,"searches_while_import_leased":leased_searches,"max_observed_received_minus_processed":max_pipeline_lag},
        "owned_process_samples":samples.report(elapsed),
        "storage":{"before":before.report(),"after":after.report(),"delta":{"managed_table_bytes_including_toast_and_forks":after.heap_bytes-before.heap_bytes,"managed_index_bytes":after.index_bytes-before.index_bytes,"database_bytes":after.database_bytes-before.database_bytes,"wal_insert_lsn_bytes":wal_bytes,"journal_input_bytes":fs::metadata(&journal)?.len()-initial_journal_bytes}},
        "limits":{"outer_deadline_seconds":75,"workload_deadline_seconds":25,"query_count_max":700,"owned_cluster_byte_cap":268435456,"ps_output_byte_cap":8192,"ps_deadline_seconds":1,"pid_count_max":64},
        "caveats":["Warm modest synthetic sample, not a quota, SLA, galaxy-scale fit or platform acceptance.","RSS sums sampled resident sets; shared PostgreSQL pages are double counted and short peaks may be missed.","CPU is cumulative owned-process time sampled by ps; exited descendants and setup between samples can be missed; ps subprocess overhead is not included.","Includes the test runner, API, collector, importer, owned PostgreSQL postmaster and pg_stat_activity PIDs only; no global process inspection or command lines.","Raw content remains filesystem-authoritative in both modes; optional SQL receipt mode uses separate private writer/reader/interest sessions, not the nonauthoritative raw SQL mirror.","Receipt latency is append-to-polled-prefix latency including collector polling and measurement delay, not HTTP acknowledgement latency.","Import throughput uses the whole concurrent workload interval; job completion times are polling observations, not service-only timings.","WAL delta includes all writes in this isolated cluster during the interval. Filesystem available space is volume-wide and can change for unrelated activity.","No cold-cache, pressure, backup/temp spill, full-spool, power-loss or Windows acceptance; no comparison baseline or regression threshold."]
    });
    children.stop_all().await?;
    children.assert_sanitized(COLLECTOR, READER)?;
    children.assert_sanitized(INTEREST, READER)?;
    drop(reader);
    drop(admin);
    cluster.stop().await?;
    let root_path = root.to_path_buf();
    let cluster_path = cluster.root().to_path_buf();
    drop(source);
    drop(resource);
    drop(cluster);
    ensure!(
        !root_path.exists() && !cluster_path.exists(),
        "owned fixture cleanup incomplete"
    );
    artifact["cleanup_verified"] = json!(true);
    let encoded = serde_json::to_vec_pretty(&artifact)?;
    ensure!(encoded.len() <= 65536);
    let text = std::str::from_utf8(&encoded)?;
    for forbidden in [
        COLLECTOR,
        READER,
        INTEREST,
        "Synthetic Private",
        "Synthetic Public",
        database.name(),
        root_path.to_str().unwrap(),
        cluster_path.to_str().unwrap(),
        "center_ly",
        "StarPos",
    ] {
        ensure!(
            !text.contains(forbidden),
            "aggregate artifact contains nonaggregate fixture data"
        );
    }
    let results = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.edda/results");
    fs::create_dir_all(&results)?;
    let name = if sql_authority {
        "combined-sql-runtime-sample.json"
    } else {
        "combined-runtime-sample.json"
    };
    let target = results.join(name);
    let temporary = results.join(format!(".combined-runtime-{}.json", uuid::Uuid::new_v4()));
    secret_file(&temporary, &encoded)?;
    fs::rename(&temporary, &target)?;
    println!("combined workload succeeded; sanitized aggregate artifact: .edda/results/{name}");
    println!("{}", serde_json::to_string(&artifact)?);
    Ok(())
}
