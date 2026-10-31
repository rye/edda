//! Bounded owned source-budget pressure; never fills a host filesystem.
use super::*;

async fn work(db: &mut PgConnection, job: &str) -> Result<Value> {
    Ok(
        sqlx::query_scalar("SELECT pg_catalog.to_jsonb(w) FROM edda_ingestion.work w WHERE id=$1")
            .bind(job)
            .fetch_one(db)
            .await?,
    )
}

#[tokio::test]
#[ignore = "owned restricted lease expiration/fencing remains available while resource admission pauses new claims"]
async fn expired_lease_maintenance_remains_available_under_resource_pressure() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let mut resource = resources::ResourceFixture::install(&mut admin).await?;
    let source = common::Extract::from_system(
        json!({"system_address":"100","name":"Expiry fixture","provider":"edsm","position_ly":{"x":0,"y":0,"z":0},"bodies":[common::body(1,"Expiry body",json!([]),json!({"polonium":0.5}))]}),
        "pressure-expiry-source",
    )?;
    edda_ingestion::register_prepared_source(&mut admin, &PreparedSource::inspect(&source.0)?)
        .await?;
    let mut req = request(0);
    req.systems = [SystemAddress::new(100)].into_iter().collect();
    let job = edda_ingestion::enqueue(&mut admin, &req).await?["job_id"]
        .as_str()
        .context("job absent")?
        .to_owned();
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_expiry_worker", database.name());
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
    let mut runtime = PgConnection::connect_with(&database.options().username(&login)).await?;
    let lease = edda_ingestion::claim(&mut runtime, "expiring-worker", 1)
        .await?
        .context("lease absent")?;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    resource.policy.max_source_bytes = 1;
    edda_ingestion::configure_resource_policy(&mut admin, &resource.policy).await?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await?["allowed"] == false);
    let paused = edda_ingestion::run_one(&mut runtime, "paused-replacement").await?;
    ensure!(paused["resource_paused"] == true && paused["lease_acquired"] == false);
    let state = work(&mut admin, &job).await?;
    ensure!(
        state["state"] == "retry_wait"
            && state["attempts"] == 1
            && state["fence"] == lease.fence + 1
            && state["lease_until"].is_null()
    );
    let attempts: Vec<String> =
        sqlx::query_scalar("SELECT state FROM edda_ingestion.attempt WHERE job_id=$1")
            .bind(&job)
            .fetch_all(&mut admin)
            .await?;
    ensure!(attempts == ["expired"]);
    ensure!(
        edda_ingestion::finish(&mut runtime, &lease).await.is_err(),
        "expired worker committed during resource pause"
    );
    runtime.ping().await?;
    ensure!(
        PreparedSource::inspect(&source.0).is_ok()
            && edda_catalog::catalog_generation(&mut admin).await? == 0
    );
    cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned source-budget pressure keeps restricted worker idle, private SQL receipt and public reads live, then resumes the same worker"]
