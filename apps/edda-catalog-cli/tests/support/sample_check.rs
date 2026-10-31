//! Read-only public sample maintenance shared by explicit example and fixtures.
#![allow(dead_code)]
use anyhow::{Context, Result, ensure};
use edda_domain::PositionLy;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    time::Duration,
};

const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RESULT_BYTES: usize = 2 * 1024 * 1024;
fn bounded_json(path: &Path, limit: u64) -> Result<Value> {
    let bytes = read_bounded(path, limit)?;
    serde_json::from_slice(&bytes).context("invalid bounded public JSON input")
}
fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .context("unable to open public proof input")?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "public proof input exceeds limit"
    );
    Ok(bytes)
}
pub fn center(path: &Path) -> Result<PositionLy> {
    let value = bounded_json(path, 1024 * 1024)?;
    serde_json::from_value::<PositionLy>(value.get("coords").unwrap_or(&value).clone())?.validate()
}
#[derive(Debug)]
pub struct Expected {
    pub center: PositionLy,
    pub material: String,
    pub radius: f64,
    pub bodies: BTreeMap<(String, i64), (String, f64, f64)>,
}
pub fn expected(
    extract: &Path,
    center: PositionLy,
    radius: f64,
    material: &str,
) -> Result<Expected> {
    center.validate()?;
    ensure!(
        radius.is_finite() && (0.0..=1000.0).contains(&radius),
        "sample radius must be finite and 0–1000ly"
    );
    let material = material.trim().to_ascii_lowercase();
    ensure!(
        edda_domain::RAW_MATERIALS
            .iter()
            .any(|(key, _)| *key == material),
        "public sample comparison requires a registered raw material"
    );
    let bytes = read_bounded(&extract.join("systems.jsonl"), MAX_SOURCE_BYTES)?;
    let manifest = bounded_json(&extract.join("manifest.json"), 1024 * 1024)?;
    ensure!(
        manifest["output_sha256"].as_str() == Some(&format!("{:x}", Sha256::digest(&bytes))),
        "public sample output checksum mismatch"
    );
    if let Some(length) = manifest["output_bytes"].as_u64() {
        ensure!(
            length == bytes.len() as u64,
            "public sample byte count mismatch"
        );
    }
    let mut bodies = BTreeMap::new();
    let mut systems = 0usize;
    let mut body_count = 0usize;
    for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        systems += 1;
        ensure!(systems <= 4096, "public sample exceeds system bound");
        let row: Value = serde_json::from_slice(line).context("invalid public sample row")?;
        let system = &row["system"];
        let address = system["system_address"]
            .as_str()
            .context("public sample requires exact unsigned string addresses")?;
        address
            .parse::<u64>()
            .context("public sample address outside unsigned range")?;
        let position: PositionLy = serde_json::from_value(system["position_ly"].clone())
            .context("public sample needs known public coordinates")?;
        let distance = position.validate()?.distance_ly(center);
        let rows = system["bodies"]
            .as_array()
            .context("public sample body list missing")?;
        body_count += rows.len();
        ensure!(body_count <= 100000, "public sample exceeds body bound");
        for body in rows {
            if distance > radius || body["landable"] != true {
                continue;
            }
            let Some(percent) = body["material_percent"][&material].as_f64() else {
                continue;
            };
            ensure!(
                percent.is_finite() && (0.0..=100.0).contains(&percent),
                "invalid public sample percentage"
            );
            let id = body["game_body_id"]
                .as_i64()
                .context("public sample body identity missing/out of range")?;
            let name = body["name"]
                .as_str()
                .context("public sample body name missing")?;
            ensure!(name.len() <= 4096, "public sample body name exceeds bound");
            ensure!(
                bodies
                    .insert((address.into(), id), (name.into(), percent, distance))
                    .is_none(),
                "duplicate public sample body identity"
            );
            ensure!(
                bodies.len() <= 100,
                "public sample exceeds the bounded100-result comparison; narrow its public scope"
            );
        }
    }
    ensure!(systems > 0, "public sample is empty");
    Ok(Expected {
        center,
        material,
        radius,
        bodies,
    })
}
pub fn compare(expected: &Expected, result: &Value) -> Result<()> {
    ensure!(
        result["coverage"]["status"] == "partial" && result["has_more"] == false,
        "sample must remain partial and fit the bounded result window"
    );
    let rows = result["results"]
        .as_array()
        .context("material result list missing")?;
    let mut bodies = BTreeMap::new();
    for row in rows {
        let key = (
            row["system_address"]
                .as_str()
                .context("material result address missing")?
                .to_owned(),
            row["game_body_id"]
                .as_i64()
                .context("material result body identity missing")?,
        );
        let value = (
            row["body_name"]
                .as_str()
                .context("material result body name missing")?
                .to_owned(),
            row["material_percent"]
                .as_f64()
                .context("material result percentage missing")?,
            row["distance_ly"]
                .as_f64()
                .context("material result distance missing")?,
        );
        ensure!(
            row["landable"] == true,
            "nonlandable body matched default query"
        );
        ensure!(
            bodies.insert(key, value).is_none(),
            "material query repeated a body identity"
        );
    }
    ensure!(
        bodies.len() == expected.bodies.len(),
        "retained public candidate count differs from frozen source"
    );
    for (key, (name, percent, distance)) in &expected.bodies {
        let actual = bodies
            .get(key)
            .context("retained public body missing from frozen source comparison")?;
        ensure!(
            &actual.0 == name && actual.1 == *percent && (actual.2 - distance).abs() <= 1e-9,
            "retained body/percentage/distance differs from frozen public source"
        );
    }
    Ok(())
}
pub async fn counts(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('artifacts',(SELECT count(*) FROM edda_catalog.source_artifact),'bodies',(SELECT count(*) FROM edda_catalog.body_catalog),'materials',(SELECT count(*) FROM edda_catalog.body_material_observation),'observations',(SELECT count(*) FROM edda_catalog.body_observation),'generation',(SELECT generation FROM edda_catalog.catalog_state WHERE singleton))").fetch_one(db).await?)
}
pub async fn public_reader(database: &str, user: &str) -> Result<PgConnection> {
    ensure!(
        !database.is_empty() && !["postgres", "template0", "template1"].contains(&database),
        "use an explicit dedicated Edda catalog database"
    );
    ensure!(
        !user.is_empty(),
        "an explicit restricted public reader is required"
    );
    let options = PgConnectOptions::new()
        .database(database)
        .username(user)
        .application_name("edda-public-sample-check")
        .options([
            ("default_transaction_read_only", "on"),
            ("statement_timeout", "5000"),
            ("search_path", "pg_catalog,public"),
        ]);
    let mut db = tokio::time::timeout(Duration::from_secs(3), PgConnection::connect_with(&options))
        .await
        .context("public reader connection deadline exceeded")?
        .context("public reader connection failed")?;
    // The same effective boundary as MCP: reject privileged/owner/writer roles,
    // private schema access and even dormant private column SELECT grants.
    let unsafe_role:bool=sqlx::query_scalar("SELECT pg_catalog.bool_or(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls) FROM pg_catalog.pg_roles WHERE rolname IN(current_user,session_user)").fetch_one(&mut db).await?;
    let writable:bool=sqlx::query_scalar("SELECT pg_catalog.has_database_privilege(current_user,pg_catalog.current_database(),'CREATE') OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname IN ('public','edda_catalog','edda_read','edda_retention','edda_ingestion','edda_cache','edda_private','edda_commander') AND (pg_catalog.has_schema_privilege(current_user,n.oid,'CREATE') OR (n.nspname NOT IN ('public','edda_catalog','edda_read') AND pg_catalog.has_schema_privilege(current_user,n.oid,'USAGE')) OR pg_catalog.pg_has_role(current_user,n.nspowner,'MEMBER'))) OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname IN ('edda_catalog','edda_read') AND c.relkind IN ('r','p','v','m','f') AND (pg_catalog.has_table_privilege(current_user,c.oid,'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER') OR pg_catalog.has_any_column_privilege(current_user,c.oid,'INSERT,UPDATE,REFERENCES')))").fetch_one(&mut db).await?;
    let private_reads:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname IN ('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander') AND c.relkind IN ('r','p','v','m','f') AND pg_catalog.has_any_column_privilege(current_user,c.oid,'SELECT'))").fetch_one(&mut db).await?;
    ensure!(
        !unsafe_role && !writable && !private_reads,
        "public sample check requires a restricted read-only role; owner/admin/writer/private-reader credentials refused"
    );
    Ok(db)
}
pub async fn read_check(database: &str, user: &str, expected: &Expected) -> Result<Value> {
    let mut db = public_reader(database, user).await?;
    let before = counts(&mut db).await?;
    let result = edda_search::search_material(
        &mut db,
        expected.center,
        expected.radius,
        &expected.material,
        100,
        true,
    )
    .await?;
    compare(expected, &result)?;
    ensure!(
        counts(&mut db).await? == before,
        "public catalog changed during sample verification; rerun against a stable generation"
    );
    ensure!(
        serde_json::to_vec(&result)?.len() <= MAX_RESULT_BYTES,
        "public proof result exceeds artifact bound"
    );
    Ok(result)
}
pub fn save_new(path: &Path, result: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(result)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() <= MAX_RESULT_BYTES,
        "public proof result exceeds artifact bound"
    );
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .context("result output must be a new file in an existing directory")?
        .write_all(&bytes)?;
    Ok(())
}
pub fn summary(result: &Value, saved: bool) -> Result<Value> {
    let rows = result["results"]
        .as_array()
        .context("material result list missing")?;
    ensure!(
        rows.len() <= 100,
        "sample summary exceeds result count bound"
    );
    let summary = json!({"status":"passed","coverage":"partial","has_more":false,"catalog_generation":result["catalog_generation"].as_i64(),"result_count":rows.len(),"artifact_written":saved,"bodies":rows.iter().map(|body|json!({"system_address":body["system_address"],"game_body_id":body["game_body_id"],"body_name":body["body_name"].as_str().unwrap_or_default().chars().filter(|c|!c.is_control()).take(128).collect::<String>(),"material_percent":body["material_percent"],"distance_ly":body["distance_ly"]})).collect::<Vec<_>>()});
    ensure!(
        serde_json::to_vec(&summary)?.len() <= 128 * 1024,
        "sample summary exceeds output bound"
    );
    Ok(summary)
}
