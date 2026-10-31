//! Actual extract/manifest, restricted importer and retained revision evidence.
#![cfg(unix)]
#[path = "../../../crates/edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_domain::{GameBodyId, RegionalSystem, SystemAddress};
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_importer_service};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

fn legacy(directory: &Path, new: &Path, revision: u32) -> Result<PathBuf> {
    let format = if revision == 1 { 1 } else { 2 };
    let path = directory.join(format!("legacy-{revision}"));
    fs::create_dir(&path)?;
    let mut row: RegionalSystem = serde_json::from_slice(&fs::read(new.join("systems.jsonl"))?)?;
    // Historical EDSM1..4 labeled the coordinate observation with the body
    // wrapper's date. Preserve that old known value as superseded evidence.
    row.system.observed_at = Some("2099-02-03T04:05:06Z".into());
    let bytes = edda_prepared_source::encode_record(&row)?;
    fs::write(path.join("systems.jsonl"), &bytes)?;
    let mut manifest: Value = serde_json::from_slice(&fs::read(new.join("manifest.json"))?)?;
    manifest["format_version"] = json!(format);
    manifest["output_sha256"] = json!(edda_prepared_source::sha256_hex(&bytes));
    manifest["output_bytes"] = json!(bytes.len());
    for key in ["source_capabilities", "source_container"] {
        manifest.as_object_mut().unwrap().remove(key);
    }
    if format == 1 {
        for key in ["normalizer_revision", "projection_families"] {
            manifest.as_object_mut().unwrap().remove(key);
        }
    } else {
        manifest["normalizer_revision"] = json!(revision);
    }
    fs::write(path.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
    Ok(path)
}

#[tokio::test]
#[ignore = "explicit isolated current EDSM extraction and historical revision3 source-wait/restricted merge compatibility"]
async fn old_edsm_revisions_stay_readable_but_cannot_satisfy_corrected_identity_requirement()
-> Result<()> {
    prove_revision(3).await
}
#[tokio::test]
#[ignore = "explicit isolated raw-boundary revision4 extraction, legacy1/2/3 source wait and actual restricted merge"]
async fn strict_raw_revision_four_cannot_be_satisfied_by_old_prepared_revisions() -> Result<()> {
    prove_revision(4).await
}
#[tokio::test]
#[ignore = "explicit isolated EDSM5 extraction/restricted merge, historical timestamp correction and independent tier freshness"]
async fn coordinate_time_unknown_does_not_borrow_fresh_wrapper_or_body_times() -> Result<()> {
    prove_revision(5).await
}
async fn prove_revision(required_revision: u32) -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let roles = RoleSet::with_prefix(database.name());
    configure_roles(&mut admin, &roles).await?;
    let resources = resources::ResourceFixture::install(&mut admin).await?;
    let raw = resources.policy.source_root.join("raw");
    fs::create_dir(&raw)?;
    let public = raw.join("system.json");
    let bodies = raw.join("bodies.json");
    fs::write(
        &public,
        serde_json::to_vec(
            &json!({"id64":u64::MAX,"id":7,"name":"Synthetic EDSM","coords":{"x":-1,"y":2,"z":3},"date":"2099-01-02T03:04:05Z"}),
        )?,
    )?;
    fs::write(
        &bodies,
        serde_json::to_vec(
            &json!({"id64":u64::MAX,"id":7,"name":"Synthetic EDSM","date":"2099-02-03T04:05:06Z","bodies":[{"id":700,"bodyId":1,"name":"Synthetic EDSM 1","distanceToArrival":42.5,"surfaceTemperature":150,"parents":[],"materials":{"Polonium":1.25},"updateTime":"2026-10-25T06:00:00Z"}]}),
        )?,
    )?;
    let modern = resources.policy.source_root.join("edsm5");
    let staging = resources.policy.staging_root.join("edsm5-stage");
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-importer"))
            .env_clear()
            .env("PGHOST", cluster.socket_dir())
            .env("PGPORT", "55432")
            .env("PGUSER", database.options().get_username())
            .env("PGPASSFILE", "/dev/null")
            .args(["--database", database.name(), "--source", "edsm", "--input"])
            .arg(&bodies)
            .arg("--public-system")
            .arg(&public)
            .arg("--center-file")
            .arg(&public)
            .arg("--output-dir")
            .arg(&modern)
            .arg("--resource-staging-dir")
            .arg(&staging)
            .args([
                "--resource-bytes",
                "1048576",
                "--resource-seconds",
                "30",
                "--max-output-bytes",
                "1048576",
                "--max-systems",
                "1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(output.stdout.len() < 65536 && output.stderr.len() < 65536);
    ensure!(
        output.status.success(),
        "owned EDSM5 extraction failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: Value = serde_json::from_slice(&fs::read(modern.join("manifest.json"))?)?;
    ensure!(
        manifest["normalizer_revision"] == 5
            && manifest["source_capabilities"]["mapping_revision"] == 5
            && manifest["source_capabilities"]["source_time"]
                == "edsm_coordinate_time_unknown_body_update_time_preserved_no_receipt_fallback"
            && manifest["source_capabilities"]["raw_object_policy"]["duplicate_decoded_names_rejected"]
                == true
    );
    ensure!(!staging.exists());
    let legacy = (1..required_revision)
        .map(|revision| legacy(&resources.policy.source_root, &modern, revision))
        .collect::<Result<Vec<_>>>()?;
    let modern_row: RegionalSystem =
        serde_json::from_slice(&fs::read(modern.join("systems.jsonl"))?)?;
    ensure!(modern_row.system.observed_at.is_none());
    for path in &legacy {
        let row: RegionalSystem = serde_json::from_slice(&fs::read(path.join("systems.jsonl"))?)?;
        ensure!(row.system.observed_at.as_deref() == Some("2099-02-03T04:05:06Z"));
        let mut corrected = row;
        corrected.system.observed_at = None;
        ensure!(
            edda_prepared_source::encode_record(&corrected)?
                == fs::read(modern.join("systems.jsonl"))?
        );
    }
    let mut prepared = legacy
        .iter()
        .map(|path| PreparedSource::inspect(path))
        .collect::<Result<Vec<_>>>()?;
    prepared.push(PreparedSource::inspect(&modern)?);
    let modern_index = prepared.len() - 1;
    ensure!(
        prepared[modern_index]
            .scopes()
            .iter()
            .any(|(_, tier, time, unknown)| *tier == "system_coordinates"
                && time.is_none()
                && *unknown == 1)
    );
    ensure!(
        prepared[modern_index]
            .scopes()
            .iter()
            .any(|(_, tier, time, unknown)| *tier == "body_materials"
                && time.as_deref() == Some("2026-10-25T06:00:00+00:00")
                && *unknown == 0)
    );
    edda_ingestion::observe_resources(&mut admin).await?;
    ensure!(
        prepared
            .iter()
            .map(|source| source.id().to_owned())
            .collect::<BTreeSet<_>>()
            .len()
            == required_revision as usize,
        "revision identities collapsed"
    );
    // Historical valid normalized bytes remain readable with their original
    // manifest revision; they are never relabeled as having passed EDSM5.
    for path in &legacy {
        edda_catalog::load_extract(&mut admin, path).await?;
    }
    let before:(i64,i64)=sqlx::query_as("SELECT s.id,b.id FROM edda_catalog.system_catalog s JOIN edda_catalog.body_catalog b ON b.system_id=s.id WHERE s.system_address=18446744073709551615 AND b.game_body_id=1").fetch_one(&mut admin).await?;
    let login = format!("{}_edsm5", database.name());
    authorize_login(&mut admin, &login, "importer").await?;
    let mut importer = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_importer_service(&mut importer).await?;
    for source in &prepared[..modern_index] {
        edda_ingestion::register_prepared_source(&mut importer, source).await?;
    }
    let request = Request {
        systems: [SystemAddress::new(u64::MAX)].into_iter().collect(),
        tier: DetailTier::BodyMaterials,
        priority: 50,
        reasons: [format!("edsm-validation-v{required_revision}")]
            .into_iter()
            .collect(),
        policy_version: format!("edsm-validation-v{required_revision}"),
        required_generation: 0,
        required_revision,
        required_observed_after: (required_revision == 5).then(|| "2026-10-25T05:00:00Z".into()),
        retry_seconds: 3600,
        max_attempts: 3,
        max_bytes: 1048576,
        max_bodies: 100,
    };
    let queued = edda_ingestion::enqueue(&mut importer, &request).await?;
    let job = queued["job_id"].as_str().context("missing job")?;
    ensure!(
        edda_ingestion::claim(&mut importer, "edsm5-review", 30)
            .await?
            .is_none(),
        "old EDSM sources satisfied the corrected revision requirement"
    );
    let waiting: String = sqlx::query_scalar("SELECT state FROM edda_ingestion.work WHERE id=$1")
        .bind(job)
        .fetch_one(&mut admin)
        .await?;
    ensure!(waiting == "waiting_for_source");
    let available:Vec<i32>=sqlx::query_scalar("SELECT s.normalizer_revision FROM edda_ingestion.source_reference s JOIN edda_ingestion.source_access a ON a.source_id=s.id WHERE a.state='available' ORDER BY s.normalizer_revision").fetch_all(&mut admin).await?;
    ensure!(available == (1..required_revision as i32).collect::<Vec<_>>());
    edda_ingestion::register_prepared_source(&mut importer, &prepared[modern_index]).await?;
    let lease = edda_ingestion::claim(&mut importer, "edsm5-review", 30)
        .await?
        .context("valid EDSM5 did not wake source-waiting work")?;
    ensure!(lease.source_id == prepared[modern_index].id() && lease.job_id == job);
    ensure!(edda_ingestion::finish(&mut importer, &lease).await?["state"] == "complete");
    let after:(i64,i64)=sqlx::query_as("SELECT s.id,b.id FROM edda_catalog.system_catalog s JOIN edda_catalog.body_catalog b ON b.system_id=s.id WHERE s.system_address=18446744073709551615 AND b.game_body_id=1").fetch_one(&mut admin).await?;
    ensure!(
        before == after,
        "revision activation changed permanent identities"
    );
    let revisions:Vec<i32>=sqlx::query_scalar("SELECT normalizer_revision FROM edda_catalog.source_artifact WHERE provider='edsm' ORDER BY normalizer_revision").fetch_all(&mut admin).await?;
    let expected = (1..required_revision as i32).chain([5]).collect::<Vec<_>>();
    ensure!(revisions == expected);
    let selected: i32 = sqlx::query_scalar(
        "SELECT o.normalizer_revision FROM edda_read.latest_body_observation o WHERE o.body_id=$1",
    )
    .bind(before.1)
    .fetch_one(&mut admin)
    .await?;
    ensure!(selected == 5);
    let body = edda_catalog::read::read_body(
        &mut admin,
        &edda_catalog::read::SystemSelector::Address {
            system_address: SystemAddress::new(u64::MAX),
        },
        GameBodyId(1),
    )
    .await?;
    ensure!(
        body["body"]["attributes"]["arrival_distance_ls"] == 42.5
            && body["body"]["attributes"]["temperature_k"] == 150.0
    );
    let public: Vec<Value> =
        sqlx::query_scalar("SELECT manifest FROM edda_catalog.source_artifact")
            .fetch_all(&mut admin)
            .await?;
    ensure!(
        public
            .iter()
            .all(|manifest| manifest.get("source_capabilities").is_none()
                && manifest.get("source_container").is_none()
                && manifest.get("center").is_none())
    );
    let stored:Vec<i32>=sqlx::query_scalar("SELECT normalizer_revision FROM edda_ingestion.source_reference ORDER BY normalizer_revision").fetch_all(&mut admin).await?;
    ensure!(stored == expected);
    let system = edda_catalog::read::read_system(
        &mut admin,
        &edda_catalog::read::SystemSelector::Address {
            system_address: SystemAddress::new(u64::MAX),
        },
        10,
    )
    .await?;
    ensure!(system["position_evidence"]["observed_at"].is_null());
    let coverage: &Vec<Value> = system["coverage"]["source_tiers"]
        .as_array()
        .context("coverage source tiers missing")?;
    ensure!(
        coverage
            .iter()
            .any(|scope| scope["normalizer_revision"] == 5
                && scope["tier"] == "system_coordinates"
                && scope["projection_status"] == "active"
                && scope["unknown_observation_times"] == 1
                && scope["earliest_observed_at"].is_null())
    );
    let old_times:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_identity_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE a.provider='edsm' AND a.normalizer_revision<5 AND o.observed_at IS NOT NULL").fetch_one(&mut admin).await?;
    ensure!(old_times == i64::from(required_revision - 1));
    if required_revision == 5 {
        let coordinate_request = Request {
            tier: DetailTier::SystemCoordinates,
            ..request.clone()
        };
        let receipt = edda_ingestion::enqueue(&mut importer, &coordinate_request).await?;
        ensure!(
            edda_ingestion::claim(&mut importer, "edsm5-coordinate-freshness", 30)
                .await?
                .is_none(),
            "fresh wrapper/body times were used to certify coordinate freshness"
        );
        let state: String = sqlx::query_scalar("SELECT state FROM edda_ingestion.work WHERE id=$1")
            .bind(receipt["job_id"].as_str().unwrap())
            .fetch_one(&mut admin)
            .await?;
        ensure!(state == "waiting_for_source");
    }
    importer.close().await?;
    cluster.assert_storage_bound()?;
    Ok(())
}
