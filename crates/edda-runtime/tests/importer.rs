#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use edda_domain::{PositionLy, RegionalSystem, SystemAddress};
use edda_ingestion::{DetailTier, Lease, PreparedSource, Request};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_importer_service};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

fn request(address: u64, tier: DetailTier) -> Request {
    Request {
        systems: [SystemAddress::new(address)].into_iter().collect(),
        tier,
        priority: 50,
        reasons: ["operator-proof".into()].into_iter().collect(),
        policy_version: "bounded-import-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 5,
        max_bytes: 67108864,
        max_bodies: 100000,
    }
}
fn normalized(line: &str, tier: DetailTier) -> Result<String> {
    let mut record: RegionalSystem = serde_json::from_str(line)?;
    match tier {
        DetailTier::SystemCoordinates => record.system.bodies = None,
        DetailTier::BodyDetails => {
            for b in record.system.bodies.iter_mut().flatten() {
                b.material_percent = None;
            }
        }
        DetailTier::BodyMaterials => {}
    }
    Ok(serde_json::to_string(&serde_json::to_value(
        record.system,
    )?)?)
}
async fn begin(db: &mut PgConnection, lease: &Lease, manifest: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT edda_catalog.begin_leased_import($1,$2,$3,$4,$5)::text")
            .bind(&lease.job_id)
            .bind(lease.fence)
            .bind(&lease.worker_id)
            .bind(&lease.source_id)
            .bind(manifest)
            .fetch_one(db)
            .await?,
    )
}
async fn apply(db: &mut PgConnection, token: &str, line: &str, tier: DetailTier) -> Result<()> {
    sqlx::query("SELECT edda_catalog.apply_leased_record(($1::text)::uuid,$2,$3)")
        .bind(token)
        .bind(line)
        .bind(normalized(line, tier)?)
        .execute(db)
        .await?;
    Ok(())
}
async fn finalize(db: &mut PgConnection, token: &str, hash: &str) -> Result<Value> {
    Ok(
        sqlx::query_scalar("SELECT edda_catalog.finish_leased_import(($1::text)::uuid,$2)")
            .bind(token)
            .bind(hash)
            .fetch_one(db)
            .await?,
    )
}
async fn no_public_rows(db: &mut PgConnection) -> Result<()> {
    ensure!(
        edda_catalog::catalog_generation(db).await? == 0 && common::counts(db).await? == (0, 0),
        "failed import published public facts"
    );
    Ok(())
}
async fn profile() -> Result<(
    TestDatabase,
    PgConnection,
    PgConnection,
    resources::ResourceFixture,
)> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_import_login", database.name());
    let mut names = roles.names();
    names.push(login.clone());
    database.register_role_cleanup(names)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let resources = resources::ResourceFixture::install(&mut admin).await?;
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "importer").await?;
    let importer = PgConnection::connect_with(&database.options().username(&login)).await?;
    Ok((database, admin, importer, resources))
}
async fn run_registered(
    db: &mut PgConnection,
    fixture: &common::Extract,
    request: &Request,
) -> Result<Value> {
    edda_ingestion::register_prepared_source(db, &PreparedSource::inspect(&fixture.0)?).await?;
    let queued = edda_ingestion::enqueue(db, request).await?;
    let lease = edda_ingestion::claim(db, "parity-worker", 120)
        .await?
        .unwrap();
    ensure!(
        lease.job_id == queued["job_id"],
        "unrelated work selected in isolated proof"
    );
    edda_ingestion::finish(db, &lease).await
}
fn projection_source(position: Value, percent: f64, time: &str) -> Value {
    let mut body = common::body(1, "Projection body", json!([]), json!({"polonium":percent}));
    body["observed_at"] = json!(time);
    json!({"system_address":"42","name":"Projection public","position_ly":position,"bodies":[body],"provider":"edsm","observed_at":time})
}
fn update_manifest(fixture: &common::Extract, change: impl FnOnce(&mut Value)) -> Result<Value> {
    let path = fixture.0.join("manifest.json");
    let mut m: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    change(&mut m);
    std::fs::write(path, serde_json::to_vec(&m)?)?;
    Ok(m)
}

