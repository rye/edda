#[path = "../../edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache_fixture;
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
use anyhow::{Result, ensure};
use edda_cache::{InterestReconciliation, reconcile_interest, update_interest};
use edda_domain::{CoarseInterest, CommanderId, PositionLy, SystemId};
use edda_runtime::{RoleSet, authorize_login, configure_roles};
use edda_test_support::TestDatabase;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

fn projection(generation: char, revision: u64, x: f64) -> Result<CoarseInterest> {
    Ok(CoarseInterest {
        schema_version: 1,
        commander_id: CommanderId::new("synthetic")?,
        source_generation: generation.to_string().repeat(64),
        source_revision: revision,
        confirmed_position: Some(PositionLy { x, y: 0.0, z: 0.0 }),
        observed_at: Some("2000-01-01T00:00:00Z".into()),
        received_at_unix: Some(946684810),
        transport_gap: false,
    })
}
async fn state(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('projection',projection,'revision',revision,'generation',pending_generation,'source_revision',pending_source_revision::text,'hash',pending_projection_sha256,'detected',pending_detected_at::text) FROM edda_cache.interest WHERE commander_id='synthetic'").fetch_one(db).await?)
}
async fn guards(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT edda_retention.guard_status()")
        .fetch_one(db)
        .await?)
}
async fn audit_count(db: &mut PgConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM edda_cache.interest_reconciliation")
            .fetch_one(db)
            .await?,
    )
}
fn request(old: &CoarseInterest, new: &CoarseInterest, revision: i64) -> InterestReconciliation {
    InterestReconciliation {
        projection: new.clone(),
        expected_policy_revision: 1,
        expected_interest_revision: revision,
        previous_generation: old.source_generation.clone(),
        adopted_generation: new.source_generation.clone(),
        actor: "test-operator".into(),
        reason: "verified-replay".into(),
    }
}

