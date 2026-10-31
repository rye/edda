//! Actual private API -> MCP -> restricted catalog proof; no live setup or speech.
#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../../crates/edda-private-journal/tests/support/mod.rs"]
mod private_fixture;
mod support;
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use edda_domain::PositionLy;
use edda_journal_protocol::JournalBatch;
use edda_private_journal::{ArchiveIndex, project_once};
use edda_test_support::TestDatabase;
use private_fixture::{Archive, Temp, private_write, record};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, RwLock},
    time::Duration,
};
use support::{Client, TemporaryToken};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

const READER: &str = "synthetic-private-api-mcp-reader-token";
const COLLECTOR: &str = "synthetic-private-api-collector-token";
const PRIVATE: &str = "PRIVATE_FIXTURE_CHAT_NOT_FOR_MCP_OUTPUT";
struct Api {
    child: Child,
    logs: Option<tokio::task::JoinHandle<Result<()>>>,
    base: String,
}
impl Api {
    async fn start(
        binary: &Path,
        archive: &Path,
        collector: &str,
        reader_token: &Path,
        collector_token: &Path,
    ) -> Result<Self> {
        let mut child = Command::new(binary)
            .args(["--bind", "127.0.0.1:0", "--data-dir"])
            .arg(archive)
            .args([
                "--collector-id",
                collector,
                "--commander-id",
                "synthetic",
                "--reader-token-file",
            ])
            .arg(reader_token)
            .arg("--token-file")
            .arg(collector_token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut lines = BufReader::new(
            child
                .stderr
                .take()
                .context("missing synthetic API stderr")?,
        )
        .lines();
        let base = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(line) = lines.next_line().await? {
                ensure!(
                    ![READER, COLLECTOR, PRIVATE]
                        .iter()
                        .any(|v| line.contains(v)),
                    "API logged secret or raw fixture data"
                );
                if let Some(address) = line
                    .strip_prefix("Edda journal prototype listening on ")
                    .and_then(|v| v.split_whitespace().next())
                {
                    return Ok::<_, anyhow::Error>(format!("http://{address}"));
                }
            }
            anyhow::bail!("synthetic API exited before startup")
        })
        .await??;
        let logs = tokio::spawn(async move {
            while let Some(line) = lines.next_line().await? {
                ensure!(
                    ![READER, COLLECTOR, PRIVATE]
                        .iter()
                        .any(|v| line.contains(v)),
                    "API logged secret or raw fixture data"
                );
            }
            Ok(())
        });
        Ok(Self {
            child,
            logs: Some(logs),
            base,
        })
    }
    async fn stop(mut self) -> Result<()> {
        self.child.start_kill()?;
        tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await??;
        if let Some(logs) = self.logs.take() {
            tokio::time::timeout(Duration::from_secs(2), logs).await???;
        }
        Ok(())
    }
}
impl Drop for Api {
    fn drop(&mut self) {
        if let Some(logs) = self.logs.take() {
            logs.abort();
        }
    }
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn fake_context(
    State(location): State<Arc<RwLock<Option<[f64; 3]>>>>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some(&format!("Bearer {READER}"))
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(
        json!({"confirmed_location":location.read().unwrap().map(|position|json!({"star_pos_ly":position,"system_name":"Synthetic Private Location","system_address":"18446744073709551615","observed_at":"2001-01-01T00:00:00Z","received_at_unix":100,"sequence":40,"private_chat":PRIVATE})),"target":{"star_pos_ly":[0,0,0]},"transport_gap":false,"private_chat":PRIVATE}),
    ))
}
async fn failed(client: &mut Client, args: Value, expected: Option<&str>) -> Result<()> {
    let result = client
        .request(
            "tools/call",
            json!({"name":"search_bodies","arguments":args}),
        )
        .await;
    let text = match result {
        Ok(value) => {
            ensure!(
                value["isError"] == true,
                "invalid query unexpectedly succeeded"
            );
            value.to_string()
        }
        Err(error) => error.to_string(),
    };
    ensure!(
        !text.contains(PRIVATE),
        "MCP failure exposed unrelated private response fields"
    );
    if let Some(expected) = expected {
        ensure!(
            text.contains(expected),
            "MCP failure omitted its safe reason"
        );
    }
    Ok(())
}
async fn public_count(db: &mut PgConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
            .fetch_one(db)
            .await?,
    )
}
async fn cli_search(
    binary: &Path,
    database: &str,
    base: &str,
    token: &Path,
    success: bool,
) -> Result<Value> {
    let mut command = Command::new(binary);
    command
        .args([
            "--database",
            database,
            "search",
            "--commander-server",
            base,
            "--token-file",
        ])
        .arg(token)
        .args([
            "--allow-insecure-http",
            "--radius-ly",
            "150",
            "--material",
            "polonium",
        ]);
    let output = private_fixture::run(command, success).await?;
    if success {
        Ok(serde_json::from_slice(&output.stdout)?)
    } else {
        Ok(Value::Null)
    }
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL, real API/catalog CLI/MCP center, raw-mirror and reader/degraded-catalog proof"]
async fn private_api_and_mcp_centers_preserve_source_age_scope_and_partial_public_coverage()
-> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_reader_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    edda_private_journal::migrate(&mut db).await?;
    let public = common::Extract::for_system(
        77,
        "Synthetic Public",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        json!([common::body(
            1,
            "Synthetic Public 1",
            Value::Null,
            json!({"polonium":1.25})
        )]),
        "synthetic upstream",
    )?;
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(public.0.join("manifest.json"))?)?;
    let digest = manifest["source_sha256"].clone();
    manifest["source_label"] = json!(PRIVATE);
    manifest["center_ly"] = json!({"x":0,"y":0,"z":0});
    manifest["radius_ly"] = json!(150);
    private_write(
        &public.0.join("manifest.json"),
        &serde_json::to_vec(&manifest)?,
    )?;
    edda_catalog::load_extract(&mut db, &public.0).await?;
    edda_runtime::configure_roles(&mut db, &roles).await?;
    edda_runtime::authorize_login(&mut db, &login, "reader").await?;
    let mut reader = PgConnection::connect_with(&database.options().username(&login)).await?;
    sqlx::query("SET default_transaction_read_only=off")
        .execute(&mut reader)
        .await?;
    ensure!(
        sqlx::query("DELETE FROM edda_catalog.system_catalog")
            .execute(&mut reader)
            .await
            .is_err(),
        "reader could disable read-only convention and write"
    );
    ensure!(public_count(&mut reader).await? == 1);
    ensure!(
        sqlx::query("SELECT * FROM edda_private.journal_event")
            .fetch_all(&mut reader)
            .await
            .is_err(),
        "reader could access private mirror"
    );
    let temp = Temp::new("commander-catalog-rust")?;
    let archive = Archive::new(
        &temp.0,
        "archive",
        "synthetic-collector",
        "synthetic-stream",
    )?;
    let initial = [
        record(
            1,
            json!({"event":"Location","timestamp":"2001-01-01T00:00:00Z","SystemAddress":18446744073709551615u64,"StarSystem":"Synthetic Private Origin","StarPos":[0,0,0],"private_chat":PRIVATE}),
        ),
        record(
            2,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":12}],"Manufactured":[],"Encoded":[]}),
        ),
        record(
            3,
            json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3}),
        ),
        record(
            4,
            json!({"event":"StartJump","StarSystem":"Planned Only","SystemAddress":999}),
        ),
    ];
    archive.legacy(&initial[0])?;
    archive.batch(&initial[1..])?;
    let mut index = ArchiveIndex::scan(&archive.path, 256)?;
    project_once(&mut db, &mut index, 256).await?;
    ensure!(
        public_count(&mut db).await? == 1,
        "private raw mirror promoted a public system"
    );
    let api_binary = private_fixture::binary("edda-ingest-api").await?;
    let catalog_binary = private_fixture::binary("edda-catalog-cli").await?;
    let reader_token = TemporaryToken::new(READER)?;
    let collector_token = TemporaryToken::new(COLLECTOR)?;
    let api = Api::start(
        &api_binary,
        &archive.path,
        &archive.collector,
        &reader_token.0,
        &collector_token.0,
    )
    .await?;
    let mut client = Client::start_at(
        &reader_token.0,
        &api.base,
        Some((database.name(), &login)),
        &[],
    )
    .await?;
    let tools = client.request("tools/list", json!({})).await?;
    let search = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "search_bodies")
        .unwrap();
    ensure!(search["annotations"]["readOnlyHint"] == false);
    let first = client
        .call("search_bodies", json!({"material":"Polonium"}))
        .await?;
    ensure!(
        first["results"].as_array().unwrap().len() == 1
            && first["results"][0]["body_name"] == "Synthetic Public 1"
            && first["results"][0]["material_percent"] == 1.25
            && first["results"][0]["distance_ly"] == 0.0
    );
    ensure!(
        first["center_ly"] == json!({"x":0.0,"y":0.0,"z":0.0})
            && first["center_context"]["system_address"] == "18446744073709551615"
    );
    ensure!(
        first["center_context"]["observed_at"] == "2001-01-01T00:00:00Z"
            && first["center_context"]["source_age_status"] == "known"
            && first["center_context"]["source_age_seconds"]
                .as_u64()
                .unwrap()
                >= 6 * 86400
            && first["center_context"]["receipt_age_seconds"]
                .as_u64()
                .unwrap()
                < first["center_context"]["source_age_seconds"]
                    .as_u64()
                    .unwrap()
    );
    ensure!(
        first["coverage"]["status"] == "partial"
            && first["coverage"]["nearby_retained_systems"] == 1
            && first["hydration"]["status"] == "unavailable"
            && !first.to_string().contains(PRIVATE)
    );
    ensure!(
        first["coverage"]["source_artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["source_sha256"] == digest)
    );
    for source in first["coverage"]["source_artifacts"].as_array().unwrap() {
        for key in [
            "source_label",
            "extraction_center_ly",
            "extraction_radius_ly",
        ] {
            ensure!(source.get(key).is_none());
        }
    }
    let cli = cli_search(
        &catalog_binary,
        database.name(),
        &api.base,
        &reader_token.0,
        true,
    )
    .await?;
    ensure!(
        cli["results"] == first["results"]
            && cli["center_context"]["observed_at"] == first["center_context"]["observed_at"]
    );
    let inventory = client.call("get_material_inventory", json!({})).await?;
    ensure!(inventory["materials"]["Raw"]["polonium"] == 15);
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let projector = private_fixture::binary("edda-journal-projector").await?;
    let mut follow = Command::new(projector)
        .args(["--database", database.name(), "project", "--archive-dir"])
        .arg(&archive.path)
        .args(["--batch-size", "256", "--follow", "--poll-seconds", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let moved = record(
        5,
        json!({"event":"FSDJump","timestamp":chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).to_rfc3339(),"SystemAddress":88,"StarSystem":"Synthetic Private Arrival","StarPos":[1000,0,0]}),
    );
    let receipt: Value = http
        .post(format!("{}/v1/collector/events", api.base))
        .bearer_auth(COLLECTOR)
        .json(&JournalBatch {
            schema_version: 1,
            collector_id: archive.collector.clone(),
            stream_id: archive.stream.clone(),
            batch_id: "synthetic-movement".into(),
            records: vec![moved.record.clone()],
        })
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(receipt["accepted"] == json!([moved.record.event_id]));
    tokio::time::timeout(Duration::from_secs(8),async {
        loop {
            ensure!(follow.try_wait()?.is_none(),"projector follow exited before API-generated movement");
            let cursor:String=sqlx::query_scalar("SELECT projected_through::text FROM edda_private.journal_stream WHERE collector_id=$1 AND stream_id=$2").bind(&archive.collector).bind(&archive.stream).fetch_one(&mut db).await?;
            if cursor=="5" {return Ok::<_,anyhow::Error>(());}tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    follow.start_kill()?;
    tokio::time::timeout(Duration::from_secs(5), follow.wait()).await??;
    let moved_result = client
        .call("search_bodies", json!({"material":"polonium"}))
        .await?;
    ensure!(
        moved_result["center_ly"] == json!({"x":1000.0,"y":0.0,"z":0.0})
            && moved_result["results"] == json!([])
            && moved_result["coverage"]["nearby_retained_systems"] == 0
            && moved_result["coverage"]["empty_result_reason"] == "no_retained_systems_in_radius"
            && moved_result["coverage"]["status"] == "partial"
    );
    let cli = cli_search(
        &catalog_binary,
        database.name(),
        &api.base,
        &reader_token.0,
        true,
    )
    .await?;
    ensure!(
        cli["center_ly"] == moved_result["center_ly"] && cli["results"] == moved_result["results"]
    );
    let mut index = ArchiveIndex::scan(&archive.path, 256)?;
    let report = project_once(&mut db, &mut index, 256).await?;
    ensure!(
        report.projected_through == "5"
            && public_count(&mut db).await? == 1
            && edda_catalog::catalog_generation(&mut db).await? == 1
    );
    client.close().await?;
    api.stop().await?;

    let empty = Archive::new(&temp.0, "empty", "synthetic-collector", "empty-stream")?;
    let api = Api::start(
        &api_binary,
        &empty.path,
        &empty.collector,
        &reader_token.0,
        &collector_token.0,
    )
    .await?;
    let mut client = Client::start_at(
        &reader_token.0,
        &api.base,
        Some((database.name(), &login)),
        &[],
    )
    .await?;
    failed(
        &mut client,
        json!({"material":"polonium"}),
        Some("center_unavailable"),
    )
    .await?;
    cli_search(
        &catalog_binary,
        database.name(),
        &api.base,
        &reader_token.0,
        false,
    )
    .await?;
    let explicit = json!({"material":"polonium","radius_ly":0,"center_ly":{"x":0,"y":0,"z":0}});
    ensure!(client.call("search_bodies", explicit.clone()).await?["results"] == first["results"]);
    for invalid in [
        json!({"material":"polonium","limit":101}),
        json!({"material":"polonium","radius_ly":-1}),
        json!({"material":"polonium","radius_ly":1001}),
        json!({"material":"polonium'; DELETE FROM x"}),
        json!({"material":"polonium","commander":"other"}),
    ] {
        failed(&mut client, invalid, None).await?;
    }
    let mut wrong = Client::start_at(
        &collector_token.0,
        &api.base,
        Some((database.name(), &login)),
        &[],
    )
    .await?;
    failed(&mut wrong, json!({"material":"polonium"}), None).await?;
    wrong.close().await?;
    let owner: String = sqlx::query_scalar("SELECT current_user")
        .fetch_one(&mut db)
        .await?;
    let mut privileged = Client::start_at(
        &reader_token.0,
        &api.base,
        Some((database.name(), &owner)),
        &[],
    )
    .await?;
    failed(
        &mut privileged,
        explicit.clone(),
        Some("catalog reader unavailable"),
    )
    .await?;
    privileged.close().await?;
    let mut degraded = Client::start_at(&reader_token.0, &api.base, None, &[]).await?;
    ensure!(
        degraded.call("get_commander_context", json!({})).await?["confirmed_location"].is_null()
    );
    failed(&mut degraded, explicit.clone(), Some("catalog_unavailable")).await?;
    degraded.close().await?;
    api.stop().await?;
    ensure!(
        client.call("search_bodies", explicit.clone()).await?["results"] == first["results"],
        "public explicit query depended on private API availability"
    );
    client.close().await?;

    // An adversarial extra field from even an authenticated API is not copied
    // into MCP center metadata or failure text. A planned target is not a center.
    let location = Arc::new(RwLock::new(Some([0.0, 0.0, 0.0])));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let app = Router::new()
        .route("/v1/commander/context", get(fake_context))
        .with_state(location.clone());
    let _server = Server(tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    }));
    let mut fake =
        Client::start_at(&reader_token.0, &base, Some((database.name(), &login)), &[]).await?;
    let value = fake
        .call("search_bodies", json!({"material":"polonium"}))
        .await?;
    ensure!(
        !value.to_string().contains(PRIVATE)
            && value["center_context"]["source_age_seconds"]
                != value["center_context"]["receipt_age_seconds"]
    );
    ensure!(
        !fake
            .call("get_commander_context", json!({}))
            .await?
            .to_string()
            .contains(PRIVATE)
    );
    *location.write().unwrap() = Some([150.0001, 0.0, 0.0]);
    let outside = fake
        .call("search_bodies", json!({"material":"polonium"}))
        .await?;
    ensure!(
        outside["results"] == json!([])
            && outside["coverage"]["empty_result_reason"] == "no_retained_systems_in_radius"
    );
    *location.write().unwrap() = None;
    failed(
        &mut fake,
        json!({"material":"polonium"}),
        Some("center_unavailable"),
    )
    .await?;
    ensure!(fake.call("search_bodies", explicit).await?["results"] == first["results"]);
    fake.close().await?;
    ensure!(
        public_count(&mut db).await? == 1 && edda_catalog::catalog_generation(&mut db).await? == 1
    );
    Ok(())
}