#[tokio::test]
#[ignore = "explicit restricted importer multi-chunk privacy, eviction/rehydration and parser-revision parity proof"]
async fn restricted_stream_preserves_public_privacy_stable_identity_and_corrected_projection()
-> Result<()> {
    let (_database, mut admin, mut importer, _resources) = profile().await?;
    let base = common::Extract::from_system(
        projection_source(json!({"x":42,"y":0,"z":0}), 1.5, "2030-01-01T00:00:00Z"),
        "projection-snapshot",
    )?;
    // Unknown prepared fields and private acquisition geometry may cross chunk
    // boundaries, but must never become public observation/manifest metadata.
    let path = base.0.join("systems.jsonl");
    let mut row: Value = serde_json::from_str(std::fs::read_to_string(&path)?.trim())?;
    row["system"]["private_preparation_padding"] = json!("é".repeat(600000));
    let mut bytes = serde_json::to_vec(&row)?;
    bytes.push(b'\n');
    std::fs::write(&path, &bytes)?;
    let m = update_manifest(&base, |m| {
        m["output_sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        m["label"] = json!("PRIVATE-OPERATIONAL-LABEL");
        m["center"] = json!({"x":12345,"y":45678,"z":98765});
        m["radius_ly"] = json!(150);
    })?;
    let first = run_registered(
        &mut importer,
        &base,
        &request(42, DetailTier::BodyMaterials),
    )
    .await?;
    ensure!(first["state"] == "complete");
    let artifact = first["checkpoint"]["artifact_key"].as_str().unwrap();
    let public: String = sqlx::query_scalar(
        "SELECT manifest::text FROM edda_catalog.source_artifact WHERE artifact_key=$1",
    )
    .bind(artifact)
    .fetch_one(&mut importer)
    .await?;
    ensure!(
        !public.contains("PRIVATE")
            && !public.contains("center")
            && !public.contains("radius_ly")
            && !public.contains("padding"),
        "private preparation metadata entered public catalog"
    );
    let body_id: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.body_catalog WHERE game_body_id=1")
            .fetch_one(&mut importer)
            .await?;
    let mut policy = cache_policy();
    policy.allow_eviction = true;
    edda_cache::configure(&mut admin, &policy, None).await?;
    edda_cache::update_interest(
        &mut admin,
        &edda_domain::CoarseInterest {
            schema_version: 1,
            commander_id: policy.commander_id.clone(),
            source_generation: "b".repeat(64),
            source_revision: 1,
            confirmed_position: Some(PositionLy {
                x: 10000.0,
                y: 0.0,
                z: 0.0,
            }),
            observed_at: None,
            received_at_unix: None,
            transport_gap: false,
        },
    )
    .await?;
    let system_id: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog WHERE system_address=42")
            .fetch_one(&mut importer)
            .await?;
    let plan = edda_cache::plan_eviction(
        &mut admin,
        &[edda_domain::SystemId::new(system_id)?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        100,
    )
    .await?;
    edda_cache::execute_eviction(
        &mut admin,
        plan["plan_id"].as_str().unwrap(),
        plan["catalog_generation"].as_i64().unwrap(),
    )
    .await?;
    let mut rehydrate = request(42, DetailTier::BodyMaterials);
    rehydrate.required_generation = 2;
    let restored = run_registered(&mut importer, &base, &rehydrate).await?;
    ensure!(restored["checkpoint"]["rehydrated_systems"] == 1);
    let current_body: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.body_catalog WHERE game_body_id=1")
            .fetch_one(&mut importer)
            .await?;
    ensure!(
        current_body == body_id,
        "rehydration replaced permanent body identity"
    );
    let generation = edda_catalog::catalog_generation(&mut admin).await?;
    edda_catalog::select_position(
        &mut admin,
        SystemAddress::new(42),
        artifact,
        generation,
        "existing-public-evidence-proof",
    )
    .await?;
    let corrected = common::Extract::from_system(
        projection_source(Value::Null, 0.25, "2000-01-01T00:00:00Z"),
        "projection-reparse",
    )?;
    update_manifest(&corrected, |v| {
        v["source_sha256"] = m["source_sha256"].clone();
        v["normalizer_revision"] = json!(3);
    })?;
    let mut newer = request(42, DetailTier::BodyMaterials);
    newer.required_revision = 3;
    newer.required_generation = edda_catalog::catalog_generation(&mut admin).await?;
    let revised = run_registered(&mut importer, &corrected, &newer).await?;
    ensure!(revised["state"] == "complete");
    let position_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_positions WHERE system_id=$1")
            .bind(system_id)
            .fetch_one(&mut importer)
            .await?;
    ensure!(
        position_count == 0,
        "superseded forced coordinates survived parser correction"
    );
    let chosen = edda_catalog::read::read_body(
        &mut importer,
        &edda_catalog::read::SystemSelector::Address {
            system_address: SystemAddress::new(42),
        },
        edda_domain::GameBodyId(1),
    )
    .await?;
    ensure!(
        chosen["body"]["materials"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["key"] == "polonium" && v["percent"] == 0.25),
        "new active parser lost to newer old observation time"
    );
    let correction:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_catalog.position_correction_audit WHERE system_id=$1 AND new_position IS NULL AND reason='active_parser_coordinates_unknown')").bind(system_id).fetch_one(&mut admin).await?;
    ensure!(correction);
    let private_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_retention.import_chunk")
        .fetch_one(&mut admin)
        .await?;
    ensure!(private_rows == 0);
    Ok(())
}
fn cache_policy() -> edda_cache::Policy {
    edda_cache::Policy {
        version: "importer-retention-proof".into(),
        commander_id: edda_domain::CommanderId::new("synthetic").unwrap(),
        max_radius_ly: 150.0,
        protected_radius_ly: 150.0,
        stale_after_seconds: 3600,
        requests_per_minute: 4,
        max_active_per_principal: 4,
        max_active_global: 8,
        max_scope_systems: 2,
        max_job_bytes: 1048576,
        max_job_bodies: 1000,
        max_reserved_bytes: 3145728,
        demand_ttl_seconds: 60,
        cooldown_seconds: 30,
        background_job_slots: 0,
        minimum_normalizer_revision: 2,
        protection_ttl_seconds: 60,
        max_pins: 8,
        allow_eviction: false,
    }
}

#[tokio::test]
#[ignore = "explicit restricted import quarantine and established operator reconciliation parity"]
async fn scoped_unknown_body_aliases_remain_recoverable_without_cross_system_merges() -> Result<()>
{
    let (_database, mut admin, mut importer, _resources) = profile().await?;
    let mut unknown = common::body(
        7,
        "Unknown reported body",
        json!([]),
        json!({"polonium":0.5}),
    );
    unknown["game_body_id"] = Value::Null;
    unknown["provider_id"] = json!("shared-provider-key");
    let missing = common::Extract::for_system(
        42,
        "Public A",
        PositionLy {
            x: 42.0,
            y: 0.0,
            z: 0.0,
        },
        json!([unknown.clone()]),
        "scoped-missing-body",
    )?;
    run_registered(
        &mut importer,
        &missing,
        &request(42, DetailTier::BodyMaterials),
    )
    .await?;
    let mut known = unknown;
    known["game_body_id"] = json!(7);
    let other = common::Extract::for_system(
        43,
        "Public B",
        PositionLy {
            x: 43.0,
            y: 0.0,
            z: 0.0,
        },
        json!([known.clone()]),
        "other-body-alias",
    )?;
    run_registered(
        &mut importer,
        &other,
        &request(43, DetailTier::BodyMaterials),
    )
    .await?;
    edda_catalog::reconcile_extract(&mut admin, &missing.0).await?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM edda_catalog.unresolved_public_entity WHERE resolved_body_id IS NULL",
    )
    .fetch_one(&mut admin)
    .await?;
    ensure!(
        pending == 1,
        "other system's provider key resolved this body"
    );
    let exact = common::Extract::for_system(
        42,
        "Public A",
        PositionLy {
            x: 42.0,
            y: 0.0,
            z: 0.0,
        },
        json!([known]),
        "exact-body-alias",
    )?;
    let mut stronger = request(42, DetailTier::BodyMaterials);
    stronger.required_generation = edda_catalog::catalog_generation(&mut admin).await?;
    run_registered(&mut importer, &exact, &stronger).await?;
    edda_catalog::reconcile_extract(&mut admin, &missing.0).await?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM edda_catalog.unresolved_public_entity WHERE resolved_body_id IS NULL",
    )
    .fetch_one(&mut admin)
    .await?;
    let identities: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_catalog")
        .fetch_one(&mut importer)
        .await?;
    ensure!(
        pending == 0 && identities == 2,
        "SQL quarantine lost compatibility with exact operator reconciliation"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit restricted import mixed-source tree validation and atomic rollback proof"]
async fn mixed_selected_tree_cycles_roll_back_the_entire_publication() -> Result<()> {
    let (_database, mut admin, mut importer, _resources) = profile().await?;
    let first = common::Extract::for_system(
        42,
        "Tree",
        PositionLy {
            x: 42.0,
            y: 0.0,
            z: 0.0,
        },
        json!([
            common::body(1, "Tree 1", json!([{"Planet":2}]), json!({"polonium":1})),
            common::body(2, "Tree 2", json!([]), json!({"polonium":2}))
        ]),
        "acyclic-public-tree",
    )?;
    run_registered(
        &mut importer,
        &first,
        &request(42, DetailTier::BodyMaterials),
    )
    .await?;
    let mut changed = common::body(
        2,
        "New Tree 2",
        json!([{"Planet":1}]),
        json!({"polonium":3}),
    );
    changed["observed_at"] = json!("2030-01-01T00:00:00Z");
    let cyclic = common::Extract::for_system(
        42,
        "Tree",
        PositionLy {
            x: 42.0,
            y: 0.0,
            z: 0.0,
        },
        json!([changed]),
        "mixed-cycle-source",
    )?;
    edda_ingestion::register_prepared_source(&mut importer, &PreparedSource::inspect(&cyclic.0)?)
        .await?;
    let mut newer = request(42, DetailTier::BodyMaterials);
    newer.required_generation = 1;
    edda_ingestion::enqueue(&mut importer, &newer).await?;
    let lease = edda_ingestion::claim(&mut importer, "mixed-tree-worker", 120)
        .await?
        .unwrap();
    let error = edda_ingestion::finish(&mut importer, &lease)
        .await
        .unwrap_err();
    ensure!(
        error
            .to_string()
            .contains("cycle in public body parent relationships"),
        "mixed tree failed for an unrelated reason: {error}"
    );
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == 1
            && common::counts(&mut admin).await? == (1, 2),
        "cycle failure published source/coverage/generation"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit restricted import reverse parser order and missing newer-source replay proof"]
async fn an_older_available_parser_cannot_reactivate_superseded_coordinates_or_materials()
-> Result<()> {
    let (_database, mut admin, mut importer, _resources) = profile().await?;
    let old = common::Extract::from_system(
        projection_source(json!({"x":42,"y":0,"z":0}), 1.5, "2030-01-01T00:00:00Z"),
        "reverse-projection-snapshot",
    )?;
    let manifest: Value = serde_json::from_slice(&std::fs::read(old.0.join("manifest.json"))?)?;
    let corrected = common::Extract::from_system(
        projection_source(Value::Null, 0.25, "2000-01-01T00:00:00Z"),
        "reverse-reparse",
    )?;
    update_manifest(&corrected, |m| {
        m["source_sha256"] = manifest["source_sha256"].clone();
        m["normalizer_revision"] = json!(3);
    })?;
    let source = PreparedSource::inspect(&corrected.0)?;
    run_registered(
        &mut importer,
        &corrected,
        &request(42, DetailTier::BodyMaterials),
    )
    .await?;
    // Source access is operational. Losing newer bytes cannot make its retained
    // observations disappear or allow a lower revision to become authoritative.
    edda_ingestion::mark_source_missing(&mut importer, source.id()).await?;
    run_registered(&mut importer, &old, &request(42, DetailTier::BodyDetails)).await?;
    let positions: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_positions")
        .fetch_one(&mut importer)
        .await?;
    ensure!(positions == 0);
    let body = edda_catalog::read::read_body(
        &mut importer,
        &edda_catalog::read::SystemSelector::Address {
            system_address: SystemAddress::new(42),
        },
        edda_domain::GameBodyId(1),
    )
    .await?;
    ensure!(
        body["body"]["materials"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["key"] == "polonium" && v["percent"] == 0.25),
        "older replay overrode active normalization"
    );
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == 2);
    Ok(())
}

#[tokio::test]
#[ignore = "explicit real restricted importer SQL scope, checksum, deferred commit and projection proof"]
async fn restricted_importer_publishes_only_verified_scoped_complete_transactions() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_import_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "importer").await?;
    let mut importer = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_importer_service(&mut importer).await?;
    let mut unknown = common::body(9, "Public unknown", json!([]), json!({"polonium":0.5}));
    unknown["game_body_id"] = Value::Null;
    unknown["provider_id"] = json!("777");
    let systems = json!([
        {"system_address":"42","name":"Public A","position_ly":{"x":42,"y":0,"z":0},"provider":"edsm","observed_at":"2026-01-01T00:00:00Z","bodies":[common::body(0,"Public A 0",json!([]),json!({"polonium":1.5})),common::body(1,"Public A 1",json!([{"Star":0},{"Null":999}]),json!({"polonium":0.5,"unresolved_new_material":2})),unknown]},
        {"system_address":"43","name":"Public B","position_ly":{"x":43,"y":0,"z":0},"provider":"edsm","observed_at":"2026-01-01T00:00:00Z","bodies":[common::body(0,"Public B 0",json!([]),json!({"polonium":1}))]}
    ]);
    let fixture =
        common::Extract::from_systems(systems.as_array().unwrap(), "restricted-import-source")?;
    let source = PreparedSource::inspect(&fixture.0)?;
    edda_ingestion::register_prepared_source(&mut importer, &source).await?;
    let queued =
        edda_ingestion::enqueue(&mut importer, &request(42, DetailTier::BodyMaterials)).await?;
    ensure!(sqlx::query("UPDATE edda_ingestion.work SET receipt=jsonb_build_object('payload',repeat('x',100000)) WHERE state='queued'").execute(&mut importer).await.is_err(),"queued work retained arbitrary receipt payload");
    let lease = edda_ingestion::claim(&mut importer, "restricted-worker", 120)
        .await?
        .unwrap();
    ensure!(lease.job_id == queued["job_id"]);
    let manifest = std::fs::read_to_string(fixture.0.join("manifest.json"))?;
    let metadata: Value = serde_json::from_str(&manifest)?;
    let raw = std::fs::read_to_string(fixture.0.join("systems.jsonl"))?;
    let lines = raw.split_inclusive('\n').collect::<Vec<_>>();
    // No caller can publish by committing before finalization or before checkpoint.
    let mut tx = importer.begin().await?;
    let token = begin(&mut tx, &lease, &manifest).await?;
    apply(&mut tx, &token, lines[0], DetailTier::BodyMaterials).await?;
    ensure!(tx.commit().await.is_err(), "unfinished import committed");
    no_public_rows(&mut admin).await?;
    let mut tx = importer.begin().await?;
    let token = begin(&mut tx, &lease, &manifest).await?;
    for line in &lines {
        apply(&mut tx, &token, line, DetailTier::BodyMaterials).await?;
    }
    let receipt = finalize(&mut tx, &token, metadata["output_sha256"].as_str().unwrap()).await?;
    ensure!(receipt["merged_systems"] == 1 && receipt["discarded_systems"] == 1);
    ensure!(
        tx.commit().await.is_err(),
        "finalized import without job checkpoint committed"
    );
    no_public_rows(&mut admin).await?;
    let mut immediate = importer.begin().await?;
    sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
        .execute(&mut *immediate)
        .await?;
    let immediate_error = begin(&mut immediate, &lease, &manifest).await.unwrap_err();
    ensure!(
        immediate_error
            .to_string()
            .contains("final validation requires explicit COMMIT"),
        "immediate mode escaped commit-only validation: {immediate_error}"
    );
    immediate.rollback().await?;
    let mut tx = importer.begin().await?;
    let token = begin(&mut tx, &lease, &manifest).await?;
    for line in &lines {
        apply(&mut tx, &token, line, DetailTier::BodyMaterials).await?;
    }
    let receipt = finalize(&mut tx, &token, metadata["output_sha256"].as_str().unwrap()).await?;
    sqlx::query("UPDATE edda_ingestion.work SET state='complete',receipt=$2,worker_id=NULL,lease_until=NULL WHERE id=$1").bind(&lease.job_id).bind(&receipt).execute(&mut *tx).await?;
    sqlx::query("UPDATE edda_ingestion.attempt SET state='complete',checkpoint=$3,finished_at=clock_timestamp() WHERE job_id=$1 AND fence=$2").bind(&lease.job_id).bind(lease.fence).bind(&receipt).execute(&mut *tx).await?;
    let early_error = sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
        .execute(&mut *tx)
        .await
        .unwrap_err();
    ensure!(
        early_error
            .to_string()
            .contains("final validation requires explicit COMMIT"),
        "deferred final fence ran early: {early_error}"
    );
    tx.rollback().await?;
    no_public_rows(&mut admin).await?;
    for (field, value, expected) in [
        (
            "arrival_distance_ls",
            json!(-1.0),
            "invalid finite public unit",
        ),
        (
            "parents",
            json!({"raw_payload":"not-a-parent-chain"}),
            "invalid public parent chain",
        ),
    ] {
        let mut invalid: Value = serde_json::from_str(lines[0])?;
        invalid["system"]["bodies"][2][field] = value;
        let raw = format!("{}\n", serde_json::to_string(&invalid)?);
        let normalized = serde_json::to_string(&invalid["system"])?;
        let mut tx = importer.begin().await?;
        let token = begin(&mut tx, &lease, &manifest).await?;
        let error = sqlx::query("SELECT edda_catalog.apply_leased_record(($1::text)::uuid,$2,$3)")
            .bind(&token)
            .bind(raw)
            .bind(normalized)
            .execute(&mut *tx)
            .await
            .unwrap_err();
        ensure!(
            error.to_string().contains(expected),
            "unresolved body bypassed typed SQL evidence validation: {error}"
        );
        tx.rollback().await?;
    }
    // Same-length forged facts are rejected by the SQL-computed stream digest,
    // even if normalized JSON, counts, source IDs and claimed hash all match.
    let forged = lines[0].replace("Public A 0", "Public X 0");
    ensure!(forged.len() == lines[0].len());
    let mut tx = importer.begin().await?;
    let token = begin(&mut tx, &lease, &manifest).await?;
    apply(&mut tx, &token, &forged, DetailTier::BodyMaterials).await?;
    apply(&mut tx, &token, lines[1], DetailTier::BodyMaterials).await?;
    ensure!(
        finalize(&mut tx, &token, metadata["output_sha256"].as_str().unwrap())
            .await
            .is_err(),
        "forged equal-size source bypassed pinned checksum"
    );
    tx.rollback().await?;
    no_public_rows(&mut admin).await?;
    let outside = lines[0].replace("\"42\"", "\"99\"");
    let mut tx = importer.begin().await?;
    let token = begin(&mut tx, &lease, &manifest).await?;
    ensure!(
        apply(&mut tx, &token, &outside, DetailTier::BodyMaterials)
            .await
            .is_err(),
        "record escaped registered public scope"
    );
    tx.rollback().await?;
    let mut stale = lease.clone();
    stale.fence += 1;
    let mut tx = importer.begin().await?;
    ensure!(begin(&mut tx, &stale, &manifest).await.is_err());
    tx.rollback().await?;
    for sql in [
        "DELETE FROM edda_catalog.system_catalog",
        "UPDATE edda_catalog.system_positions SET x_ly=999",
        "SELECT * FROM edda_retention.import_session",
        "SELECT * FROM edda_retention.import_chunk",
        "DELETE FROM edda_retention.import_session",
        "UPDATE edda_ingestion.work SET max_bytes=67108865",
        "UPDATE edda_ingestion.work SET fence=fence+100",
        "UPDATE edda_ingestion.work SET lease_until=clock_timestamp()+interval '1 day'",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut importer).await.is_err(),
            "importer escaped closed capability: {sql}"
        );
    }
    let done = edda_ingestion::finish(&mut importer, &lease).await?;
    ensure!(
        done["state"] == "complete"
            && done["checkpoint"]["unresolved_bodies"] == 1
            && done["checkpoint"]["systems"] == 2
            && done["checkpoint"]["merged_systems"] == 1
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut importer)
        .await?;
    ensure!(count == 1, "out-of-job source identities were imported");
    let empty:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM edda_retention.import_session)+(SELECT count(*) FROM edda_retention.import_chunk)+(SELECT count(*) FROM edda_retention.import_tree_node)+(SELECT count(*) FROM edda_retention.import_tree_edge)").fetch_one(&mut admin).await?;
    ensure!(empty == 0, "committed import left transient private state");
    let result = edda_search::search_material(
        &mut importer,
        PositionLy {
            x: 42.0,
            y: 0.0,
            z: 0.0,
        },
        0.0,
        "polonium",
        10,
        false,
    )
    .await?;
    ensure!(result["results"].as_array().unwrap().len() == 2 && result["catalog_generation"] == 1);
    let unresolved: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_catalog.unresolved_material_observation")
            .fetch_one(&mut admin)
            .await?;
    ensure!(unresolved == 1);
    let coverage =
        edda_catalog::coverage_for_system(&mut importer, SystemAddress::new(42), 100).await?;
    ensure!(
        coverage["source_tiers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["tier"] == "body_details"
                && v["reasons"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("unresolved_body_identity")))
    );
    ensure!(
        sqlx::query("UPDATE edda_ingestion.attempt SET checkpoint='{}'::jsonb")
            .execute(&mut importer)
            .await
            .is_err(),
        "completed checkpoint was mutable"
    );
    // A forged admission index cannot make old source bytes satisfy freshness,
    // including the no-op path over an already retained artifact/tier.
    sqlx::query(
        "DELETE FROM edda_ingestion.source_scope WHERE source_id=$1 AND tier='body_details'",
    )
    .bind(source.id())
    .execute(&mut admin)
    .await?;
    sqlx::query("INSERT INTO edda_ingestion.source_scope SELECT $1,a,'body_details','2040-01-01T00:00:00Z'::timestamptz,0 FROM unnest(ARRAY[42,43]::numeric[]) a").bind(source.id()).execute(&mut importer).await?;
    let mut fresh = request(42, DetailTier::BodyDetails);
    fresh.required_observed_after = Some("2030-01-01T00:00:00Z".into());
    edda_ingestion::enqueue(&mut importer, &fresh).await?;
    let false_fresh = edda_ingestion::claim(&mut importer, "freshness-proof", 120)
        .await?
        .unwrap();
    let freshness_error = edda_ingestion::finish(&mut importer, &false_fresh)
        .await
        .unwrap_err();
    ensure!(
        freshness_error
            .to_string()
            .contains("actual body observations do not satisfy required freshness"),
        "freshness test failed for an unrelated reason: {freshness_error}"
    );
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == 1);
    Ok(())
}

#[tokio::test]
#[ignore = "explicit restricted importer canonical projection-family replay proof"]
async fn repeated_projection_family_entries_do_not_duplicate_immutable_artifacts() -> Result<()> {
    let (_database, mut admin, mut importer, _resources) = profile().await?;
    let fixture = common::Extract::from_system(
        projection_source(json!({"x":42,"y":0,"z":0}), 1.5, "2026-01-01T00:00:00Z"),
        "family-set-source",
    )?;
    update_manifest(&fixture, |m| {
        m["projection_families"] = json!(["system", "system"])
    })?;
    let first = run_registered(
        &mut importer,
        &fixture,
        &request(42, DetailTier::SystemCoordinates),
    )
    .await?;
    let mut newer = request(42, DetailTier::SystemCoordinates);
    newer.required_generation = 1;
    let second = run_registered(&mut importer, &fixture, &newer).await?;
    ensure!(
        first["checkpoint"]["artifact_key"] == second["checkpoint"]["artifact_key"]
            && second["checkpoint"]["already_loaded"] == true
            && second["checkpoint"]["merged_systems"] == 0
    );
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == 1
            && common::counts(&mut admin).await? == (1, 0)
    );
    Ok(())
}
