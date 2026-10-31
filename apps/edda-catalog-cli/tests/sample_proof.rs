#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "support/sample_check.rs"]
mod sample_check;
use anyhow::{Context, Result, ensure};
use edda_domain::PositionLy;
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::process::Command;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("edda-sample-proof-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
async fn cli(database: &str, args: &[&str], success: bool) -> Result<Output> {
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"))
            .args(["--database", database])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("synthetic CLI deadline exceeded")??;
    ensure!(
        output.stdout.len() <= 2 * 1024 * 1024 && output.stderr.len() <= 65536,
        "synthetic CLI output exceeded bound"
    );
    ensure!(
        output.status.success() == success,
        "unexpected synthetic CLI status: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
async fn value(database: &str, args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_slice(
        &cli(database, args, true).await?.stdout,
    )?)
}
async fn search(database: &str, center: &Path, extra: &[&str]) -> Result<Value> {
    let mut args = vec![
        "search",
        "--center-file",
        center.to_str().context("nonUTF8 fixture path")?,
    ];
    args.extend_from_slice(extra);
    value(database, &args).await
}
fn sample_bodies() -> Value {
    let mut bodies = json!([
        common::body(1, "Synthetic A", json!([]), json!({"polonium":1.25})),
        common::body(2, "Synthetic B", json!([]), json!({"polonium":0.5})),
        common::body(
            3,
            "Synthetic Nonlandable",
            json!([]),
            json!({"polonium":99})
        ),
        common::body(4, "Synthetic Unknown", json!([]), json!({"polonium":99})),
        common::body(5, "Synthetic Missing Material", json!([]), Value::Null),
    ]);
    bodies[0]["body_address"] = json!("101");
    bodies[2]["landable"] = json!(false);
    bodies[3]["landable"] = Value::Null;
    bodies
}

#[tokio::test]
#[ignore = "isolated PostgreSQL actual CLI migrations/loading/source match/atomic failure proof"]
async fn actual_cli_sample_retry_failures_and_readonly_public_workflow() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let temp = Temp::new()?;
    for _ in 0..2 {
        ensure!(value(database.name(), &["migrate"]).await?["status"] == "applied");
    }
    let fixture = common::Extract::new(sample_bodies(), "rust-sample-valid")?;
    let source_bytes = fs::read(fixture.0.join("systems.jsonl"))?;
    let center = temp.0.join("center.json");
    fs::write(&center, br#"{"coords":{"x":0,"y":-1,"z":0}}"#)?;
    let center_value = sample_check::center(&center)?;
    let expected = sample_check::expected(&fixture.0, center_value, 150.0, "polonium")?;
    ensure!(expected.bodies.len() == 2);
    let first = value(
        database.name(),
        &["load", "--extract-dir", fixture.0.to_str().unwrap()],
    )
    .await?;
    ensure!(first["already_loaded"] == false);
    let mut admin = database.connect().await?;
    let before = sample_check::counts(&mut admin).await?;
    ensure!(
        value(
            database.name(),
            &["load", "--extract-dir", fixture.0.to_str().unwrap()]
        )
        .await?["already_loaded"]
            == true
            && sample_check::counts(&mut admin).await? == before
    );
    let result = search(
        database.name(),
        &center,
        &["--material", "polonium", "--radius-ly", "150", "--explain"],
    )
    .await?;
    sample_check::compare(&expected, &result)?;
    ensure!(
        result["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|body| body["distance_ly"] == 0.0)
            && result["query_plan"].is_array()
    );
    let limited = search(database.name(), &center, &["--limit", "1"]).await?;
    ensure!(limited["results"].as_array().unwrap().len() == 1 && limited["has_more"] == true);
    let empty = search(database.name(), &center, &["--material", "unobtainium"]).await?;
    ensure!(empty["results"] == json!([]) && empty["coverage"]["status"] == "partial");
    let corrupt = common::Extract::new(sample_bodies(), "rust-sample-corrupt")?;
    let mut raw = fs::read(corrupt.0.join("systems.jsonl"))?;
    raw.insert(raw.len() - 1, b' ');
    fs::write(corrupt.0.join("systems.jsonl"), raw)?;
    let failure = cli(
        database.name(),
        &["load", "--extract-dir", corrupt.0.to_str().unwrap()],
        false,
    )
    .await?;
    ensure!(
        String::from_utf8_lossy(&failure.stderr).contains("checksum mismatch")
            && sample_check::counts(&mut admin).await? == before
    );
    let mut conflicting = sample_bodies();
    conflicting[0]["body_address"] = json!(u64::MAX.to_string());
    let conflict = common::Extract::new(conflicting, "rust-sample-identity-conflict")?;
    let failure = cli(
        database.name(),
        &["load", "--extract-dir", conflict.0.to_str().unwrap()],
        false,
    )
    .await?;
    ensure!(
        String::from_utf8_lossy(&failure.stderr).contains("body address conflict")
            && sample_check::counts(&mut admin).await? == before
    );
    ensure!(
        search(database.name(), &center, &[]).await?["results"] == result["results"]
            && fs::read(fixture.0.join("systems.jsonl"))? == source_bytes
    );
    let mut tx = admin.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await?;
    let rejected = sqlx::query("DELETE FROM edda_catalog.system_catalog")
        .execute(&mut *tx)
        .await
        .unwrap_err();
    ensure!(rejected.to_string().contains("read-only"));
    tx.rollback().await?;
    ensure!(sample_check::counts(&mut admin).await? == before);
    // Exercise the exact explicit live-public helper using only this disposable
    // database and a newly enrolled restricted reader. Never touch edda-dev.
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_reader_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "reader").await?;
    let read = sample_check::read_check(database.name(), &login, &expected).await?;
    ensure!(read["results"] == result["results"] && read["query_plan"].is_array());
    let artifact = temp.0.join("public-result.json");
    sample_check::save_new(&artifact, &read)?;
    let artifact_bytes = fs::read(&artifact)?;
    ensure!(serde_json::from_slice::<Value>(&artifact_bytes)? == read);
    ensure!(
        sample_check::save_new(&artifact, &json!({"must":"not overwrite"})).is_err()
            && fs::read(&artifact)? == artifact_bytes
    );
    let summary = sample_check::summary(&read, true)?;
    ensure!(
        summary["result_count"] == 2
            && summary["coverage"] == "partial"
            && summary["artifact_written"] == true
            && !summary.to_string().contains("query_plan")
    );
    let owner: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&mut admin)
        .await?;
    ensure!(
        sample_check::public_reader(database.name(), &owner)
            .await
            .is_err(),
        "maintenance accepted owner/admin credentials"
    );
    sqlx::query(&format!(
        "GRANT UPDATE(canonical_name) ON edda_catalog.system_catalog TO {login}"
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        sample_check::public_reader(database.name(), &login)
            .await
            .is_err(),
        "maintenance accepted dormant column writes"
    );
    sqlx::query(&format!(
        "REVOKE UPDATE(canonical_name) ON edda_catalog.system_catalog FROM {login}"
    ))
    .execute(&mut admin)
    .await?;
    sqlx::raw_sql(&format!("CREATE SCHEMA edda_private;CREATE TABLE edda_private.sample_secret(secret TEXT);GRANT SELECT(secret) ON edda_private.sample_secret TO {login};")).execute(&mut admin).await?;
    ensure!(
        sample_check::public_reader(database.name(), &login)
            .await
            .is_err(),
        "maintenance accepted dormant private column reads"
    );
    ensure!(sample_check::counts(&mut admin).await? == before);
    Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL actual CLI exact ±150ly/cube/landability/unsigned identity proof"]
async fn geometry_uses_imported_projection_and_exact_production_search() -> Result<()> {
    let database = TestDatabase::create().await?;
    let temp = Temp::new()?;
    value(database.name(), &["migrate"]).await?;
    let systems=[("boundary-positive",150.0,0.0,0.0,json!(true)),("outside-radius",150.0001,0.0,0.0,json!(true)),("cube-false-positive",100.0,100.0,100.0,json!(true)),("boundary-negative",-150.0,0.0,0.0,json!(true)),("nonlandable",0.0,0.0,0.0,json!(false)),("unknown-landability",0.0,0.0,0.0,Value::Null)].into_iter().enumerate().map(|(i,(name,x,y,z,landable))|{
        let mut body=common::body(1,name,json!([]),json!({"polonium":1.0}));body["landable"]=landable;
        json!({"system_address":(u64::MAX-i as u64).to_string(),"name":name,"position_ly":{"x":x,"y":y,"z":z},"bodies":[body],"observed_at":null,"provider":"edsm"})
    }).collect::<Vec<_>>();
    let fixture = common::Extract::from_systems(&systems, "rust-sample-sphere")?;
    value(
        database.name(),
        &["load", "--extract-dir", fixture.0.to_str().unwrap()],
    )
    .await?;
    let center = temp.0.join("center.json");
    fs::write(&center, br#"{"x":0,"y":0,"z":0}"#)?;
    let result = search(database.name(), &center, &["--radius-ly", "150"]).await?;
    let expected = sample_check::expected(
        &fixture.0,
        sample_check::center(&center)?,
        150.0,
        "polonium",
    )?;
    sample_check::compare(&expected, &result)?;
    let rows = result["results"]
        .as_array()
        .context("result list missing")?;
    ensure!(rows.len() == 2 && rows.iter().all(|row| row["distance_ly"] == 150.0));
    ensure!(
        rows.iter()
            .any(|row| row["system_address"] == "18446744073709551615")
    );
    let names = rows
        .iter()
        .map(|v| v["system_name"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    ensure!(
        names
            == ["boundary-positive", "boundary-negative"]
                .into_iter()
                .collect()
    );
    Ok(())
}

#[test]
fn public_input_bounds_checksum_and_exact_comparison_are_explicit() -> Result<()> {
    let fixture = common::Extract::new(sample_bodies(), "rust-sample-inputs")?;
    let center = PositionLy {
        x: 0.0,
        y: -1.0,
        z: 0.0,
    };
    ensure!(sample_check::expected(&fixture.0, center, f64::INFINITY, "polonium").is_err());
    ensure!(sample_check::expected(&fixture.0, center, 150.0, "unobtainium").is_err());
    let expected = sample_check::expected(&fixture.0, center, 150.0, "POLONIUM")?;
    let mismatch = json!({"coverage":{"status":"partial"},"has_more":false,"results":[]});
    ensure!(sample_check::compare(&expected, &mismatch).is_err());
    let mut manifest: Value = serde_json::from_slice(&fs::read(fixture.0.join("manifest.json"))?)?;
    manifest["output_sha256"] = json!("0".repeat(64));
    fs::write(
        fixture.0.join("manifest.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    ensure!(
        sample_check::expected(&fixture.0, center, 150.0, "polonium")
            .unwrap_err()
            .to_string()
            .contains("checksum mismatch")
    );
    Ok(())
}
