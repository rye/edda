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
async fn audit_count(db: &mut PgConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM edda_cache.interest_reconciliation")
            .fetch_one(db)
            .await?,
    )
}
async fn stored(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar(
        "SELECT projection FROM edda_cache.interest WHERE commander_id='synthetic'",
    )
    .fetch_one(db)
    .await?)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL operator adoption, private audit, CAS and runtime denial proof"]
async fn generation_adoption_is_explicit_audited_fenced_private_and_atomic() -> Result<()> {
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
    let a = common::Extract::for_system(
        42,
        "Public A",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        json!([common::body(
            1,
            "Public A 1",
            json!([]),
            json!({"polonium":1})
        )]),
        "adoption-a",
    )?;
    let b = common::Extract::for_system(
        43,
        "Public B",
        PositionLy {
            x: 300.0,
            y: 0.0,
            z: 0.0,
        },
        json!([common::body(
            1,
            "Public B 1",
            json!([]),
            json!({"polonium":1})
        )]),
        "adoption-b",
    )?;
    edda_catalog::load_extract(&mut admin, &a.0).await?;
    edda_catalog::load_extract(&mut admin, &b.0).await?;
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "cache").await?;
    let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
    let old = projection('b', 9, 0.0)?;
    let adopted = projection('c', 1, 300.0)?;
    // The runtime path must reject malformed types before there is a confirmed
    // generation; otherwise a generation-change guard could mask bad validation.
    let mut numeric = serde_json::to_value(&old)?;
    numeric["source_generation"] = serde_json::from_str(&"3".repeat(64))?;
    let mut decimal = serde_json::to_value(&old)?;
    decimal["schema_version"] = json!(1.0);
    for malformed in [numeric, decimal] {
        ensure!(
            sqlx::query("SELECT edda_cache.accept_interest($1)")
                .bind(malformed)
                .execute(&mut cache)
                .await
                .is_err(),
            "runtime persisted malformed minimum DTO wire types"
        );
    }
    ensure!(update_interest(&mut cache, &old).await?["interest_revision"] == 1);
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
    let request = InterestReconciliation {
        projection: adopted.clone(),
        expected_policy_revision: 1,
        expected_interest_revision: 2,
        previous_generation: old.source_generation.clone(),
        adopted_generation: adopted.source_generation.clone(),
        actor: "synthetic-operator".into(),
        reason: "verified-replay".into(),
    };
    ensure!(
        update_interest(&mut cache, &adopted).await?["status"] == "reconciliation_required",
        "polling adopted a replacement generation"
    );
    ensure!(
        update_interest(&mut admin, &adopted).await?["status"] == "reconciliation_required",
        "ordinary operator ingestion silently adopted a generation"
    );
    ensure!(
        reconcile_interest(&mut cache, &request).await.is_err(),
        "runtime gained operator reconciliation capability"
    );
    for sql in [
        "SELECT * FROM edda_cache.interest_reconciliation",
        "DELETE FROM edda_cache.interest_reconciliation",
        "SELECT edda_cache.checked_interest('{}'::jsonb,'synthetic')",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut cache).await.is_err(),
            "runtime accessed private audit/validator: {sql}"
        );
    }
    for invalid in [
        InterestReconciliation {
            expected_policy_revision: 2,
            ..request.clone()
        },
        InterestReconciliation {
            expected_interest_revision: 1,
            ..request.clone()
        },
        InterestReconciliation {
            previous_generation: "d".repeat(64),
            ..request.clone()
        },
    ] {
        ensure!(
            reconcile_interest(&mut admin, &invalid).await.is_err(),
            "stale reconciliation was accepted"
        );
    }
    let mut unlocated = request.clone();
    unlocated.projection.confirmed_position = None;
    unlocated.projection.observed_at = None;
    unlocated.projection.received_at_unix = None;
    ensure!(
        reconcile_interest(&mut admin, &unlocated).await.is_err(),
        "adoption erased last confirmed location"
    );
    let mut other = request.clone();
    other.projection.commander_id = CommanderId::new("other")?;
    ensure!(
        reconcile_interest(&mut admin, &other).await.is_err(),
        "adoption crossed configured commander scope"
    );
    let mut forged = serde_json::to_value(&adopted)?;
    forged["raw_journal"] = json!({"private":"must-not-enter"});
    ensure!(
        sqlx::query(
            "SELECT edda_cache.reconcile_interest($1,1,2,$2,$3,'operator','verified-replay')"
        )
        .bind(forged)
        .bind(&old.source_generation)
        .bind(&adopted.source_generation)
        .execute(&mut admin)
        .await
        .is_err(),
        "raw extra fields bypassed SQL DTO validation"
    );
    let mut numeric_generation = serde_json::to_value(&adopted)?;
    numeric_generation["source_generation"] = serde_json::from_str(&"3".repeat(64))?;
    let mut fractional_schema = serde_json::to_value(&adopted)?;
    fractional_schema["schema_version"] = json!(1.0);
    for malformed in [numeric_generation, fractional_schema] {
        let reviewed_generation = malformed["source_generation"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| malformed["source_generation"].to_string());
        ensure!(
            sqlx::query(
                "SELECT edda_cache.reconcile_interest($1,1,2,$2,$3,'operator','verified-replay')"
            )
            .bind(malformed)
            .bind(&old.source_generation)
            .bind(reviewed_generation)
            .execute(&mut admin)
            .await
            .is_err(),
            "SQL minimum DTO accepted a wire type Rust cannot read"
        );
    }
    ensure!(
        stored(&mut admin).await? == serde_json::to_value(&old)?
            && audit_count(&mut admin).await? == 0
    );
    let before = edda_catalog::retention::protection_revision(&mut admin).await?;
    let result = reconcile_interest(&mut admin, &request).await?;
    ensure!(result["status"] == "adopted" && result["interest_revision"] == 3);
    ensure!(
        stored(&mut admin).await? == serde_json::to_value(&adopted)?
            && audit_count(&mut admin).await? == 1
    );
    ensure!(edda_catalog::retention::protection_revision(&mut admin).await? > before);
    ensure!(
        edda_cache::execute_eviction(
            &mut cache,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await
        .is_err(),
        "adoption did not fence old eviction plan"
    );
    let guard = edda_cache::refresh_protection(&mut cache).await?;
    ensure!(guard["guarded_systems"] == 1);
    let protected: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM edda_retention.system_guard WHERE system_id=$1)",
    )
    .bind(public_id)
    .fetch_one(&mut admin)
    .await?;
    ensure!(protected, "new confirmed center was not protected");
    let old_audit: Value =
        sqlx::query_scalar("SELECT previous_projection FROM edda_cache.interest_reconciliation")
            .fetch_one(&mut admin)
            .await?;
    let new_audit: Value =
        sqlx::query_scalar("SELECT adopted_projection FROM edda_cache.interest_reconciliation")
            .fetch_one(&mut admin)
            .await?;
    ensure!(
        old_audit == serde_json::to_value(&old)? && new_audit == serde_json::to_value(&adopted)?,
        "audit changed source or receipt ages"
    );
    ensure!(
        reconcile_interest(&mut admin, &request).await.is_err()
            && audit_count(&mut admin).await? == 1,
        "replayed CAS duplicated audit"
    );
    let stale = projection('c', 0, 999.0)?;
    ensure!(update_interest(&mut cache, &stale).await?["stale_update"] == true);
    let moved = projection('c', 2, 400.0)?;
    ensure!(update_interest(&mut cache, &moved).await?["interest_revision"] == 4);
    let status = edda_cache::status(&mut cache).await?;
    ensure!(
        status["interest_revision"] == 4
            && status["interest_source_generation"] == adopted.source_generation
            && !status.to_string().contains("confirmed_position")
    );
    let next = InterestReconciliation {
        projection: projection('d', 1, 500.0)?,
        expected_interest_revision: 4,
        previous_generation: adopted.source_generation.clone(),
        adopted_generation: "d".repeat(64),
        ..request.clone()
    };
    // Fail after audit insertion, while updating its projection. Both must roll back.
    sqlx::raw_sql("CREATE FUNCTION edda_cache.reject_adoption_test() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test-owned failure after audit insert';END $$;CREATE TRIGGER zz_reject_adoption_test BEFORE UPDATE ON edda_cache.interest FOR EACH ROW EXECUTE FUNCTION edda_cache.reject_adoption_test();").execute(&mut admin).await?;
    let prior_guard = edda_catalog::retention::protection_revision(&mut admin).await?;
    ensure!(reconcile_interest(&mut admin, &next).await.is_err());
    sqlx::raw_sql("DROP TRIGGER zz_reject_adoption_test ON edda_cache.interest;DROP FUNCTION edda_cache.reject_adoption_test();").execute(&mut admin).await?;
    ensure!(
        audit_count(&mut admin).await? == 1
            && stored(&mut admin).await? == serde_json::to_value(&moved)?
            && edda_catalog::retention::protection_revision(&mut admin).await? == prior_guard,
        "failed adoption published audit, projection or guards"
    );
    // The audit is finite and never silently drops old evidence to accept more.
    sqlx::query("INSERT INTO edda_cache.interest_reconciliation(commander_id,policy_revision,previous_interest_revision,adopted_interest_revision,previous_projection,adopted_projection,actor,reason,operator_login) SELECT a.commander_id,a.policy_revision,a.previous_interest_revision,a.adopted_interest_revision,a.previous_projection,a.adopted_projection,a.actor,a.reason,a.operator_login FROM edda_cache.interest_reconciliation a CROSS JOIN generate_series(1,4095)").execute(&mut admin).await?;
    ensure!(
        audit_count(&mut admin).await? == 4096
            && reconcile_interest(&mut admin, &next).await.is_err()
    );
    ensure!(
        stored(&mut admin).await? == serde_json::to_value(&moved)?
            && edda_catalog::retention::protection_revision(&mut admin).await? == prior_guard
    );
    let history = edda_cache::interest_reconciliations(&mut admin, 1).await?;
    ensure!(
        history["history"].as_array().unwrap().len() == 1
            && history["has_more"] == true
            && !history.to_string().contains("confirmed_position")
            && !history.to_string().contains("observed_at")
    );
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == 2,
        "private reconciliation changed public catalog generation"
    );
    ensure!(
        update_interest(&mut cache, &old).await?["status"] == "reconciliation_required"
            && stored(&mut admin).await? == serde_json::to_value(&moved)?,
        "old generation resumed after adoption"
    );
    Ok(())
}
