//! Faults are confined to the owned cluster and directly spawned importer.
use super::*;
use std::{io::Read, process::Stdio};
use tokio::process::{Child, Command};

pub(super) fn importer(
    bins: &combined_workload_support::Binaries,
    cluster: &IsolatedPostgres,
    database: &str,
    login: &str,
    root: &Path,
    label: &str,
) -> Result<Child> {
    let log = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(root.join(format!("{label}.log")))?;
    Ok(Command::new(&bins.importer)
        .env_clear()
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", cluster.options().get_port().to_string())
        .env("PGUSER", login)
        .env("PGPASSWORD", "")
        .env("PGPASSFILE", root.join("no-password-file"))
        .env("PGSERVICEFILE", root.join("no-service-file"))
        .env("PGCONNECT_TIMEOUT", "2")
        .env("PGSSLMODE", "disable")
        .args([
            "--database",
            database,
            "work",
            "--worker-id",
            label,
            "--max-jobs",
            "30",
            "--max-seconds",
            "25",
            "--idle-seconds",
            "1",
            "--lease-seconds",
            "10",
        ])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true)
        .spawn()?)
}

pub(super) async fn read_while_advancing(
    children: &mut Children,
    http: &reqwest::Client,
    base: &str,
    reader: &mut PgConnection,
    journal: &Path,
    through: u64,
) -> Result<u32> {
    let mut file = OpenOptions::new().append(true).open(journal)?;
    for _ in 0..10 {
        writeln!(
            file,
            "{{\"event\":\"MaterialCollected\",\"timestamp\":\"2026-10-25T00:00:02Z\",\"Category\":\"Raw\",\"Name\":\"polonium\",\"Count\":1}}"
        )?;
    }
    file.sync_data()?;
    tokio::time::timeout(Duration::from_secs(4), async {
        let mut searches = 0;
        loop {
            children.check()?;
            let query = edda_search::search_material(
                reader,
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
            ensure!(query["coverage"]["status"] == "partial");
            ensure!(
                query["results"]
                    .as_array()
                    .context("missing results")?
                    .is_empty(),
                "uncommitted import became public"
            );
            searches += 1;
            let context: Value = http
                .get(format!("{base}/v1/commander/context"))
                .bearer_auth(READER)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            if context["processed_through"] == through {
                ensure!(
                    context["received_through"] == through && context["transport_gap"] == false
                );
                return Ok::<_, anyhow::Error>(searches);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

#[tokio::test]
#[ignore = "owned SQL API/collector/public-query progress during importer precommit sleep, SIGKILL, natural lease recovery and exact retry"]
async fn importer_crash_does_not_block_private_receipt_or_public_reads() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(60), run(Fault::Crash)).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "owned native PostgreSQL temp-file limit failure rolls back importer checkpoint, preserves receipt/reads and retries in the same worker"]
async fn temporary_file_limit_failure_rolls_back_and_same_worker_recovers() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(60), run(Fault::TempFile)).await??;
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fault {
    Crash,
    TempFile,
}
const FIRST_GATE: i64 = 7819400001234;
const RETRY_GATE: i64 = 7819400001235;
async fn checkpoint_waiting(db: &mut PgConnection, fault: Fault) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity a WHERE datname=current_database() AND application_name='edda-import-work' AND state='active' AND query LIKE 'UPDATE edda_ingestion.attempt SET state=%' AND (($1 AND wait_event='PgSleep') OR (NOT $1 AND EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.pid=a.pid AND l.locktype='advisory' AND NOT l.granted))))")
        .bind(fault == Fault::Crash).fetch_one(db).await?)
}
async fn run(fault: Fault) -> Result<()> {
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
    fs::write(&journal, b"{\"event\":\"Fileheader\"}\n{\"event\":\"Location\",\"SystemAddress\":42,\"StarPos\":[1,2,3],\"timestamp\":\"2026-10-25T00:00:01Z\"}\n")?;
    secret_file(&root.join("collector.token"), COLLECTOR.as_bytes())?;
    secret_file(&root.join("reader.token"), READER.as_bytes())?;
    let systems: Vec<Value> = (0..4).map(|n| json!({
        "system_address":(100+n).to_string(), "name":format!("Synthetic public {n}"),
        "provider":"edsm", "position_ly":{"x":n,"y":0,"z":0},
        "bodies":(0..BODIES).map(|body| common::body(body as u64, &format!("Synthetic {n} {body}"), json!([]), json!({"polonium":0.5}))).collect::<Vec<_>>()
    })).collect();
    let mut source = common::Extract::from_systems(&systems, "combined-recovery-synthetic")?;
    fs::rename(&source.0, root.join("sources/prepared"))?;
    source.0 = root.join("sources/prepared");
    let original_source = PreparedSource::inspect(&source.0)?;
    edda_ingestion::register_prepared_source(&mut admin, &original_source).await?;
    let job = edda_ingestion::enqueue(&mut admin, &request(0)).await?["job_id"]
        .as_str()
        .context("job missing")?
        .to_owned();
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_worker_login", database.name());
    let reader_login = format!("{}_query", database.name());
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
    edda_runtime::authorize_login(&mut admin, &reader_login, "reader").await?;
    let config = prepare_sql(&mut admin, root, &cluster, &database).await?;
    let mut reader =
        PgConnection::connect_with(&database.options().username(&reader_login)).await?;
    let mut children = Children::new(root.to_path_buf());
    let base = children.start_api(&bins.api, Some(&config)).await?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()?;
    children.start_collector(&bins.collector, &base)?;
    // Both owned faults occur at the final transaction checkpoint without
    // rewriting leases, work outcomes or source identity.
    if fault == Fault::Crash {
        sqlx::raw_sql("CREATE FUNCTION edda_ingestion.combined_pause() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_catalog.pg_sleep(6); RETURN NEW; END $$; REVOKE ALL ON FUNCTION edda_ingestion.combined_pause() FROM PUBLIC; CREATE TRIGGER combined_pause BEFORE UPDATE ON edda_ingestion.attempt FOR EACH ROW WHEN (NEW.state='complete') EXECUTE FUNCTION edda_ingestion.combined_pause();")
        .execute(&mut admin).await?;
    } else {
        let limit: String = sqlx::query_scalar("SHOW temp_file_limit")
            .fetch_one(&mut admin)
            .await?;
        ensure!(limit == "16MB", "owned fixture temp limit changed");
        for key in [FIRST_GATE, RETRY_GATE] {
            sqlx::query("SELECT pg_catalog.pg_advisory_lock($1)")
                .bind(key)
                .execute(&mut admin)
                .await?;
        }
        sqlx::raw_sql("CREATE FUNCTION edda_ingestion.combined_pause() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET work_mem='64kB' AS $$ BEGIN IF NEW.fence=1 THEN PERFORM pg_catalog.pg_advisory_xact_lock(7819400001234::bigint); BEGIN PERFORM n FROM pg_catalog.generate_series(1,2000000) n ORDER BY n DESC; EXCEPTION WHEN configuration_limit_exceeded THEN RAISE LOG 'combined_native_temp_limit_failure'; RAISE; END; ELSE PERFORM pg_catalog.pg_advisory_xact_lock(7819400001235::bigint); END IF; RETURN NEW; END $$; REVOKE ALL ON FUNCTION edda_ingestion.combined_pause() FROM PUBLIC; CREATE TRIGGER combined_pause BEFORE UPDATE ON edda_ingestion.attempt FOR EACH ROW WHEN (NEW.state='complete') EXECUTE FUNCTION edda_ingestion.combined_pause();")
            .execute(&mut admin).await?;
    }
    let mut failed = importer(
        &bins,
        &cluster,
        database.name(),
        &login,
        root,
        "fault-importer",
    )?;
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            ensure!(
                failed.try_wait()?.is_none(),
                "importer exited before fault boundary"
            );
            let paused = checkpoint_waiting(&mut admin, fault).await?;
            if paused {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    let fence: i64 = sqlx::query_scalar("SELECT fence FROM edda_ingestion.work WHERE id=$1")
        .bind(&job)
        .fetch_one(&mut admin)
        .await?;
    let before_fault =
        read_while_advancing(&mut children, &http, &base, &mut reader, &journal, 12).await?;
    let still_paused = checkpoint_waiting(&mut admin, fault).await?;
    ensure!(
        still_paused,
        "fault phase did not overlap observed receipt and searches"
    );
    if fault == Fault::Crash {
        failed.start_kill()?;
        let status = tokio::time::timeout(Duration::from_secs(3), failed.wait()).await??;
        ensure!(!status.success(), "fault importer was not killed");
    } else {
        sqlx::query("SELECT pg_catalog.pg_advisory_unlock($1)")
            .bind(FIRST_GATE)
            .execute(&mut admin)
            .await?;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                ensure!(failed.try_wait()?.is_none(), "temp failure terminated the worker");
                let retried: bool = sqlx::query_scalar("SELECT state='retry_wait' AND attempts=1 AND fence=$2 AND receipt IS NULL AND last_error='merge_or_source_verification_failed' FROM edda_ingestion.work WHERE id=$1")
                    .bind(&job).bind(fence).fetch_one(&mut admin).await?;
                if retried {return Ok::<_,anyhow::Error>(());}
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await??;
        let log_file = std::fs::File::open(cluster.root().join("postgres.log"))?;
        ensure!(
            log_file.metadata()?.len() <= 1048576,
            "owned PostgreSQL log exceeds proof bound"
        );
        let mut log = String::new();
        log_file.take(1048577).read_to_string(&mut log)?;
        let marker = log.lines().any(|line| {
            line.contains("LOG:") && line.contains("combined_native_temp_limit_failure")
        });
        // Match the native ERROR line independently of parameter-name quoting,
        // together with the caught configuration-limit marker.
        let native_limit = log.lines().any(|line| {
            line.contains("ERROR:")
                && line.contains("temporary file size exceeds")
                && line.contains("temp_file_limit")
        });
        ensure!(
            log.len() <= 1048576 && marker && native_limit,
            "native temp evidence absent: bytes={}, marker={}, native_limit={}, timeout={}, permission={}",
            log.len(),
            marker,
            native_limit,
            log.contains("statement timeout"),
            log.contains("permission denied")
        );
        let temporary: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_catalog.pg_ls_tmpdir()")
            .fetch_one(&mut admin)
            .await?;
        ensure!(
            temporary == 0 && edda_catalog::catalog_generation(&mut admin).await? == 0,
            "failed checkpoint retained temp files or published catalog data"
        );
        let rolled_back = edda_catalog::resource_counts(&mut admin).await?;
        ensure!(
            rolled_back["systems"] == 0
                && rolled_back["body_identities"] == 0
                && rolled_back["body_observations"] == 0,
            "failed temporary-file checkpoint published catalog rows"
        );
        let no_checkpoint: bool = sqlx::query_scalar("SELECT state='retry_wait' AND checkpoint IS NULL FROM edda_ingestion.attempt WHERE job_id=$1 AND fence=$2")
            .bind(&job).bind(fence).fetch_one(&mut admin).await?;
        ensure!(
            no_checkpoint && PreparedSource::inspect(&source.0)?.id() == original_source.id(),
            "temporary-file failure retained a checkpoint or changed the immutable source"
        );
    }
    let after_fault =
        read_while_advancing(&mut children, &http, &base, &mut reader, &journal, 22).await?;
    let mut restarted = if fault == Fault::Crash {
        tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let absent: bool = sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE datname=current_database() AND application_name='edda-import-work')")
                .fetch_one(&mut admin).await?;
            if absent { return Ok::<_, anyhow::Error>(()); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        }).await??;
        ensure!(edda_catalog::catalog_generation(&mut admin).await? == 0);
        let durable: bool = sqlx::query_scalar("SELECT state='leased' AND receipt IS NULL AND fence=$2 FROM edda_ingestion.work WHERE id=$1")
        .bind(&job).bind(fence).fetch_one(&mut admin).await?;
        ensure!(
            durable,
            "failed import published a completion or changed its durable fence"
        );
        sqlx::raw_sql("DROP TRIGGER combined_pause ON edda_ingestion.attempt; DROP FUNCTION edda_ingestion.combined_pause();")
        .execute(&mut admin).await?;
        importer(
            &bins,
            &cluster,
            database.name(),
            &login,
            root,
            "recovery-importer",
        )?
    } else {
        // The same process must claim its normal delayed retry. Its second
        // checkpoint waits only to keep the post-failure read phase observable.
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                ensure!(failed.try_wait()?.is_none());
                let retrying: bool = sqlx::query_scalar("SELECT state='leased' AND attempts=2 AND fence>$2 FROM edda_ingestion.work WHERE id=$1")
                    .bind(&job).bind(fence).fetch_one(&mut admin).await?;
                if retrying && checkpoint_waiting(&mut admin, fault).await? {return Ok::<_,anyhow::Error>(());}
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await??;
        sqlx::query("SELECT pg_catalog.pg_advisory_unlock($1)")
            .bind(RETRY_GATE)
            .execute(&mut admin)
            .await?;
        failed
    };
    let mut recovery_searches = 0;
    tokio::time::timeout(Duration::from_secs(18), async {
        loop {
            children.check()?;
            ensure!(
                restarted.try_wait()?.is_none(),
                "recovery worker exited before completion"
            );
            let query = edda_search::search_material(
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
            ensure!(query["coverage"]["status"] == "partial");
            recovery_searches += 1;
            let ready = http.get(format!("{base}/health/ready")).send().await?;
            ensure!(
                ready.status().is_success(),
                "private API readiness lost during importer recovery"
            );
            let complete: bool =
                sqlx::query_scalar("SELECT state='complete' FROM edda_ingestion.work WHERE id=$1")
                    .bind(&job)
                    .fetch_one(&mut admin)
                    .await?;
            if complete {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await??;
    let row = sqlx::query("SELECT fence,attempts FROM edda_ingestion.work WHERE id=$1")
        .bind(&job)
        .fetch_one(&mut admin)
        .await?;
    ensure!(row.get::<i64, _>("fence") > fence && row.get::<i32, _>("attempts") == 2);
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT state FROM edda_ingestion.attempt WHERE job_id=$1 ORDER BY fence",
    )
    .bind(&job)
    .fetch_all(&mut admin)
    .await?;
    ensure!(
        states
            == [
                if fault == Fault::Crash {
                    "expired"
                } else {
                    "retry_wait"
                },
                "complete"
            ]
    );
    if fault == Fault::TempFile {
        sqlx::raw_sql("DROP TRIGGER combined_pause ON edda_ingestion.attempt; DROP FUNCTION edda_ingestion.combined_pause();").execute(&mut admin).await?;
    }
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == 1);
    let counts = edda_catalog::resource_counts(&mut admin).await?;
    ensure!(counts["systems"] == 4 && counts["body_observations"] == 4 * BODIES);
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
    ensure!(
        final_query["results"]
            .as_array()
            .context("missing results")?
            .len()
            == 10,
        "completed recovered import is unavailable to the restricted reader"
    );
    let inventory: Value = http
        .get(format!("{base}/v1/commander/inventory"))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(inventory["materials"]["Raw"]["polonium"] == 20);
    let indexed: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut admin)
        .await?;
    ensure!(
        indexed == 22,
        "private raw acceptance duplicated or lost records"
    );
    let pid = i32::try_from(restarted.id().context("recovery worker exited")?)?;
    ensure!(unsafe { libc::kill(pid, libc::SIGINT) } == 0);
    ensure!(
        tokio::time::timeout(Duration::from_secs(5), restarted.wait())
            .await??
            .success()
    );
    children.stop_all().await?;
    children.assert_sanitized(COLLECTOR, READER)?;
    children.assert_sanitized(INTEREST, READER)?;
    for label in ["fault-importer", "recovery-importer"] {
        if fault == Fault::TempFile && label == "recovery-importer" {
            continue;
        }
        let log = fs::read(root.join(format!("{label}.log")))?;
        ensure!(log.len() <= 1048576);
        for secret in [COLLECTOR, READER, INTEREST] {
            ensure!(
                !log.windows(secret.len())
                    .any(|bytes| bytes == secret.as_bytes())
            );
        }
    }
    drop(reader);
    drop(admin);
    cluster.stop().await?;
    let root_path = root.to_path_buf();
    let cluster_path = cluster.root().to_path_buf();
    drop(children);
    drop(source);
    drop(resource);
    drop(cluster);
    ensure!(
        !root_path.exists() && !cluster_path.exists(),
        "owned recovery fixture cleanup incomplete"
    );
    println!(
        "owned combined {fault:?} recovery passed: searches before fault={before_fault}, after fault={after_fault}, during recovery={recovery_searches}; private records=22; completed public jobs=1; attempts=2; cleanup verified"
    );
    Ok(())
}
