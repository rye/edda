//! A per-child file-size limit produces EFBIG without exhausting a host volume.
use super::*;
use std::{ffi::CString, os::unix::ffi::OsStrExt};
use tokio::process::{Child, Command};

fn extract(
    binary: &Path,
    cluster: &IsolatedPostgres,
    database: &str,
    root: &Path,
    input: &Path,
    limited: bool,
) -> Result<Child> {
    let log = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(root.join(if limited {
            "limited-extract.log"
        } else {
            "retry-extract.log"
        }))?;
    let mut command = Command::new(binary);
    command
        .env_clear()
        .env("LC_ALL", "C")
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", cluster.options().get_port().to_string())
        .env("PGUSER", cluster.options().get_username())
        .env("PGPASSFILE", root.join("no-password-file"))
        .env("PGSERVICEFILE", root.join("no-service-file"))
        .env("PGCONNECT_TIMEOUT", "2")
        .env("PGSSLMODE", "disable")
        .args([
            "--database",
            database,
            "--source",
            "spansh",
            "--resource-seconds",
            "30",
            "--input",
        ])
        .arg(input)
        .arg("--center-file")
        .arg(root.join("center.json"))
        .arg("--output-dir")
        .arg(root.join("sources/prepared-output"))
        .arg("--resource-staging-dir")
        .arg(root.join("staging/prepared-output"))
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true);
    if limited {
        // Only async-signal-safe syscalls run between fork and exec. Ignoring
        // SIGXFSZ lets the extractor receive an actual EFBIG write error and
        // exercise its ordinary error/owned-staging cleanup path.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: 8192,
                    rlim_max: 8192,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    Ok(command.spawn()?)
}
async fn open_gate(path: &Path, child: &mut Child) -> Result<std::fs::File> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            ensure!(
                child.try_wait()?.is_none(),
                "limited extractor exited before gated input"
            );
            match OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
            {
                Ok(file) => return Ok(file),
                Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {}
                Err(error) => return Err(error.into()),
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?
}
async fn write_gate(file: &mut std::fs::File, bytes: &[u8]) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut offset = 0;
        while offset < bytes.len() {
            match file.write(&bytes[offset..]) {
                Ok(0) => anyhow::bail!("gated source write made no progress"),
                Ok(size) => offset += size,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    tokio::time::sleep(Duration::from_millis(5)).await
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
#[ignore = "owned extractor EFBIG output failure, retained reservation, explicit recovery/retry and independent SQL receipt/public reads"]
async fn extractor_write_failure_preserves_reservation_and_private_progress_then_recovers()
-> Result<()> {
    tokio::time::timeout(Duration::from_secs(75), run()).await??;
    Ok(())
}
async fn run() -> Result<()> {
    let bins = binaries().await?;
    let extractor = bins.importer.with_file_name("edda-importer");
    ensure!(extractor.is_file(), "build edda-importer --bins first");
    let mut cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let resource = resources::ResourceFixture::install(&mut admin).await?;
    let root = resource.root.clone();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    fs::create_dir(root.join("journals"))?;
    let journal = root.join("journals/Journal.2026-10-31.01.log");
    fs::write(&journal,b"{\"event\":\"Fileheader\"}\n{\"event\":\"Location\",\"SystemAddress\":42,\"StarPos\":[1,2,3],\"timestamp\":\"2026-10-31T00:00:00Z\"}\n")?;
    fs::write(root.join("center.json"), b"{\"x\":0,\"y\":0,\"z\":0}")?;
    secret_file(&root.join("collector.token"), COLLECTOR.as_bytes())?;
    secret_file(&root.join("reader.token"), READER.as_bytes())?;
    let seed = common::Extract::from_system(
        json!({"system_address":"999","name":"Protected storage identity","provider":"edsm","position_ly":{"x":10000,"y":0,"z":0},"bodies":[]}),
        "storage-protected-seed",
    )?;
    edda_catalog::load_extract(&mut admin, &seed.0).await?;
    let generation = edda_catalog::catalog_generation(&mut admin).await?;
    let protected = edda_catalog::resource_counts(&mut admin).await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_storage_worker", database.name());
    let reader_login = format!("{}_storage_reader", database.name());
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
    edda_runtime::authorize_login(&mut admin, &reader_login, "reader").await?;
    let config = prepare_sql(&mut admin, &root, &cluster, &database).await?;
    let mut children = Children::new(root.clone());
    let base = children.start_api(&bins.api, Some(&config)).await?;
    children.start_collector(&bins.collector, &base)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut reader =
        PgConnection::connect_with(&database.options().username(&reader_login)).await?;
    let fifo = root.join("gated-input.json");
    let fifo_name = CString::new(fifo.as_os_str().as_bytes())?;
    ensure!(
        unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) } == 0,
        "create owned gated input"
    );
    let mut failed = extract(&extractor, &cluster, database.name(), &root, &fifo, true)?;
    let mut gate = open_gate(&fifo, &mut failed).await?;
    gate.write_all(b"[\n")?;
    ensure!(root.join("staging/prepared-output/systems.jsonl").is_file());
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM edda_ingestion.resource_reservation")
            .fetch_all(&mut admin)
            .await?;
    ensure!(
        ids.len() == 1,
        "limited extractor did not retain exactly one measured commitment"
    );
    let before_failure =
        recovery::read_while_advancing(&mut children, &http, &base, &mut reader, &journal, 12)
            .await?;
    ensure!(
        failed.try_wait()?.is_none(),
        "extractor did not overlap private receipt/public reads"
    );
    let system = json!({"id64":42,"name":"Storage retry public","coords":{"x":0,"y":0,"z":0},"bodies":(0..128).map(|b|json!({"bodyId":b,"name":format!("Storage body {b}"),"isLandable":true,"materials":{"Polonium":1.1}})).collect::<Vec<_>>()});
    let payload = format!("{}\n]", serde_json::to_string(&system)?);
    write_gate(&mut gate, payload.as_bytes()).await?;
    drop(gate);
    let status = tokio::time::timeout(Duration::from_secs(8), failed.wait()).await??;
    ensure!(
        status.code() == Some(1),
        "limited extractor did not return its ordinary write error"
    );
    let failure = fs::read_to_string(root.join("limited-extract.log"))?;
    ensure!(
        failure.len() < 8192 && failure.contains(&format!("os error {}", libc::EFBIG)),
        "extractor failed without the injected OS output error"
    );
    ensure!(
        !root.join("sources/prepared-output").exists()
            && !root.join("staging/prepared-output").exists(),
        "failed output was published or owned scratch survived"
    );
    let retained: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM edda_ingestion.resource_reservation")
            .fetch_all(&mut admin)
            .await?;
    ensure!(
        retained == ids,
        "write failure silently released/replaced its acquisition commitment"
    );
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == generation
            && edda_catalog::resource_counts(&mut admin).await? == protected
    );
    let references: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.source_reference")
            .fetch_one(&mut admin)
            .await?;
    ensure!(
        references == 0,
        "failed preparation registered a public source"
    );
    let after_failure =
        recovery::read_while_advancing(&mut children, &http, &base, &mut reader, &journal, 22)
            .await?;
    // Recovery is explicit: inspect absent owned output/scratch, release only
    // this exact commitment, observe capacity, then retry without the fault.
    edda_ingestion::release_resources(&mut admin, ids[0].parse()?).await?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await?["allowed"] == true);
    let input = root.join("retry-input.json");
    fs::write(&input, format!("[\n{payload}"))?;
    let mut retry = extract(&extractor, &cluster, database.name(), &root, &input, false)?;
    ensure!(
        tokio::time::timeout(Duration::from_secs(8), retry.wait())
            .await??
            .success(),
        "explicit extraction retry failed"
    );
    let prepared = PreparedSource::inspect(&root.join("sources/prepared-output"))?;
    ensure!(prepared.bodies() == 128 && prepared.systems().len() == 1);
    let reservations: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.resource_reservation")
            .fetch_one(&mut admin)
            .await?;
    ensure!(reservations == 0 && edda_catalog::catalog_generation(&mut admin).await? == generation);
    ensure!(edda_ingestion::observe_resources(&mut admin).await?["allowed"] == true);
    edda_ingestion::register_prepared_source(&mut admin, &prepared).await?;
    let mut req = request(0);
    req.systems = [SystemAddress::new(42)].into_iter().collect();
    let job = edda_ingestion::enqueue(&mut admin, &req).await?["job_id"]
        .as_str()
        .context("job absent")?
        .to_owned();
    let mut worker = recovery::importer(
        &bins,
        &cluster,
        database.name(),
        &login,
        &root,
        "storage-retry-worker",
    )?;
    tokio::time::timeout(Duration::from_secs(10),async {
        loop {
            children.check()?;
            ensure!(worker.try_wait()?.is_none(),"recovery worker exited");
            let done: bool = sqlx::query_scalar("SELECT state='complete' AND attempts=1 AND fence=1 FROM edda_ingestion.work WHERE id=$1").bind(&job).fetch_one(&mut admin).await?;
            if done {return Ok::<_,anyhow::Error>(());}
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == generation + 1);
    let counts = edda_catalog::resource_counts(&mut admin).await?;
    ensure!(counts["systems"] == 2 && counts["body_observations"] == 128);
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
    ensure!(indexed == 22);
    let pid = i32::try_from(worker.id().context("worker exited")?)?;
    ensure!(unsafe { libc::kill(pid, libc::SIGINT) } == 0);
    ensure!(
        tokio::time::timeout(Duration::from_secs(5), worker.wait())
            .await??
            .success()
    );
    children.stop_all().await?;
    children.assert_sanitized(COLLECTOR, READER)?;
    children.assert_sanitized(INTEREST, READER)?;
    for name in [
        "limited-extract.log",
        "retry-extract.log",
        "storage-retry-worker.log",
    ] {
        let log = fs::read_to_string(root.join(name))?;
        ensure!(
            log.len() < 1048576
                && ![COLLECTOR, READER, INTEREST]
                    .iter()
                    .any(|secret| log.contains(secret))
        );
    }
    drop(reader);
    drop(admin);
    cluster.stop().await?;
    let cluster_path = cluster.root().to_path_buf();
    drop(children);
    drop(seed);
    drop(resource);
    drop(cluster);
    ensure!(
        !root.exists() && !cluster_path.exists(),
        "owned storage-failure fixture cleanup incomplete"
    );
    println!(
        "owned extractor EFBIG recovery passed: searches before error={before_failure}, after error={after_failure}; private records=22; reservation retained then explicitly recovered; published source only after retry; one public attempt; cleanup verified"
    );
    Ok(())
}
