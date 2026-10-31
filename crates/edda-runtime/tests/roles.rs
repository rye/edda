#[path = "../../edda-cache/tests/support/mod.rs"]
mod cache_fixture;
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_cache::AuthScope;
use edda_domain::{CoarseInterest, CommanderId, PositionLy, SystemId};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_cache_service};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

async fn denied(db: &mut PgConnection, sql: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    ensure!(
        sqlx::query(sql).execute(&mut *tx).await.is_err(),
        "restricted SQL unexpectedly succeeded: {sql}"
    );
    tx.rollback().await?;
    Ok(())
}
fn interest(x: f64, revision: u64) -> CoarseInterest {
    CoarseInterest {
        schema_version: 1,
        commander_id: CommanderId::new("synthetic").unwrap(),
        source_generation: "b".repeat(64),
        source_revision: revision,
        confirmed_position: Some(PositionLy { x, y: 0.0, z: 0.0 }),
        observed_at: Some("2000-01-01T00:00:00Z".into()),
        received_at_unix: Some(1792950000),
        transport_gap: false,
    }
}
fn system(id: u64, x: f64) -> Value {
    json!({"system_address":id.to_string(),"name":format!("Public {id}"),"position_ly":{"x":x,"y":0,"z":0},"observed_at":"2026-01-01T00:00:00Z","provider":"edsm","bodies":[body(1,"Public 1",json!([]),json!({"polonium":1}))]})
}