async fn source_pressure_pauses_worker_without_blocking_receipts_and_resumes_without_restart()
-> Result<()> {
    tokio::time::timeout(Duration::from_secs(75), run()).await??;
    Ok(())
}
async fn run() -> Result<()> {
    let bins = binaries().await?;
    let mut cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let mut resource = resources::ResourceFixture::install(&mut admin).await?;
    let root = resource.root.clone();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    fs::create_dir(root.join("journals"))?;
    let journal = root.join("journals/Journal.2026-10-31.01.log");
    fs::write(&journal, b"{\"event\":\"Fileheader\"}\n{\"event\":\"Location\",\"SystemAddress\":42,\"StarPos\":[1,2,3],\"timestamp\":\"2026-10-31T00:00:00Z\"}\n")?;
    secret_file(&root.join("collector.token"), COLLECTOR.as_bytes())?;
    secret_file(&root.join("reader.token"), READER.as_bytes())?;
    let seed = common::Extract::from_system(
        json!({"system_address":"999","name":"Protected identity","provider":"edsm","position_ly":{"x":10000,"y":0,"z":0},"bodies":[]}),
        "pressure-protected-seed",
    )?;
    edda_catalog::load_extract(&mut admin, &seed.0).await?;
    let generation = edda_catalog::catalog_generation(&mut admin).await?;
    let protected = edda_catalog::resource_counts(&mut admin).await?;
    let systems: Vec<_> = (0..4).map(|n| json!({"system_address":(100+n).to_string(),"name":format!("Pressure public {n}"),"provider":"edsm","position_ly":{"x":n,"y":0,"z":0},"bodies":(0..BODIES).map(|b|common::body(b as u64,&format!("Pressure {n} {b}"),json!([]),json!({"polonium":0.5}))).collect::<Vec<_>>()})).collect();
    let mut source = common::Extract::from_systems(&systems, "pressure-prepared-source")?;
    fs::rename(&source.0, root.join("sources/prepared"))?;
    source.0 = root.join("sources/prepared");
    let prepared = PreparedSource::inspect(&source.0)?;
    let source_id = prepared.id().to_owned();
    edda_ingestion::register_prepared_source(&mut admin, &prepared).await?;
    let job = edda_ingestion::enqueue(&mut admin, &request(0)).await?["job_id"]
        .as_str()
        .context("job absent")?
        .to_owned();
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_pressure_worker", database.name());
    let reader_login = format!("{}_pressure_reader", database.name());
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
    edda_runtime::authorize_login(&mut admin, &reader_login, "reader").await?;
    let config = prepare_sql(&mut admin, &root, &cluster, &database).await?;
    let mut runtime = PgConnection::connect_with(&database.options().username(&login)).await?;
    edda_runtime::verify_importer_service(&mut runtime).await?;
    let initial_work = work(&mut admin, &job).await?;
    let observation: Value = sqlx::query_scalar(
        "SELECT pg_catalog.to_jsonb(o) FROM edda_ingestion.resource_observation o",
    )
    .fetch_one(&mut admin)
    .await?;
    // Force the real final admission trigger to observe invalidated measurement
    // after preflight. Its refusal must roll back both invalidation and claim.
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.pressure_race() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$ BEGIN UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton; RETURN NEW; END $$; REVOKE ALL ON FUNCTION edda_ingestion.pressure_race() FROM PUBLIC; CREATE TRIGGER a_pressure_race BEFORE UPDATE ON edda_ingestion.work FOR EACH ROW WHEN (NEW.state='leased') EXECUTE FUNCTION edda_ingestion.pressure_race();")
        .execute(&mut admin).await?;
    let raced = edda_ingestion::run_one(&mut runtime, "race-worker").await?;
    ensure!(
        raced["state"] == "idle"
            && raced["reason"] == "resource_observation_unknown"
            && raced["lease_acquired"] == false
    );
    let after: Value = sqlx::query_scalar(
        "SELECT pg_catalog.to_jsonb(o) FROM edda_ingestion.resource_observation o",
    )
    .fetch_one(&mut admin)
    .await?;
    ensure!(
        after == observation && work(&mut admin, &job).await? == initial_work,
        "raced resource refusal changed durable work or measurement"
    );
    sqlx::raw_sql("DROP TRIGGER a_pressure_race ON edda_ingestion.work; CREATE OR REPLACE FUNCTION edda_ingestion.pressure_race() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$ BEGIN RAISE EXCEPTION 'unrelated_test_failure'; END $$; CREATE TRIGGER a_pressure_race BEFORE UPDATE ON edda_ingestion.work FOR EACH ROW WHEN (NEW.state='leased') EXECUTE FUNCTION edda_ingestion.pressure_race();")
        .execute(&mut admin).await?;
    ensure!(
        edda_ingestion::run_one(&mut runtime, "failed-worker")
            .await
            .is_err(),
        "unrelated SQL failure became an idle resource pause"
    );
    runtime.ping().await?;
    ensure!(work(&mut admin, &job).await? == initial_work);
    sqlx::raw_sql("DROP TRIGGER a_pressure_race ON edda_ingestion.work; DROP FUNCTION edda_ingestion.pressure_race();").execute(&mut admin).await?;
    // Set an owned source budget before the bounded allocation. Clearing the
    // pressure later removes only that allocation, without relaxing policy.
    let used = tree_bytes(&root.join("sources"))?;
    resource.policy.max_source_bytes = used + 16 * 1024 * 1024;
    edda_ingestion::configure_resource_policy(&mut admin, &resource.policy).await?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await?["allowed"] == true);
    let filler = root.join("sources/owned-pressure-padding");
    let mut padding = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&filler)?;
    for _ in 0..20 {
        padding.write_all(&vec![0u8; 1024 * 1024])?;
    }
    padding.sync_all()?;
    drop(padding);
    let high = edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(high["allowed"] == false && high["pressure_latched"] == true);
    ensure!(
        edda_ingestion::claim(&mut runtime, "paused-direct-claim", 10)
            .await?
            .is_none()
    );
    ensure!(work(&mut admin, &job).await? == initial_work);
    let denied = sqlx::query("UPDATE edda_ingestion.work SET state='leased',source_id=$2,worker_id='direct-worker',lease_until=clock_timestamp()+interval '10 seconds',fence=fence+1,attempts=attempts+1 WHERE id=$1")
        .bind(&job).bind(&source_id).execute(&mut runtime).await.err().context("direct SQL bypassed admission trigger")?;
    ensure!(denied.to_string().contains("resource admission refused"));
    let mut children = Children::new(root.clone());
    let base = children.start_api(&bins.api, Some(&config)).await?;
    children.start_collector(&bins.collector, &base)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut worker = recovery::importer(
        &bins,
        &cluster,
        database.name(),
        &login,
        &root,
        "pressure-worker",
    )?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            ensure!(
                worker.try_wait()?.is_none(),
                "resource pressure terminated the worker"
            );
            let log = fs::read_to_string(root.join("pressure-worker.log"))?;
            ensure!(log.len() < 1048576);
            if log.matches("\"resource_paused\":true").count() >= 2 {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    let mut reader =
        PgConnection::connect_with(&database.options().username(&reader_login)).await?;
    let searches =
        recovery::read_while_advancing(&mut children, &http, &base, &mut reader, &journal, 12)
            .await?;
    ensure!(worker.try_wait()?.is_none() && work(&mut admin, &job).await? == initial_work);
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == generation
            && edda_catalog::resource_counts(&mut admin).await? == protected
    );
    ensure!(
        PreparedSource::inspect(&source.0)?.manifest_hash() == prepared.manifest_hash(),
        "pressure changed the protected source"
    );
    fs::remove_file(&filler)?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await?["allowed"] == true);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            ensure!(
                worker.try_wait()?.is_none(),
                "worker exited before resumed completion"
            );
            children.check()?;
            if work(&mut admin, &job).await?["state"] == "complete" {
                return Ok::<_, anyhow::Error>(());
            }
            ensure!(
                http.get(format!("{base}/health/ready"))
                    .send()
                    .await?
                    .status()
                    .is_success()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    let completed = work(&mut admin, &job).await?;
    ensure!(completed["attempts"] == 1 && completed["fence"] == 1);
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == generation + 1);
    let counts = edda_catalog::resource_counts(&mut admin).await?;
    ensure!(counts["systems"] == 5 && counts["body_observations"] == 4 * BODIES);
    let inventory: Value = http
        .get(format!("{base}/v1/commander/inventory"))
        .bearer_auth(READER)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(inventory["materials"]["Raw"]["polonium"] == 10);
    let indexed: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut admin)
        .await?;
    ensure!(indexed == 12);
    let pid = i32::try_from(worker.id().context("owned worker exited")?)?;
    ensure!(unsafe { libc::kill(pid, libc::SIGINT) } == 0);
    ensure!(
        tokio::time::timeout(Duration::from_secs(5), worker.wait())
            .await??
            .success()
    );
    children.stop_all().await?;
    children.assert_sanitized(COLLECTOR, READER)?;
    children.assert_sanitized(INTEREST, READER)?;
    let log = fs::read_to_string(root.join("pressure-worker.log"))?;
    ensure!(
        log.len() < 1048576
            && ![COLLECTOR, READER, INTEREST]
                .iter()
                .any(|secret| log.contains(secret))
    );
    drop(reader);
    drop(runtime);
    drop(admin);
    cluster.stop().await?;
    let cluster_path = cluster.root().to_path_buf();
    drop(children);
    drop(source);
    drop(seed);
    drop(resource);
    drop(cluster);
    ensure!(
        !root.exists() && !cluster_path.exists(),
        "owned pressure fixture cleanup incomplete"
    );
    println!(
        "owned source pressure passed: searches during pause={searches}; private records=12; one public attempt after same-worker resume; protected identities/source retained; direct SQL and raced trigger refusal verified; cleanup verified"
    );
    Ok(())
}