#[tokio::test]
#[ignore = "isolated PostgreSQL actual cache role, pending-generation fencing and audited recovery"]
async fn pending_generation_persists_until_matching_atomic_operator_adoption() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_cache_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    edda_runtime::migrate(&mut admin).await?;
    let mut policy = cache_fixture::policy();
    policy.allow_eviction = true;
    edda_cache::configure(&mut admin, &policy, None).await?;
    for (address, x) in [(42, 0.0), (43, 300.0)] {
        let extract = common::Extract::for_system(
            address,
            &format!("Public {address}"),
            PositionLy { x, y: 0.0, z: 0.0 },
            json!([common::body(
                1,
                "Synthetic body",
                json!([]),
                json!({"polonium":1})
            )]),
            &format!("pending-{address}"),
        )?;
        edda_catalog::load_extract(&mut admin, &extract.0).await?;
    }
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "cache").await?;
    let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
    let old = projection('b', 9, 0.0)?;
    let new = projection('c', 7, 300.0)?;
    update_interest(&mut cache, &old).await?;
    let public_id: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog WHERE system_address=43")
            .fetch_one(&mut admin)
            .await?;
    let plan = edda_cache::plan_eviction(
        &mut cache,
        &[SystemId::new(public_id)?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        100,
    )
    .await?;
    ensure!(plan["system_ids"].as_array().unwrap().len() == 1);
    let original = state(&mut admin).await?;
    let prior_guards = guards(&mut admin).await?;
    ensure!(prior_guards["complete"] == true);
    // Malformed input cannot poison the generation fence or invalidate guards.
    let mut malformed = Vec::new();
    for (key, value) in [
        ("source_generation", json!("x".repeat(64))),
        ("source_generation", serde_json::from_str(&"3".repeat(64))?),
        ("source_revision", json!(1.0)),
        ("source_revision", json!("7")),
        (
            "source_revision",
            serde_json::from_str("18446744073709551616")?,
        ),
        ("schema_version", json!(1.0)),
        ("commander_id", json!("other")),
        ("raw_journal", json!({"secret":"excluded"})),
    ] {
        let mut value_dto = serde_json::to_value(&new)?;
        value_dto[key] = value;
        malformed.push(value_dto);
    }
    for value in malformed {
        ensure!(
            sqlx::query("SELECT edda_cache.accept_interest($1)")
                .bind(value)
                .execute(&mut cache)
                .await
                .is_err()
        );
    }
    ensure!(state(&mut admin).await? == original && guards(&mut admin).await? == prior_guards);
    let receipt = update_interest(&mut cache, &new).await?;
    ensure!(
        receipt["status"] == "reconciliation_required"
            && receipt["changed"] == true
            && receipt["projection_changed"] == false
            && receipt["interest_revision"] == 2
    );
    let pending = state(&mut admin).await?;
    ensure!(
        pending["projection"] == serde_json::to_value(&old)?
            && pending["generation"] == new.source_generation
            && pending["source_revision"] == "7"
    );
    let invalidated = guards(&mut admin).await?;
    ensure!(
        invalidated["complete"] == false
            && invalidated["revision"].as_i64() > prior_guards["revision"].as_i64()
    );
    for _ in 0..2 {
        ensure!(edda_cache::refresh_protection(&mut cache).await?["complete"] == false);
    }
    ensure!(
        guards(&mut admin).await? == invalidated,
        "refresh recertified or churned pending guards"
    );
    let refusal = edda_cache::execute_eviction(
        &mut cache,
        plan["plan_id"].as_str().unwrap(),
        plan["catalog_generation"].as_i64().unwrap(),
    )
    .await
    .unwrap_err();
    ensure!(
        refusal.to_string().contains("reconciliation required"),
        "saved plan did not check pending state: {refusal}"
    );
    ensure!(
        edda_cache::plan_eviction(
            &mut cache,
            &[SystemId::new(public_id)?],
            edda_catalog::retention::EvictionTier::BodyMaterials,
            100
        )
        .await
        .is_err(),
        "pending interest certified a fresh eviction plan"
    );
    // Reconnection and old-generation polling cannot undo persisted evidence.
    drop(cache);
    let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
    for value in [
        &old,
        &projection('b', 10, 100.0)?,
        &projection('c', 6, 250.0)?,
        &new,
    ] {
        ensure!(update_interest(&mut cache, value).await?["status"] == "reconciliation_required");
        ensure!(state(&mut admin).await? == pending);
    }
    ensure!(
        update_interest(&mut cache, &projection('b', 9, 1.0)?)
            .await
            .is_err(),
        "pending state weakened same-revision validation"
    );
    let status = edda_cache::status(&mut cache).await?;
    ensure!(
        status["reconciliation_required"] == true
            && status["pending_generation"]["source_revision"] == "7"
    );
    for excluded in [
        "confirmed_position",
        "observed_at",
        "received_at_unix",
        "projection_sha256",
        "\"x\"",
    ] {
        ensure!(!status.to_string().contains(excluded));
    }
    let tick = edda_cache::tick(&mut cache).await?;
    ensure!(
        tick["status"] == "reconciliation_required"
            && tick["background_jobs"] == 0
            && tick["protection"]["complete"] == false
    );
    // Runtime cannot clear fixed columns, manufacture adoption, or read its audit.
    for sql in [
        "UPDATE edda_cache.interest SET pending_generation=NULL,pending_source_revision=NULL,pending_projection_sha256=NULL,pending_detected_at=NULL",
        "DELETE FROM edda_cache.interest",
        "SELECT * FROM edda_cache.interest_reconciliation",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut cache).await.is_err(),
            "unauthorized pending clearance: {sql}"
        );
    }
    ensure!(
        reconcile_interest(&mut cache, &request(&old, &new, 2))
            .await
            .is_err()
    );
    // Fixed storage cannot retain arbitrary history, invalid hashes or overflow.
    for assignment in [
        "pending_generation='bad'",
        "pending_source_revision=-1",
        "pending_source_revision=18446744073709551616",
        "pending_projection_sha256='bad'",
        "pending_detected_at='infinity'",
        "pending_generation=NULL",
    ] {
        ensure!(
            sqlx::query(&format!("UPDATE edda_cache.interest SET {assignment}"))
                .execute(&mut admin)
                .await
                .is_err()
        );
    }
    ensure!(state(&mut admin).await? == pending);
    // A same-revision pending DTO conflict changes the review fingerprint and
    // local CAS revision; it cannot silently certify the earlier snapshot.
    let changed = projection('c', 7, 301.0)?;
    ensure!(update_interest(&mut cache, &changed).await?["interest_revision"] == 3);
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &new, 3))
            .await
            .is_err()
    );
    ensure!(update_interest(&mut cache, &new).await?["interest_revision"] == 4);
    let latest = projection('c', u64::MAX, 350.0)?;
    ensure!(update_interest(&mut cache, &latest).await?["interest_revision"] == 5);
    ensure!(state(&mut admin).await?["source_revision"] == u64::MAX.to_string());
    // CAS, lower revisions, equal-revision conflicting DTO and another pending
    // generation are separate rejection cases, each leaving the fence intact.
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &new, 2))
            .await
            .is_err()
    );
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &new, 5))
            .await
            .is_err()
    );
    let conflict = projection('c', u64::MAX, 351.0)?;
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &conflict, 5))
            .await
            .is_err()
    );
    let other = projection('d', 1, 600.0)?;
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &other, 5))
            .await
            .is_err()
    );
    // Another valid generation replaces the bounded pending slot and fences
    // the earlier review. Source generations have no implicit total ordering.
    ensure!(update_interest(&mut cache, &other).await?["interest_revision"] == 6);
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &latest, 6))
            .await
            .is_err()
    );
    ensure!(update_interest(&mut cache, &latest).await?["interest_revision"] == 7);
    let mut unlocated = latest.clone();
    unlocated.confirmed_position = None;
    unlocated.observed_at = None;
    unlocated.received_at_unix = None;
    ensure!(
        reconcile_interest(&mut admin, &request(&old, &unlocated, 7))
            .await
            .is_err()
    );
    let reviewed = request(&old, &latest, 7);
    let before_adoption = state(&mut admin).await?;
    let before_guard = guards(&mut admin).await?;
    // Audit insertion precedes the failing update: all effects must roll back.
    sqlx::raw_sql("CREATE FUNCTION edda_cache.reject_pending_adoption_test() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test-owned failure after audit';END $$;CREATE TRIGGER zz_reject_pending_adoption_test BEFORE UPDATE ON edda_cache.interest FOR EACH ROW EXECUTE FUNCTION edda_cache.reject_pending_adoption_test();").execute(&mut admin).await?;
    ensure!(reconcile_interest(&mut admin, &reviewed).await.is_err());
    sqlx::raw_sql("DROP TRIGGER zz_reject_pending_adoption_test ON edda_cache.interest;DROP FUNCTION edda_cache.reject_pending_adoption_test();").execute(&mut admin).await?;
    ensure!(
        state(&mut admin).await? == before_adoption
            && guards(&mut admin).await? == before_guard
            && audit_count(&mut admin).await? == 0
    );
    let adopted = reconcile_interest(&mut admin, &reviewed).await?;
    ensure!(adopted["status"] == "adopted" && adopted["interest_revision"] == 8);
    let current = state(&mut admin).await?;
    ensure!(
        current["generation"].is_null()
            && current["source_revision"].is_null()
            && current["hash"].is_null()
            && current["detected"].is_null()
            && current["projection"] == serde_json::to_value(&latest)?
    );
    ensure!(
        audit_count(&mut admin).await? == 1
            && reconcile_interest(&mut admin, &reviewed).await.is_err()
    );
    ensure!(edda_cache::refresh_protection(&mut cache).await?["complete"] == true);
    ensure!(edda_cache::status(&mut cache).await?["reconciliation_required"] == false);
    ensure!(
        edda_cache::execute_eviction(
            &mut cache,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await
        .is_err(),
        "pre-mismatch plan survived adoption"
    );
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == 2,
        "private pending state changed public catalog generation"
    );
    let audit:Value=sqlx::query_scalar("SELECT jsonb_build_object('previous',previous_projection,'adopted',adopted_projection) FROM edda_cache.interest_reconciliation").fetch_one(&mut admin).await?;
    ensure!(
        audit["previous"] == serde_json::to_value(&old)?
            && audit["adopted"] == serde_json::to_value(&latest)?,
        "adoption refreshed source/receipt ages"
    );
    // Even an unlocated valid replacement is evidence of a generation change.
    // It cannot erase the known position; a later reviewed located snapshot can
    // recover the same pending generation without refreshing its source ages.
    let mut unlocated = projection('d', 1, 600.0)?;
    unlocated.confirmed_position = None;
    unlocated.observed_at = None;
    unlocated.received_at_unix = None;
    ensure!(update_interest(&mut cache, &unlocated).await?["status"] == "reconciliation_required");
    ensure!(state(&mut admin).await?["projection"] == serde_json::to_value(&latest)?);
    ensure!(
        reconcile_interest(&mut admin, &request(&latest, &unlocated, 9))
            .await
            .is_err()
    );
    let recovered = projection('d', 2, 600.0)?;
    ensure!(
        reconcile_interest(&mut admin, &request(&latest, &recovered, 9)).await?["status"]
            == "adopted"
    );
    ensure!(state(&mut admin).await?["projection"] == serde_json::to_value(&recovered)?);
    Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL migration16 to19 upgrade and checksum fencing"]