#[test]
fn role_identifiers_cannot_alias_or_escape_ownership_boundaries() {
    let mut roles = RoleSet::default();
    assert!(roles.validate().is_ok());
    roles.cache_runtime = roles.catalog_owner.clone();
    assert!(roles.validate().is_err());
    roles = RoleSet::default();
    roles.cache_owner = "postgres".into();
    assert!(roles.validate().is_err());
    roles.cache_owner = "edda_owner\";DROP ROLE postgres;--".into();
    assert!(roles.validate().is_err());
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL real-login capability, definer and private-data proof"]
async fn real_cache_login_uses_narrow_ports_and_cannot_mutate_or_read_other_owners() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    let importer_login = format!("{}_imp_login", database.name());
    let reader_login = format!("{}_read_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    cleanup.push(importer_login.clone());
    cleanup.push(reader_login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    let mut policy = cache_fixture::policy();
    policy.requests_per_minute = 100;
    policy.background_job_slots = 1;
    policy.max_reserved_bytes = 8 * 1048576;
    edda_cache::configure(&mut admin, &policy, None).await?;
    let fixture =
        Extract::from_systems(&[system(42, 0.0), system(43, 300.0)], "role-public-fixture")?;
    edda_catalog::load_extract(&mut admin, &fixture.0).await?;
    sqlx::raw_sql("CREATE SCHEMA edda_private;CREATE TABLE edda_private.secret_data(value text);INSERT INTO edda_private.secret_data VALUES('synthetic private journal');REVOKE ALL ON SCHEMA edda_private FROM PUBLIC;").execute(&mut admin).await?;
    configure_roles(&mut admin, &roles).await?;
    configure_roles(&mut admin, &roles).await?;
    sqlx::query(&format!("ALTER ROLE {} LOGIN", roles.catalog_owner))
        .execute(&mut admin)
        .await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "login-enabled security-definer owner was accepted"
    );
    sqlx::query(&format!("ALTER ROLE {} NOLOGIN", roles.catalog_owner))
        .execute(&mut admin)
        .await?;
    authorize_login(&mut admin, &login, "cache").await?;
    authorize_login(&mut admin, &importer_login, "importer").await?;
    authorize_login(&mut admin, &reader_login, "reader").await?;
    // Even a temporary metadata spoof plus SET ROLE cannot turn the migration
    // login into an authenticated restricted service session.
    sqlx::query(&format!("SET ROLE {}", roles.cache_runtime))
        .execute(&mut admin)
        .await?;
    sqlx::raw_sql("CREATE TEMP TABLE pg_roles AS SELECT * FROM pg_catalog.pg_roles;UPDATE pg_temp.pg_roles SET rolsuper=false,rolcreatedb=false,rolcreaterole=false,rolreplication=false,rolbypassrls=false;SET search_path=pg_temp,public,pg_catalog;").execute(&mut admin).await?;
    ensure!(
        verify_cache_service(&mut admin).await.is_err(),
        "privileged session bypassed startup through role/metadata shadowing"
    );
    sqlx::raw_sql("RESET ROLE;RESET search_path;DROP TABLE pg_temp.pg_roles;")
        .execute(&mut admin)
        .await?;
    let mut importer =
        PgConnection::connect_with(&database.options().username(&importer_login)).await?;
    edda_ingestion::register_prepared_source(
        &mut importer,
        &edda_ingestion::PreparedSource::inspect(&fixture.0)?,
    )
    .await?;
    for sql in [
        "UPDATE edda_ingestion.source_reference SET manifest='{}'::jsonb",
        "DELETE FROM edda_ingestion.source_reference",
        "SELECT * FROM edda_cache.interest",
        "SELECT * FROM edda_private.secret_data",
        "DELETE FROM edda_catalog.system_catalog",
        "UPDATE edda_catalog.system_positions SET x_ly=999",
    ] {
        denied(&mut importer, sql).await?;
    }
    let mut reader =
        PgConnection::connect_with(&database.options().username(&reader_login)).await?;
    let readable: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_read.latest_body_observation")
            .fetch_one(&mut reader)
            .await?;
    ensure!(readable == 2);
    for sql in [
        "SELECT * FROM edda_private.secret_data",
        "SELECT * FROM edda_cache.interest",
        "SELECT * FROM edda_ingestion.work",
        "SELECT edda_retention.guard_status()",
        "UPDATE edda_catalog.system_catalog SET canonical_name='bad'",
    ] {
        denied(&mut reader, sql).await?;
    }
    let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_cache_service(&mut cache).await?;
    ensure!(edda_cache::update_interest(&mut cache, &interest(0.0, 1)).await?["changed"] == true);
    let id: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog WHERE system_address=43")
            .fetch_one(&mut admin)
            .await?;
    edda_cache::set_pin(&mut admin, SystemId::new(id)?, true).await?;
    let guards = edda_cache::tick(&mut cache).await?;
    ensure!(guards["background_jobs"] == 1 && guards["protection"]["guarded_systems"] == 2);
    let scope = AuthScope::authenticated("mcp", CommanderId::new("synthetic")?)?;
    let receipt = edda_cache::admit(
        &mut cache,
        &scope,
        &cache_fixture::request(300.0, 0.0, "role-proof-key-0001"),
    )
    .await?;
    ensure!(receipt.status == "accepted");
    sqlx::raw_sql("CREATE TEMP TABLE pin(system_id bigint);CREATE TEMP TABLE system_positions(system_id bigint,x_ly float8,y_ly float8,z_ly float8);SET search_path=pg_temp,public;").execute(&mut cache).await?;
    ensure!(
        edda_cache::refresh_protection(&mut cache).await?["guarded_systems"] == 2,
        "temporary lookup shadowing changed protection"
    );
    let mut invalid = cache.begin().await?;
    let result=sqlx::query("INSERT INTO edda_cache.demand(id,principal_id,request,request_hash,policy_revision,required_generation,frozen_policy,systems,reserved_bytes,expires_at,state,phase) SELECT $1,'forged',request,request_hash,policy_revision,required_generation,frozen_policy,systems,1,clock_timestamp()+interval '30 seconds','active','queued' FROM edda_cache.demand WHERE id=$2").bind(uuid::Uuid::new_v4().to_string()).bind(receipt.demand_id.as_deref()).execute(&mut *invalid).await;
    ensure!(
        result.is_err(),
        "direct demand insert bypassed reserved-byte enforcement"
    );
    invalid.rollback().await?;
    ensure!(
        sqlx::query("SELECT edda_cache.queue_demand_work(($1::text)::uuid,42::numeric)")
            .bind(receipt.demand_id.as_deref())
            .execute(&mut cache)
            .await
            .is_err(),
        "runtime queued outside frozen demand scope"
    );
    for sql in [
        "DELETE FROM edda_catalog.system_catalog",
        "UPDATE edda_catalog.system_positions SET x_ly=999",
        "INSERT INTO edda_catalog.system_catalog(system_address,canonical_name) VALUES(999,'private promotion')",
        "DELETE FROM edda_catalog.body_observation",
        "UPDATE edda_catalog.source_artifact SET manifest='{}'::jsonb",
        "SELECT * FROM edda_private.secret_data",
        "SELECT * FROM edda_ingestion.source_access",
        "UPDATE edda_ingestion.work SET priority=100",
        "DELETE FROM edda_retention.system_guard",
        "UPDATE edda_cache.policy SET config=config||'{\"allow_eviction\":true}'::jsonb",
        "DELETE FROM edda_cache.pin",
        "UPDATE edda_cache.interest SET projection='{}'::jsonb",
        "UPDATE edda_cache.demand SET reserved_bytes=1",
        "DELETE FROM edda_cache.demand_key",
        "ALTER TABLE edda_catalog.system_catalog ADD COLUMN unauthorized text",
        "CREATE TABLE edda_cache.unauthorized(value text)",
        "CREATE FUNCTION public.unauthorized() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        "SELECT edda_retention.replace_guards(1,1,'forged',60,'{}'::bigint[],'{}'::text[])",
        "SELECT edda_retention.execute_eviction('00000000-0000-0000-0000-000000000000',1)",
        "SELECT edda_ingestion.enqueue_interest('{}'::jsonb,repeat('a',64),100,clock_timestamp()+interval '1 hour')",
    ] {
        denied(&mut cache, sql).await?;
    }
    denied(&mut cache, &format!("SET ROLE {}", roles.catalog_owner)).await?;
    denied(
        &mut cache,
        &format!("GRANT {} TO {}", roles.catalog_owner, login),
    )
    .await?;
    let mut other = interest(0.0, 2);
    other.commander_id = CommanderId::new("other")?;
    ensure!(
        edda_cache::update_interest(&mut cache, &other)
            .await
            .is_err()
    );
    // RLS also limits direct minimum-view reads to the configured commander.
    sqlx::query("INSERT INTO edda_cache.interest(commander_id,source_generation,source_revision,projection,revision) VALUES('other',$1,0,$2,1)").bind("c".repeat(64)).bind(serde_json::to_value(&other)?).execute(&mut admin).await?;
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.interest")
        .fetch_one(&mut cache)
        .await?;
    ensure!(visible == 1, "runtime read another commander projection");
    let forged = json!({"schema_version":1,"commander_id":"synthetic","source_generation":"b".repeat(64),"source_revision":2,"confirmed_position":{"x":0,"y":0,"z":0},"observed_at":null,"received_at_unix":null,"transport_gap":false,"material_inventory":{"polonium":999}});
    ensure!(
        sqlx::query("SELECT edda_cache.accept_interest($1)")
            .bind(forged)
            .execute(&mut cache)
            .await
            .is_err(),
        "raw/private extra fields entered minimum interest"
    );
    let plan = edda_cache::plan_eviction(
        &mut cache,
        &[SystemId::new(id)?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    ensure!(
        plan["system_ids"].as_array().unwrap().is_empty(),
        "runtime bypassed a pin"
    );
    ensure!(
        edda_cache::execute_eviction(
            &mut cache,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await
        .is_err(),
        "policy-disabled execution succeeded"
    );
    // An unpinned plan is invalid as soon as a real interest update changes scope.
    edda_cache::set_pin(&mut admin, SystemId::new(id)?, false).await?;
    let plan = edda_cache::plan_eviction(
        &mut cache,
        &[SystemId::new(id)?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    edda_cache::update_interest(&mut cache, &interest(300.0, 2)).await?;
    policy.allow_eviction = true;
    edda_cache::configure(&mut admin, &policy, Some(1)).await?;
    ensure!(
        edda_cache::execute_eviction(
            &mut cache,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await
        .is_err()
    );
    edda_cache::update_interest(&mut cache, &interest(0.0, 3)).await?;
    let plan = edda_cache::plan_eviction(
        &mut cache,
        &[SystemId::new(id)?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    ensure!(
        edda_cache::execute_eviction(
            &mut cache,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await?["affected_rows"]
            .as_i64()
            .unwrap()
            > 0
    );
    let permanent: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_positions")
        .fetch_one(&mut cache)
        .await?;
    ensure!(permanent == 2);
    Ok(())
}
