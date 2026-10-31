mod common;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_catalog::{
    catalog_generation, load_extract, migrate,
    read::{SystemSelector, read_body, read_system},
};
use edda_domain::{GameBodyId, SystemAddress};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};

fn system(id: u64, name: &str, percent: f64, date: &str, position: Value) -> Value {
    let mut b = body(
        1,
        &format!("{name} 1"),
        json!([]),
        json!({"polonium":percent}),
    );
    b["observed_at"] = json!(date);
    json!({"system_address":id.to_string(),"name":name,"position_ly":position,"observed_at":date,"provider":"edsm","bodies":[b]})
}
fn revision(extract: &Extract, revision: u32) -> Result<()> {
    let path = extract.0.join("manifest.json");
    let mut m: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    m["normalizer_revision"] = json!(revision);
    std::fs::write(path, serde_json::to_vec(&m)?)?;
    Ok(())
}
fn address(id: u64) -> SystemSelector {
    SystemSelector::Address {
        system_address: SystemAddress::new(id),
    }
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL parser revision/atomic projection proof"]
async fn corrected_projection_wins_before_time_and_is_scoped_per_system() -> Result<()> {
    let old = Extract::from_systems(
        &[
            system(
                42,
                "Bad Name",
                99.0,
                "2030-01-01T00:00:00Z",
                json!({"x":0,"y":0,"z":0}),
            ),
            system(
                43,
                "Other",
                1.0,
                "2020-01-01T00:00:00Z",
                json!({"x":1,"y":0,"z":0}),
            ),
        ],
        "same-immutable-input",
    )?;
    revision(&old, 1)?;
    let new = Extract::from_system(
        system(42, "Correct Name", 0.5, "2020-01-01T00:00:00Z", Value::Null),
        "same-immutable-input",
    )?;
    revision(&new, 2)?;
    for reverse in [false, true] {
        let database = TestDatabase::create().await?;
        let mut db = database.connect().await?;
        migrate(&mut db).await?;
        let old_receipt;
        if reverse {
            load_extract(&mut db, &new.0).await?;
            old_receipt = load_extract(&mut db, &old.0).await?;
        } else {
            old_receipt = load_extract(&mut db, &old.0).await?;
            let generation = catalog_generation(&mut db).await?;
            edda_catalog::select_position(
                &mut db,
                SystemAddress::new(42),
                old_receipt["artifact_key"].as_str().unwrap(),
                generation,
                "public source preference",
            )
            .await?;
            load_extract(&mut db, &new.0).await?;
            let invalidated:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.position_correction_audit WHERE new_position IS NULL AND reason='active_parser_coordinates_unknown'").fetch_one(&mut db).await?;
            ensure!(
                invalidated == 1,
                "parser-invalid coordinate was not audited"
            );
        }
        let s = read_system(&mut db, &address(42), 20).await?;
        ensure!(
            s["alternatives"][0]["name"] == "Correct Name"
                && s["alternatives"][0]["position_ly"].is_null(),
            "superseded parser leaked names or coordinates"
        );
        let b = read_body(&mut db, &address(42), GameBodyId(1)).await?;
        ensure!(
            b["body"]["materials"][0]["percent"] == 0.5,
            "old parser timestamp beat corrected composition"
        );
        let other = read_body(&mut db, &address(43), GameBodyId(1)).await?;
        ensure!(
            other["body"]["materials"][0]["percent"] == 1.0,
            "regional correction hid another system"
        );
        let coverage =
            edda_catalog::coverage_for_system(&mut db, SystemAddress::new(42), 100).await?;
        let statuses = coverage["source_tiers"].as_array().unwrap();
        ensure!(
            statuses
                .iter()
                .any(|v| v["projection_status"] == "superseded")
                && statuses.iter().any(|v| v["projection_status"] == "active"),
            "projection and retention status conflated"
        );
        let generation = catalog_generation(&mut db).await?;
        load_extract(&mut db, &old.0).await?;
        load_extract(&mut db, &new.0).await?;
        ensure!(
            catalog_generation(&mut db).await? == generation,
            "unchanged retries advanced generation"
        );
        ensure!(
            edda_catalog::select_position(
                &mut db,
                SystemAddress::new(42),
                old_receipt["artifact_key"].as_str().unwrap(),
                generation,
                "superseded"
            )
            .await
            .is_err(),
            "invalidated coordinates can still be selected"
        );
        // An unchanged normalized stream is still a distinct parser projection.
        let mut meta: Value = serde_json::from_slice(&std::fs::read(new.0.join("manifest.json"))?)?;
        let prior: String = sqlx::query_scalar(
            "SELECT artifact_key FROM edda_catalog.source_artifact WHERE normalizer_revision=2",
        )
        .fetch_one(&mut db)
        .await?;
        meta["normalizer_revision"] = json!(3);
        std::fs::write(new.0.join("manifest.json"), serde_json::to_vec(&meta)?)?;
        let next = load_extract(&mut db, &new.0).await?;
        ensure!(
            next["artifact_key"] != prior && next["already_loaded"] == false,
            "normalizer-only revision reused old immutable artifact identity"
        );
        revision(&new, 2)?;
    }
    Ok(())
}
