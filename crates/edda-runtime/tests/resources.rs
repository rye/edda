#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_runtime::RoleSet;
use edda_test_support::TestDatabase;
use serde_json::Value;
use sqlx::{Connection, PgConnection};

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL resource-policy/actual-filesystem proof"]
async fn bounded_resource_admission_is_explicit_fresh_local_and_non_destructive() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let unconfigured = edda_ingestion::resource_admission(&mut admin, 0, 0, 0).await?;
    ensure!(unconfigured["reason"] == "resource_policy_unconfigured");
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    let mut names = roles.names();
    names.push(login.clone());
    database.register_role_cleanup(names)?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
    let mut runtime = PgConnection::connect_with(&database.options().username(&login)).await?;
    edda_runtime::verify_importer_service(&mut runtime).await?;
    let paused = edda_ingestion::run_one(&mut runtime, "unconfigured-worker").await?;
    ensure!(
        paused["resource_paused"] == true
            && paused["reason"] == "resource_policy_unconfigured"
            && paused["lease_acquired"] == false
    );
    ensure!(
        edda_ingestion::run_one(&mut runtime, "invalid worker")
            .await
            .is_err()
    );
    ensure!(
        edda_ingestion::reserve_resources(&mut runtime, 1024, 30).await?["reason"]
            == "resource_policy_unconfigured"
    );
    let mut fixture = resources::ResourceFixture::install(&mut admin).await?;
    std::fs::write(fixture.policy.source_root.join("source"), vec![0u8; 1234])?;
    std::fs::write(fixture.policy.staging_root.join("stage"), vec![0u8; 4321])?;
    let actual = edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(
        actual["source_used_bytes"] == 1234
            && actual["staging_used_bytes"] == 4321
            && actual["filesystem_available_bytes"]
                .as_i64()
                .is_some_and(|n| n > 0)
            && actual["database_bytes"].as_i64().is_some_and(|n| n > 0)
    );
    let raw = serde_json::to_string(&actual)?;
    ensure!(
        !raw.contains(fixture.root.to_str().unwrap())
            && !raw.contains(&fixture.policy.pg_system_identifier)
    );
    for table in [
        "resource_policy",
        "resource_observation",
        "resource_reservation",
    ] {
        ensure!(
            sqlx::query(&format!("SELECT * FROM edda_ingestion.{table}"))
                .fetch_all(&mut runtime)
                .await
                .is_err()
        );
    }
    sqlx::query(&format!(
        "GRANT SELECT(source_root) ON edda_ingestion.resource_policy TO {login}"
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        edda_runtime::verify_importer_service(&mut runtime)
            .await
            .is_err(),
        "stale column-only resource path read escaped startup audit"
    );
    sqlx::query(&format!(
        "REVOKE SELECT(source_root) ON edda_ingestion.resource_policy FROM {login}"
    ))
    .execute(&mut admin)
    .await?;
    sqlx::query(&format!(
        "GRANT UPDATE(valid) ON edda_ingestion.resource_observation TO {}",
        roles.importer_runtime
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        edda_runtime::configure_roles(&mut admin, &roles)
            .await
            .is_err(),
        "stale capability observation mutation escaped configuration audit"
    );
    sqlx::query(&format!(
        "REVOKE UPDATE(valid) ON edda_ingestion.resource_observation FROM {}",
        roles.importer_runtime
    ))
    .execute(&mut admin)
    .await?;
    edda_runtime::verify_importer_service(&mut runtime).await?;
    ensure!(
        sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=true")
            .execute(&mut runtime)
            .await
            .is_err()
    );
    let token = edda_ingestion::reserve_resources(&mut runtime, 1024, 30).await?;
    ensure!(token["allowed"] == true);
    let second = edda_ingestion::reserve_resources(&mut runtime, 1024, 30).await?;
    ensure!(second["allowed"] == true);
    ensure!(
        edda_ingestion::reserve_resources(&mut runtime, 1024, 30).await?["reason"]
            == "resource_reservation_cap"
    );
    let id = token["reservation_id"]
        .as_str()
        .context("token missing")?
        .parse()?;
    edda_ingestion::release_resources(&mut runtime, id).await?;
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_observation_unknown"
    );
    edda_ingestion::release_resources(
        &mut runtime,
        second["reservation_id"].as_str().unwrap().parse()?,
    )
    .await?;
    edda_ingestion::observe_resources(&mut admin).await?;
    let source_target = fixture.policy.source_root.join("acquired");
    let stage_target = fixture.policy.staging_root.join("acquired");
    ensure!(
        edda_ingestion::begin_acquisition(
            &mut admin,
            &fixture.root.join("outside"),
            &stage_target,
            1024,
            30
        )
        .await
        .is_err()
    );
    let guard =
        edda_ingestion::begin_acquisition(&mut admin, &source_target, &stage_target, 1024, 30)
            .await?;
    guard.check_progress(1024, 1024)?;
    ensure!(guard.check_progress(1025, 0).is_err());
    std::fs::create_dir(&stage_target)?;
    std::fs::write(stage_target.join("partial"), b"bounded")?;
    edda_ingestion::validate_acquisition(&mut admin, &guard).await?;
    edda_ingestion::finish_acquisition(&mut admin, guard).await?;
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_observation_unknown"
    );
    edda_ingestion::observe_resources(&mut admin).await?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&fixture.root, fixture.policy.source_root.join("escape"))?;
        ensure!(
            edda_ingestion::begin_acquisition(
                &mut admin,
                &fixture.policy.source_root.join("escape/target"),
                &stage_target,
                1024,
                30
            )
            .await
            .is_err()
        );
        std::fs::remove_file(fixture.policy.source_root.join("escape"))?;
    }
    let expiring =
        edda_ingestion::begin_acquisition(&mut admin, &source_target, &stage_target, 1024, 1)
            .await?;
    let expired_id = expiring.id();
    drop(expiring);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_reservation_expired"
    );
    edda_ingestion::release_resources(&mut runtime, expired_id).await?;
    edda_ingestion::observe_resources(&mut admin).await?;
    sqlx::query("UPDATE edda_ingestion.resource_observation SET observed_at=clock_timestamp()-interval '301 seconds'").execute(&mut admin).await?;
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_observation_stale"
    );
    let paused = edda_ingestion::run_one(&mut runtime, "stale-worker").await?;
    ensure!(
        paused["state"] == "idle"
            && paused["resource_paused"] == true
            && paused["reason"] == "resource_observation_stale"
    );
    edda_ingestion::observe_resources(&mut admin).await?;
    sqlx::query("UPDATE edda_ingestion.resource_observation SET pg_started_at=pg_started_at-interval '1 second'").execute(&mut admin).await?;
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_database_host_unverified"
    );
    // Failure invalidates before IO, so a formerly fresh observation cannot pass.
    fixture.policy.pg_system_identifier = "0".into();
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await.is_err());
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_observation_unknown"
    );
    fixture.policy.pg_system_identifier = edda_ingestion::local_resource_identity(&mut admin)
        .await?["pg_system_identifier"]
        .as_str()
        .unwrap()
        .into();
    fixture.policy.max_tree_entries = 1;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    std::fs::write(fixture.policy.source_root.join("second"), b"two")?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await.is_err());
    fixture.policy.max_tree_entries = 1000;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    edda_ingestion::observe_resources(&mut admin).await?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/", fixture.policy.staging_root.join("unsafe"))?;
        ensure!(edda_ingestion::observe_resources(&mut admin).await.is_err());
        std::fs::remove_file(fixture.policy.staging_root.join("unsafe"))?;
    }
    // All retained public queries remain independent while admission is unknown.
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut runtime)
        .await?;
    ensure!(count == 0);
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == 0);
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL resource hysteresis and direct-SQL proof"]
async fn pressure_is_committed_by_observation_and_hard_runtime_gates_cannot_be_bypassed()
-> Result<()> {
    let mut database = TestDatabase::create().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let mut fixture = resources::ResourceFixture::install(&mut admin).await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    let mut names = roles.names();
    names.push(login.clone());
    database.register_role_cleanup(names)?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
    let mut runtime = PgConnection::connect_with(&database.options().username(&login)).await?;
    // Explicit test tuning relative to measured allocated bytes (no live defaults).
    let size: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(&mut admin)
        .await?;
    fixture.policy.max_database_bytes = (size as u64) * 100 / 80;
    fixture.policy.high_percent = 75;
    fixture.policy.low_percent = 65;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    let high = edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(
        high["pressure_latched"] == true
            && high["allowed"] == false
            && high["target_to_low_bytes"].as_i64().unwrap() > 0
    );
    // Moving usage into the middle through fixture operator tuning does not clear.
    fixture.policy.max_database_bytes = (size as u64) * 100 / 70;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    let middle = edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(middle["reason"] == "resource_pressure_latched");
    let before: Value =
        sqlx::query_scalar("SELECT to_jsonb(o) FROM edda_ingestion.resource_observation o")
            .fetch_one(&mut admin)
            .await?;
    let request = serde_json::json!({"systems":["42"],"tier":"body_materials","reasons":["fixture"],"priority":1,"max_bytes":1024,"max_bodies":1,"policy_version":"resources","max_attempts":1,"retry_seconds":60,"required_generation":0,"required_revision":1,"required_observed_after":null});
    let denied = edda_ingestion::enqueue(&mut runtime, &serde_json::from_value(request)?)
        .await
        .err()
        .context("new work bypassed resource latch")?;
    ensure!(
        format!("{denied:#}").contains("resource admission refused"),
        "wrong denial: {denied:#}"
    );
    let after: Value =
        sqlx::query_scalar("SELECT to_jsonb(o) FROM edda_ingestion.resource_observation o")
            .fetch_one(&mut admin)
            .await?;
    ensure!(
        before == after,
        "rejected transaction claimed a persisted pressure update"
    );
    fixture.policy.max_database_bytes = (size as u64) * 100 / 50;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    ensure!(edda_ingestion::observe_resources(&mut admin).await?["allowed"] == true);
    // Logical source/staging limits and real disk headroom each independently stop.
    fixture.policy.max_source_bytes = 1;
    std::fs::write(fixture.policy.source_root.join("source"), b"full")?;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    let source = edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(source["allowed"] == false);
    fixture.policy.max_source_bytes = 1048576;
    fixture.policy.min_free_bytes = 1099511627776;
    edda_ingestion::configure_resource_policy(&mut admin, &fixture.policy).await?;
    let disk = edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(
        disk["allowed"] == false
            && disk["filesystem_available_bytes"].as_i64().unwrap() < 1099511627776
    );
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == 0);
    Ok(())
}