async fn upgrade_preserves_adopted_projection_and_checks_pending_migration_checksum() -> Result<()>
{
    let database = TestDatabase::create().await?;
    let mut admin = database.connect().await?;
    edda_ingestion::migrate(&mut admin).await?;
    // Build the pre19 cache schema explicitly to prove existing operational
    // evidence survives the additive migration, rather than only fresh setup.
    for (version, migration) in [
        (
            10,
            include_str!("../../../migrations/0010_cache_policy.sql"),
        ),
        (
            14,
            include_str!("../../../migrations/0014_cache_service_ports.sql"),
        ),
        (
            16,
            include_str!("../../../migrations/0016_cache_interest_reconciliation.sql"),
        ),
    ] {
        sqlx::raw_sql(migration).execute(&mut admin).await?;
        sqlx::query("INSERT INTO edda_catalog.schema_migration VALUES($1,$2)")
            .bind(version)
            .bind(format!("{:x}", Sha256::digest(migration.as_bytes())))
            .execute(&mut admin)
            .await?;
    }
    edda_cache::configure(&mut admin, &cache_fixture::policy(), None).await?;
    let old = projection('b', u64::MAX, 123.0)?;
    update_interest(&mut admin, &old).await?;
    edda_cache::migrate(&mut admin).await?;
    edda_cache::migrate(&mut admin).await?;
    let current = state(&mut admin).await?;
    ensure!(
        current["revision"] == 1
            && current["projection"] == serde_json::to_value(&old)?
            && current["generation"].is_null()
    );
    let expected = format!(
        "{:x}",
        Sha256::digest(include_bytes!(
            "../../../migrations/0019_cache_pending_generation.sql"
        ))
    );
    let applied: String =
        sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=19")
            .fetch_one(&mut admin)
            .await?;
    ensure!(applied == expected);
    sqlx::query("UPDATE edda_catalog.schema_migration SET sha256=$1 WHERE version=19")
        .bind("0".repeat(64))
        .execute(&mut admin)
        .await?;
    ensure!(
        edda_cache::migrate(&mut admin).await.is_err(),
        "changed migration19 checksum accepted"
    );
    ensure!(
        state(&mut admin).await? == current,
        "checksum refusal mutated adopted evidence"
    );
    Ok(())
}
