use anyhow::{Result, ensure};
use edda_catalog::{
    load_extract,
    read::{SystemSelector, read_body},
};
use edda_domain::{GameBodyId, SystemAddress, SystemObservation};
use edda_sources::{
    AdapterKind, ArtifactContext, EdsmPairContext, SourceCapabilities, read_edsm_pair,
    stream_spansh_checked,
};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor, path::PathBuf};

const RAW: &[u8] = include_bytes!("../../../crates/edda-sources/tests/fixtures/spansh-array.json");
struct Extract(PathBuf);
impl Extract {
    fn new(
        system: Value,
        provider: &str,
        revision: Option<u32>,
        format: u32,
        raw: &[u8],
    ) -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("edda-source-revision-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        let mut bytes = serde_json::to_vec(&json!({"distance_ly":0,"system":system}))?;
        bytes.push(b'\n');
        fs::write(path.join("systems.jsonl"), &bytes)?;
        let mut manifest = json!({"format_version":format,"source":provider,"source_sha256":format!("{:x}",Sha256::digest(raw)),"output_sha256":format!("{:x}",Sha256::digest(&bytes)),"source_scan_complete":true,"systems_selected":1,"bodies_selected":system["bodies"].as_array().map_or(0,Vec::len),"coverage":{"status":"partial"}});
        if let Some(revision) = revision {
            manifest["normalizer_revision"] = json!(revision);
        }
        if format == 2 {
            manifest["projection_families"] = json!(["system", "body"]);
            manifest["source_capabilities"] =
                serde_json::to_value(SourceCapabilities::for_adapter(if provider == "spansh" {
                    AdapterKind::SpanshSystemArray
                } else {
                    AdapterKind::EdsmSystemBodyPair
                }))?;
            manifest["source_container"] =
                json!({"container":"plain_json","private_diagnostic":"PRIVATE manifest evidence"});
        }
        fs::write(path.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
        Ok(Self(path))
    }
}
impl Drop for Extract {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL source mapping revision and format compatibility proof"]
async fn new_spansh_unknown_arrival_supersedes_retained_legacy_value_without_changing_edsm()
-> Result<()> {
    let mut systems: Vec<SystemObservation> = vec![];
    stream_spansh_checked(
        &mut Cursor::new(RAW),
        4096,
        &ArtifactContext::default(),
        |row| {
            systems.push(row);
            Ok::<_, anyhow::Error>(())
        },
    )?;
    let new = serde_json::to_value(&systems[0])?;
    let mut old = new.clone();
    old["bodies"][0]["arrival_distance_ls"] = json!(1234.5);
    let old = Extract::new(old, "spansh", Some(2), 2, RAW)?;
    let new = Extract::new(new, "spansh", Some(3), 2, RAW)?;
    for reverse in [false, true] {
        let database = TestDatabase::create().await?;
        let mut db = database.connect().await?;
        edda_catalog::migrate(&mut db).await?;
        if reverse {
            load_extract(&mut db, &new.0).await?;
            load_extract(&mut db, &old.0).await?;
        } else {
            load_extract(&mut db, &old.0).await?;
            load_extract(&mut db, &new.0).await?;
        }
        let selector = SystemSelector::Address {
            system_address: SystemAddress::new(u64::MAX),
        };
        let body = read_body(&mut db, &selector, GameBodyId(1)).await?;
        ensure!(
            body["body"]["attributes"]["arrival_distance_ls"].is_null(),
            "superseded Spansh LS value escaped the corrected projection"
        );
        ensure!(
            body["body"]["attributes"]["temperature_k"] == 150.5,
            "body was missing rather than corrected"
        );
        let old_values:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE a.provider='spansh' AND a.normalizer_revision=2 AND o.arrival_distance_ls=1234.5").fetch_one(&mut db).await?;
        ensure!(old_values == 1, "historical observation was overwritten");
        let public: Vec<Value> =
            sqlx::query_scalar("SELECT manifest FROM edda_catalog.source_artifact")
                .fetch_all(&mut db)
                .await?;
        ensure!(
            public.iter().all(|m| m.get("source_capabilities").is_none()
                && m.get("source_container").is_none()
                && !m.to_string().contains("PRIVATE")),
            "private capability/container metadata leaked"
        );
        // Historical format 1, without new metadata/revision fields, remains
        // readable as its original revision 1 identity.
        let system = br#"{"id64":7,"name":"Synthetic EDSM","coords":{"x":1,"y":2,"z":3}}"#;
        let raw_bodies=br#"{"id64":7,"name":"Synthetic EDSM","bodies":[{"bodyId":1,"name":"Synthetic EDSM 1","distanceToArrival":42.5}]}"#;
        let edsm = read_edsm_pair(
            &mut Cursor::new(system),
            &mut Cursor::new(raw_bodies),
            4096,
            &EdsmPairContext::default(),
        )?
        .observation;
        let edsm = serde_json::to_value(edsm)?;
        let legacy = Extract::new(edsm.clone(), "edsm", None, 1, raw_bodies)?;
        let modern = Extract::new(edsm, "edsm", Some(2), 2, raw_bodies)?;
        load_extract(&mut db, &legacy.0).await?;
        load_extract(&mut db, &modern.0).await?;
        let body = read_body(
            &mut db,
            &SystemSelector::Address {
                system_address: SystemAddress::new(7),
            },
            GameBodyId(1),
        )
        .await?;
        ensure!(
            body["body"]["attributes"]["arrival_distance_ls"] == 42.5,
            "EDSM legacy LS mapping changed"
        );
        let revisions:Vec<i32>=sqlx::query_scalar("SELECT normalizer_revision FROM edda_catalog.source_artifact WHERE provider='edsm' ORDER BY normalizer_revision").fetch_all(&mut db).await?;
        ensure!(
            revisions == vec![1, 2],
            "old format identity was upgraded or discarded"
        );
    }
    Ok(())
}
