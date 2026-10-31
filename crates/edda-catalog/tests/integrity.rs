use anyhow::{Context, Result, ensure};
use edda_domain::{RAW_MATERIAL_REGISTRY_VERSION, RAW_MATERIALS};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use std::{fs, path::PathBuf};

struct Extract(PathBuf);
impl Extract {
    fn new(bodies: Value, label: &str) -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("edda-catalog-integrity-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        let row = json!({"distance_ly":0,"system":{"system_address":"18446744073709551615","name":"Synthetic Public","position_ly":{"x":0,"y":-1,"z":0},"bodies":bodies,"observed_at":null,"provider":"edsm"}});
        let mut raw = serde_json::to_vec(&row)?;
        raw.push(b'\n');
        fs::write(path.join("systems.jsonl"), &raw)?;
        let manifest = json!({"format_version":1,"source":"edsm","source_sha256":format!("{:x}",Sha256::digest(label.as_bytes())),
            "output_sha256":format!("{:x}",Sha256::digest(&raw)),"source_scan_complete":true,"systems_selected":1,
            "bodies_selected":row["system"]["bodies"].as_array().context("body array required")?.len(),"coverage":{"status":"partial"}});
        fs::write(path.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
        Ok(Self(path))
    }
}
impl Drop for Extract {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn body(id: u64, name: &str, parents: Value, materials: Value) -> Value {
    json!({"game_body_id":id,"body_address":null,"name":name,"body_type":"Planet","sub_type":"Rocky body",
        "landable":true,"arrival_distance_ls":1,"surface_temperature_k":100,"parents":parents,
        "material_percent":materials,"observed_at":"2026-01-01T00:00:00Z"})
}

async fn counts(db: &mut PgConnection) -> Result<(i64, i64)> {
    let row=sqlx::query("SELECT (SELECT count(*) FROM edda_catalog.source_artifact) AS artifacts,(SELECT count(*) FROM edda_catalog.body_observation) AS observations").fetch_one(db).await?;
    Ok((row.get("artifacts"), row.get("observations")))
}

#[tokio::test]
#[ignore = "explicit local PostgreSQL integrity proof; creates/removes a disposable database"]
async fn public_catalog_registry_aliases_parents_and_rollback() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_catalog::migrate(&mut db).await?;
    edda_catalog::migrate(&mut db).await?;
    let rows=sqlx::query("SELECT material_key,grade,registry_version FROM edda_catalog.material_definition ORDER BY material_key").fetch_all(&mut db).await?;
    ensure!(
        rows.len() == RAW_MATERIALS.len(),
        "registry row count differs from domain"
    );
    for (row, (key, grade)) in rows.iter().zip(RAW_MATERIALS) {
        ensure!(
            row.get::<String, _>("material_key") == *key
                && row.get::<i16, _>("grade") == i16::from(*grade)
                && row.get::<String, _>("registry_version") == RAW_MATERIAL_REGISTRY_VERSION,
            "SQL/domain registry mismatch"
        );
    }
    let extract = Extract::new(
        json!([
            body(1, "Synthetic 1", json!([]), json!({})),
            body(
                2,
                "Synthetic 2",
                json!([{"Planet":1},{"Null":0}]),
                json!({"polonium":1.25,"unobtainium":3.0})
            )
        ]),
        "valid-one",
    )?;
    let first = edda_catalog::load_extract(&mut db, &extract.0).await?;
    let before = counts(&mut db).await?;
    ensure!(
        edda_catalog::load_extract(&mut db, &extract.0).await?["already_loaded"] == true
            && counts(&mut db).await? == before,
        "retry changed public facts"
    );
    let unresolved:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.unresolved_material_observation WHERE provider_material_key='unobtainium'").fetch_one(&mut db).await?;
    ensure!(
        unresolved == 1,
        "unknown material was not retained unresolved"
    );
    let known: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_material_observation")
            .fetch_one(&mut db)
            .await?;
    ensure!(
        known == 1,
        "unknown material entered canonical material facts"
    );
    let parent = sqlx::query(
        "SELECT depth,parent_body_id FROM edda_catalog.body_parent_observation ORDER BY depth",
    )
    .fetch_all(&mut db)
    .await?;
    ensure!(
        parent.len() == 2
            && parent[0].get::<Option<i64>, _>("parent_body_id").is_some()
            && parent[1].get::<Option<i64>, _>("parent_body_id").is_none(),
        "known/omitted parent distinction lost"
    );
    let aliases: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_name_alias")
        .fetch_one(&mut db)
        .await?;
    ensure!(aliases == 2, "body aliases missing");
    let cyclic = Extract::new(
        json!([
            body(1, "Cycle 1", json!([{"Planet":2}]), json!({})),
            body(2, "Cycle 2", json!([{"Planet":1}]), json!({}))
        ]),
        "cycle",
    )?;
    ensure!(
        edda_catalog::load_extract(&mut db, &cyclic.0)
            .await
            .is_err()
            && counts(&mut db).await? == before,
        "invalid tree changed committed catalog"
    );
    let invalid = Extract::new(
        json!([body(3, "Invalid", json!([]), json!({"polonium":101}))]),
        "invalid-percent",
    )?;
    ensure!(
        edda_catalog::load_extract(&mut db, &invalid.0)
            .await
            .is_err()
            && counts(&mut db).await? == before,
        "invalid units changed committed catalog"
    );
    // Foreign keys enforce same-system parents even for SQL writers bypassing Rust.
    let mut tx = sqlx::Connection::begin(&mut db).await?;
    sqlx::query(
        "INSERT INTO edda_catalog.system_catalog(system_address,canonical_name) VALUES(1,'Other')",
    )
    .execute(&mut *tx)
    .await?;
    let other:i64=sqlx::query_scalar("INSERT INTO edda_catalog.body_catalog(system_id,game_body_id,canonical_name) SELECT id,1,'Other 1' FROM edda_catalog.system_catalog WHERE system_address=1 RETURNING id").fetch_one(&mut *tx).await?;
    let result=sqlx::query("UPDATE edda_catalog.body_parent_observation SET parent_body_id=$1 WHERE artifact_key=$2 AND depth=0").bind(other).bind(first["artifact_key"].as_str()).execute(&mut *tx).await;
    ensure!(result.is_err(), "cross-system parent FK was not enforced");
    tx.rollback().await?;
    println!(
        "Verified registry, unknown-material retention, aliases, same-system parents, cycle rejection and transactional rollback."
    );
    Ok(())
}
