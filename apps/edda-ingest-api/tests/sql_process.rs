//! Opt-in SQL authority over actual HTTP, isolated PostgreSQL and owned child.
#![cfg(unix)]
#[path = "sql_process_support/construction.rs"]
mod construction;
#[path = "sql_process_support/history_replay.rs"]
mod history_replay;
#[path = "sql_process_support/parser_upgrade.rs"]
mod parser_upgrade;
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalBatch, JournalRecord, SCHEMA_VERSION, event_id};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;

const TRANSPORT: &str = "synthetic-sql-process-transport-credential";
const READER: &str = "synthetic-sql-process-reader-credential";
const INTEREST: &str = "synthetic-sql-process-interest-credential";
const PRIVATE: &str = "PRIVATE_SQL_PROCESS_TEXT_MUST_STAY_PRIVATE";
const COLLECTOR: &str = "sql-process";
const COMMANDER: &str = "synthetic-sql";
const STREAM: &str = "sql-process-stream";
fn directory(path: &Path) -> Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn record(sequence: u64, mut event: Value) -> JournalRecord {
    event
        .as_object_mut()
        .unwrap()
        .entry("timestamp")
        .or_insert(json!("2000-01-01T00:00:00Z"));
    let raw_line = format!("{}\n", event);
    let file_id = "synthetic-sql-file\0opaque".to_owned();
    let byte_offset = sequence * 4096;
    JournalRecord {
        sequence,
        event_id: event_id(&file_id, byte_offset, &raw_line),
        file_id,
        byte_offset,
        raw_line,
    }
}
fn batch(records: Vec<JournalRecord>) -> JournalBatch {
    JournalBatch {
        schema_version: SCHEMA_VERSION,
        collector_id: COLLECTOR.into(),
        stream_id: STREAM.into(),
        batch_id: uuid::Uuid::new_v4().to_string(),
        records,
    }
}
struct LoggedChild {
    child: Child,
    log: PathBuf,
}
impl LoggedChild {
    fn spawn(mut command: Command, log: PathBuf) -> Result<Self> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&log)?;
        let child = command
            .stdin(Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()?;
        Ok(Self { child, log })
    }
    fn log(&self) -> Result<String> {
        ensure!(
            fs::metadata(&self.log)?.len() <= 1048576,
            "owned API diagnostics exceeded cap"
        );
        let value = fs::read_to_string(&self.log)?;
        for forbidden in [TRANSPORT, READER, INTEREST, PRIVATE] {
            ensure!(
                !value.contains(forbidden),
                "owned API diagnostics exposed private input"
            );
        }
        Ok(value)
    }
    async fn stop(&mut self, graceful: bool) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        if graceful {
            ensure!(unsafe { libc::kill(i32::try_from(self.child.id())?, libc::SIGINT) } == 0);
        } else {
            self.child.kill()?;
        }
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Some(status) = self.child.try_wait()? {
                    ensure!(
                        !graceful || status.success(),
                        "SQL API graceful shutdown failed"
                    );
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        self.log()?;
        Ok(())
    }
}
impl Drop for LoggedChild {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
struct Fixture {
    // Drop a running child before deleting its raw authority or PostgreSQL.
    child: Option<LoggedChild>,
    admin: PgConnection,
    database: IsolatedDatabase,
    cluster: IsolatedPostgres,
    root: PathBuf,
    raw: PathBuf,
    config: PathBuf,
    authority: ApiAuthority,
    writer_login: String,
    reader_login: String,
    interest_login: String,
    client: reqwest::Client,
    bind: SocketAddr,
    base: String,
    starts: usize,
    source_max_age_seconds: Option<u32>,
}
impl Fixture {
    async fn new() -> Result<Self> {
        Self::with_history_capacity(5000, 1000, 128, 128).await
    }
    async fn with_history_capacity(
        records: u32,
        artifacts: u32,
        systems: u32,
        bodies_per_system: u32,
    ) -> Result<Self> {
        Self::with_collector_history(records, artifacts, systems, bodies_per_system, false).await
    }
    async fn with_collector_history(
        records: u32,
        artifacts: u32,
        systems: u32,
        bodies_per_system: u32,
        collector: bool,
    ) -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut admin = database.connect().await?;
        let root = cluster.root().join("http-proof");
        directory(&root)?;
        let stream = if collector {
            let mut store = edda_collector::Store::open(&root.join("collector"))?;
            store.enroll(COLLECTOR)?;
            store.state.stream_id.clone()
        } else {
            STREAM.into()
        };
        let profile = CommanderProfile {
            profile_id: uuid::Uuid::new_v4(),
            commander_id: CommanderId::new(COMMANDER)?,
            collector_id: CollectorId::new(COLLECTOR)?,
            stream_id: stream.clone(),
            max_history_records: records,
            max_raw_bytes: 67108864,
            max_archive_bytes: 100663296,
            max_artifacts: artifacts,
            checkpoint: CheckpointBounds {
                max_bytes: 1048576,
                max_material_items_per_category: 512,
                max_material_name_bytes: 128,
                max_exploration_systems: systems,
                max_exploration_bodies_per_system: bodies_per_system,
                max_warning_codes: 64,
            },
        };
        let roles = CommanderRoles::with_prefix(database.name());
        edda_runtime::configure_commander_profile(&mut admin, &profile, &roles).await?;
        let writer_login = format!("{}_writer", database.name());
        let reader_login = format!("{}_reader", database.name());
        let interest_login = format!("{}_interest", database.name());
        for (login, capability) in [
            (&writer_login, edda_runtime::CommanderCapability::Ingest),
            (&reader_login, edda_runtime::CommanderCapability::Reader),
            (&interest_login, edda_runtime::CommanderCapability::Interest),
        ] {
            edda_runtime::authorize_commander_login(
                &mut admin,
                login,
                capability,
                profile.profile_id,
            )
            .await?;
        }
        let raw = root.join("raw");
        directory(&raw)?;
        directory(&raw.join("records"))?;
        directory(&raw.join("batches"))?;
        write(&raw.join("store.lock"), b"")?;
        write(
            &raw.join("enrollment.json"),
            &serde_json::to_vec(&json!({"collector_id":COLLECTOR,"stream_id":stream}))?,
        )?;
        bootstrap_archive(&mut admin, &raw, 60).await?;
        let generation = new_generation(&mut admin, 1, 1).await?;
        replay_generation(&mut admin, &raw, generation, 60).await?;
        activate_runtime_generation(&mut admin, generation, None).await?;
        let authority = prepare_api(&mut admin, &raw, 60).await?;
        for (name, value) in [
            ("transport.token", TRANSPORT),
            ("reader.token", READER),
            ("interest.token", INTEREST),
        ] {
            write(&root.join(name), value.as_bytes())?;
        }
        let config = root.join("sql.json");
        write(
            &config,
            &serde_json::to_vec(
                &json!({"version":1,"authority":authority,"socket_dir":cluster.socket_dir(),"port":55432,"database":database.name(),"writer":{"username":writer_login,"password_file":null},"reader":{"username":reader_login,"password_file":null},"interest":{"username":interest_login,"password_file":null}}),
            )?,
        )?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            child: None,
            admin,
            database,
            cluster,
            root,
            raw,
            config,
            authority,
            writer_login,
            reader_login,
            interest_login,
            client,
            bind: "127.0.0.1:0".parse()?,
            base: String::new(),
            starts: 0,
            source_max_age_seconds: None,
        })
    }
    fn command(&self, config: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_edda-ingest-api"));
        if let Some(maximum) = self.source_max_age_seconds {
            command
                .arg("--private-source-max-age-seconds")
                .arg(maximum.to_string());
        }
        command
            .env_clear()
            .arg("--no-config")
            .args([
                "--bind",
                &self.bind.to_string(),
                "--commander-id",
                COMMANDER,
                "--collector-id",
                COLLECTOR,
                "--data-dir",
            ])
            .arg(&self.raw)
            .arg("--commander-sql-config")
            .arg(config)
            .arg("--token-file")
            .arg(self.root.join("transport.token"))
            .arg("--reader-token-file")
            .arg(self.root.join("reader.token"))
            .arg("--interest-token-file")
            .arg(self.root.join("interest.token"));
        command
    }
    async fn start(&mut self) -> Result<()> {
        ensure!(self.child.is_none());
        self.starts += 1;
        self.child = Some(LoggedChild::spawn(
            self.command(&self.config),
            self.root.join(format!("api-{}.log", self.starts)),
        )?);
        self.bind = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let child = self.child.as_mut().unwrap();
                let log = child.log()?;
                ensure!(
                    child.child.try_wait()?.is_none(),
                    "owned SQL API exited before listening"
                );
                if let Some(address) = log
                    .split_inclusive('\n')
                    .filter(|line| line.ends_with('\n'))
                    .find_map(|line| {
                        line.strip_prefix("Edda journal prototype listening on ")
                            .and_then(|rest| rest.split_whitespace().next())
                    })
                {
                    return Ok::<_, anyhow::Error>(address.parse::<SocketAddr>()?);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        self.base = format!("http://{}", self.bind);
        self.wait_ready(true).await
    }
    async fn stop(&mut self, graceful: bool) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            child.stop(graceful).await?;
        }
        Ok(())
    }
    async fn wait_ready(&self, expected: bool) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let ready = self
                    .client
                    .get(format!("{}/health/ready", self.base))
                    .timeout(Duration::from_secs(1))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success());
                if ready == expected {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        Ok(())
    }
    async fn get(&self, path: &str, token: &str) -> Result<Value> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(token)
            .send()
            .await?
            .error_for_status()?;
        let raw = response.bytes().await?;
        ensure!(raw.len() <= 2097152);
        Ok(serde_json::from_slice(&raw)?)
    }
    async fn post(&self, input: &JournalBatch) -> Result<Value> {
        Ok(self
            .client
            .post(format!("{}/v1/collector/events", self.base))
            .bearer_auth(TRANSPORT)
            .json(input)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
    async fn wait_through(&self, through: u64) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let context = self.get("/v1/commander/context", READER).await?;
                if context["processed_through"] == through {
                    return Ok::<_, anyhow::Error>(context);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?
    }
    async fn writer(&self) -> Result<PgConnection> {
        Ok(
            PgConnection::connect_with(&self.database.options().username(&self.writer_login))
                .await?,
        )
    }
    async fn raw_request(
        &self,
        path: &str,
        token: &str,
        body: Option<&JournalBatch>,
    ) -> Result<tokio::net::TcpStream> {
        let mut socket = tokio::net::TcpStream::connect(self.bind).await?;
        let (method, bytes) = match body {
            Some(value) => ("POST", serde_json::to_vec(value)?),
            None => ("GET", vec![]),
        };
        let header = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.bind,
            bytes.len()
        );
        socket.write_all(header.as_bytes()).await?;
        socket.write_all(&bytes).await?;
        Ok(socket)
    }
    async fn waiting(
        &mut self,
        login: &str,
        event: &str,
        expected: i64,
        maximum: Duration,
    ) -> Result<()> {
        tokio::time::timeout(maximum, async {
            loop {
                let count: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_catalog.pg_stat_activity WHERE datname=$1 AND usename=$2 AND wait_event=$3")
                    .bind(self.database.name()).bind(login).bind(event).fetch_one(&mut self.admin).await?;
                if count == expected { return Ok::<_,anyhow::Error>(()); }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }).await.context("owned SQL request did not reach expected wait boundary")??;
        Ok(())
    }
}
struct Sse {
    response: reqwest::Response,
    buffer: Vec<u8>,
}
impl Sse {
    async fn connect(f: &Fixture, types: &str) -> Result<Self> {
        let response = f
            .client
            .get(format!("{}/v1/commander/events?types={types}", f.base))
            .bearer_auth(READER)
            .send()
            .await?
            .error_for_status()?;
        Ok(Self {
            response,
            buffer: vec![],
        })
    }
    async fn next(&mut self) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(end) = self.buffer.windows(2).position(|v| v == b"\n\n") {
                    let frame = self.buffer.drain(..end + 2).collect::<Vec<_>>();
                    let text = std::str::from_utf8(&frame)?;
                    if let Some(data) = text.lines().find_map(|line| line.strip_prefix("data: ")) {
                        return Ok::<_, anyhow::Error>(serde_json::from_str(data)?);
                    }
                } else {
                    let bytes = self.response.chunk().await?.context("private SSE closed")?;
                    ensure!(self.buffer.len() + bytes.len() <= 2097152);
                    self.buffer.extend_from_slice(&bytes);
                }
            }
        })
        .await?
    }
    async fn event(&mut self, sequence: u64) -> Result<Value> {
        for _ in 0..64 {
            let message = self.next().await?;
            if message["type"] == "event" {
                ensure!(
                    message["event"]["sequence"] == sequence,
                    "unexpected live/replayed event sequence"
                );
                return Ok(message["event"].clone());
            }
        }
        anyhow::bail!("expected private live event did not arrive")
    }
}

#[tokio::test]
#[ignore = "owned isolated PostgreSQL and actual HTTP SQL authority audiences/gaps/idempotency/restart/live-only SSE proof"]
async fn sql_http_receipts_audiences_and_restart_keep_raw_and_live_boundaries() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(60), http_contract()).await??;
    Ok(())
}
async fn http_contract() -> Result<()> {
    let mut f = Fixture::new().await?;
    f.start().await?;
    for (path, token) in [
        ("/v1/commander/context", TRANSPORT),
        ("/v1/commander/events", INTEREST),
        ("/internal/v1/commander-interest", READER),
        ("/internal/v1/commander-interest", TRANSPORT),
    ] {
        ensure!(
            f.client
                .get(format!("{}{path}", f.base))
                .bearer_auth(token)
                .send()
                .await?
                .status()
                == StatusCode::UNAUTHORIZED,
            "wrong HTTP audience reached private SQL backend"
        );
    }
    for token in [READER, INTEREST] {
        ensure!(
            f.client
                .post(format!("{}/v1/collector/events", f.base))
                .bearer_auth(token)
                .json(&batch(vec![]))
                .send()
                .await?
                .status()
                == StatusCode::UNAUTHORIZED
        );
    }
    let mut stream = Sse::connect(&f, "Location,MaterialCollected,ReceiveText").await?;
    ensure!(stream.next().await?["type"] == "ready");
    let one = record(
        1,
        json!({"event":"Location","SystemAddress":42,"StarSystem":"Synthetic Private","StarPos":[1,2,3]}),
    );
    let three = record(
        3,
        json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3}),
    );
    let first = f.post(&batch(vec![one.clone(), three])).await?;
    ensure!(
        first["accepted"].as_array().unwrap().len() == 2
            && first["received_through"] == 1
            && first["processed_through"] == 0,
        "durable extent incorrectly waited for or equaled derived checkpoint"
    );
    ensure!(f.wait_through(1).await?["transport_gap"] == true);
    let event = stream.event(1).await?;
    ensure!(event["replay"] == false && event["kind"] == "Location");
    let duplicate = f.post(&batch(vec![one])).await?;
    ensure!(
        duplicate["duplicates"].as_array().unwrap().len() == 1
            && duplicate["accepted"] == json!([])
    );
    let conflict = f
        .post(&batch(vec![record(
            1,
            json!({"event":"Location","StarPos":[9,9,9]}),
        )]))
        .await?;
    ensure!(conflict["rejected"][0]["reason"] == "sequence_conflict");
    let two = record(
        2,
        json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
    );
    let closed = f.post(&batch(vec![two])).await?;
    ensure!(closed["received_through"] == 3);
    ensure!(f.wait_through(3).await?["transport_gap"] == false);
    stream.event(2).await?;
    stream.event(3).await?;
    let inventory = f.get("/v1/commander/inventory", READER).await?;
    ensure!(inventory["materials"]["Raw"]["polonium"] == 5 && inventory["schema_version"] == 2);
    let raw_evidence = inventory["category_status"]["Raw"]["evidence"].clone();
    ensure!(
        raw_evidence["sequence"] == "3"
            && raw_evidence["observed_at"] == "2000-01-01T00:00:00Z"
            && inventory["category_status"]["Raw"]["confidence"] == "incomplete"
            && inventory["category_status"]["Raw"]["source_age_seconds"]
                .as_u64()
                .unwrap()
                > inventory["category_status"]["Raw"]["receipt_age_seconds"]
                    .as_u64()
                    .unwrap()
            && inventory["category_status"]["Raw"]["stale"].is_null()
    );
    f.post(&batch(vec![record(
        4,
        json!({"event":"ReceiveText","Message":PRIVATE}),
    )]))
    .await?;
    f.wait_through(4).await?;
    ensure!(
        stream.event(4).await?["payload"]["Message"] == PRIVATE,
        "authorized private raw SSE lost payload"
    );
    let minimal = f.get("/internal/v1/commander-interest", INTEREST).await?;
    let encoded = serde_json::to_string(&minimal)?;
    for forbidden in [PRIVATE, "materials", "raw_line", "file_id", "StarSystem"] {
        ensure!(
            !encoded.contains(forbidden),
            "minimum interest leaked a private field"
        );
    }
    ensure!(
        minimal["confirmed_position"]["x"].as_f64() == Some(1.0)
            && minimal["observed_at"] == "2000-01-01T00:00:00Z"
            && minimal["received_at_unix"]
                .as_u64()
                .is_some_and(|t| t > 946684800)
    );
    drop(stream);
    f.stop(true).await?;
    let mut writer = f.writer().await?;
    let archive = OnlineArchive::open(&mut writer, &f.raw, &f.authority).await?;
    archive
        .append(
            &mut writer,
            &[StoredRecord {
                record: record(5, json!({"event":"Touchdown","PlayerControlled":true})),
                received_at_unix: 100,
            }],
        )
        .await?;
    archive.close(&mut writer).await?;
    drop(writer);
    f.start().await?;
    let mut stream = Sse::connect(&f, "Touchdown,LaunchSRV").await?;
    let ready = stream.next().await?;
    ensure!(ready["type"] == "ready" && ready["latest_sequence"].as_u64().is_some_and(|s| s >= 5));
    f.wait_through(5).await?;
    f.post(&batch(vec![record(6, json!({"event":"LaunchSRV"}))]))
        .await?;
    f.wait_through(6).await?;
    ensure!(
        stream.event(6).await?["kind"] == "LaunchSRV",
        "startup reduction replayed old durable raw events"
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut f.admin)
        .await?;
    ensure!(count == 6, "retries/restart duplicated raw facts");
    ensure!(
        f.get("/v1/commander/inventory", READER).await?["category_status"]["Raw"]["evidence"]
            == raw_evidence,
        "SQL checkpoint/restart rewrote category observation or original receipt"
    );
    drop(stream);
    f.stop(true).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated SQL/API cancelled uploads/readers, finite pool isolation and writer outage recovery"]
async fn sql_http_cancelled_work_retains_capacity_and_separate_pools_recover() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(60), cancelled_contract()).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated SQL/API typed context/body timestamps and scoped unsigned identity without read mutation"]
async fn sql_private_reads_normalize_time_and_identity_without_rewriting_checkpoint() -> Result<()>
{
    let mut f = Fixture::new().await?;
    f.source_max_age_seconds = Some(60);
    f.start().await?;
    let received=f.post(&batch(vec![
        record(1,json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[-1,2,3],"timestamp":"invalid-source-time"})),
        record(2,json!({"event":"Scan","SystemAddress":u64::MAX,"BodyID":9007199254740993u64,"Landable":false,"timestamp":"invalid-source-time"})),
        record(3,json!({"event":"ApproachBody","SystemAddress":u64::MAX,"BodyID":9007199254740993u64,"timestamp":"invalid-source-time"})),
    ])).await?;
    ensure!(received["received_through"] == 3);
    f.wait_through(3).await?;
    let before: String =
        sqlx::query_scalar("SELECT state_sha256 FROM edda_commander.active_context")
            .fetch_one(&mut f.admin)
            .await?;
    let context = f.get("/v1/commander/context", READER).await?;
    ensure!(
        context["schema_version"] == 2
            && context["freshness_policy"]["max_age_seconds"] == 60
            && context["stale"].is_null()
            && context["confirmed_location"]["observed_at"].is_null()
            && context["confirmed_location"]["observation"]["source_time_status"] == "invalid"
            && context["confirmed_location"]["observation"]["receipt_age_status"] == "known"
    );
    let body = f.get("/v1/commander/body-context", READER).await?;
    ensure!(
        body["schema_version"] == 2
            && body["current_body"]["identity"]
                == json!({"version":1,"system_address":u64::MAX.to_string(),"body_id":"9007199254740993"})
            && body["current_body"]["evidence"]["observation"]["source_age_status"] == "unknown"
            && body["current_body"]["evidence"]["observation"]["receipt_age_status"] == "known"
            && body["current_body"]["dossier"]["scan"]["landable"] == false
    );
    f.stop(true).await?;
    f.start().await?;
    let after_body = f.get("/v1/commander/body-context", READER).await?;
    ensure!(after_body["current_body"]["identity"] == body["current_body"]["identity"]);
    for pointer in [
        "/system/evidence/observation",
        "/current_body/evidence/observation",
        "/current_body/dossier/scan/evidence/observation",
        "/last_scanned_body/evidence/observation",
    ] {
        let old = body
            .pointer(pointer)
            .context("missing original body evidence")?;
        let new = after_body
            .pointer(pointer)
            .context("missing restarted body evidence")?;
        ensure!(
            new["received_at_unix"] == old["received_at_unix"]
                && new["sequence"] == old["sequence"]
                && new["observed_at"] == old["observed_at"],
            "SQL restart changed original per-event body receipt"
        );
    }
    let after: String =
        sqlx::query_scalar("SELECT state_sha256 FROM edda_commander.active_context")
            .fetch_one(&mut f.admin)
            .await?;
    ensure!(
        before == after,
        "read projection or restart rewrote durable source evidence"
    );
    f.stop(true).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
async fn cancelled_contract() -> Result<()> {
    let mut f = Fixture::new().await?;
    f.start().await?;
    // Block the actual writer at its transaction fence. Complete HTTP bodies
    // then abandon both callers: capacity belongs to the queued durable jobs.
    let mut blocker = f.database.connect().await?;
    sqlx::query("BEGIN").execute(&mut blocker).await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781943::bigint)")
        .execute(&mut blocker)
        .await?;
    let one = batch(vec![record(
        1,
        json!({"event":"Location","StarPos":[1,2,3]}),
    )]);
    let two = batch(vec![record(2, json!({"event":"LaunchSRV"}))]);
    let abandoned_one = f
        .raw_request("/v1/collector/events", TRANSPORT, Some(&one))
        .await?;
    let abandoned_two = f
        .raw_request("/v1/collector/events", TRANSPORT, Some(&two))
        .await?;
    let writer_login = f.writer_login.clone();
    f.waiting(&writer_login, "advisory", 1, Duration::from_millis(300))
        .await?;
    drop((abandoned_one, abandoned_two));
    let third = f
        .client
        .post(format!("{}/v1/collector/events", f.base))
        .bearer_auth(TRANSPORT)
        .json(&batch(vec![]))
        .timeout(Duration::from_millis(200))
        .send()
        .await?;
    ensure!(
        third.status() == StatusCode::TOO_MANY_REQUESTS,
        "cancelled HTTP released persistence capacity prematurely"
    );
    ensure!(
        f.client
            .get(format!("{}/health/live", f.base))
            .timeout(Duration::from_millis(200))
            .send()
            .await?
            .status()
            .is_success()
    );
    sqlx::query("ROLLBACK").execute(&mut blocker).await?;
    f.wait_through(2).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut f.admin)
        .await?;
    ensure!(
        count == 2,
        "abandoned complete upload lost or duplicated a durable job"
    );

    // Delay only this fixture's actual private-reader LOGIN. No view columns,
    // ACLs or production SQL change; writer and interest sessions take zero delay.
    let definition: String = sqlx::query_scalar(
        "SELECT pg_catalog.pg_get_viewdef('edda_commander.active_context'::regclass,true)",
    )
    .fetch_one(&mut f.admin)
    .await?;
    sqlx::query(&format!("CREATE OR REPLACE VIEW edda_commander.active_context AS SELECT original.* FROM ({}) original CROSS JOIN LATERAL (SELECT pg_catalog.pg_sleep(CASE WHEN current_user='{}' THEN 4.0 ELSE 0.0 END)) delay",definition.trim_end_matches(';'),f.reader_login)).execute(&mut f.admin).await?;
    let abandoned_one = f.raw_request("/v1/commander/context", READER, None).await?;
    let abandoned_two = f.raw_request("/v1/commander/context", READER, None).await?;
    let reader_login = f.reader_login.clone();
    f.waiting(&reader_login, "PgSleep", 2, Duration::from_secs(2))
        .await?;
    drop((abandoned_one, abandoned_two));
    let start = Instant::now();
    let busy = || {
        f.client
            .get(format!("{}/v1/commander/context", f.base))
            .bearer_auth(READER)
            .timeout(Duration::from_millis(200))
            .send()
    };
    ensure!(
        busy().await?.status() == StatusCode::SERVICE_UNAVAILABLE,
        "cancelled private reads released their SQL slots"
    );
    let interest_start = Instant::now();
    ensure!(f.get("/internal/v1/commander-interest", INTEREST).await?["source_revision"] == 2);
    ensure!(
        interest_start.elapsed() < Duration::from_secs(1),
        "private reader saturation blocked separate minimum-interest pool"
    );
    // The response timeout is two seconds; the SQL tasks deliberately last
    // four. Their semaphore leases must survive both HTTP and timeout drops.
    tokio::time::sleep(Duration::from_millis(2200).saturating_sub(start.elapsed())).await;
    ensure!(
        busy().await?.status() == StatusCode::SERVICE_UNAVAILABLE,
        "reader timeout released still-running SQL capacity"
    );
    f.waiting(&reader_login, "PgSleep", 0, Duration::from_secs(3))
        .await?;
    sqlx::query(&format!(
        "CREATE OR REPLACE VIEW edda_commander.active_context AS {definition}"
    ))
    .execute(&mut f.admin)
    .await?;
    f.get("/v1/commander/context", READER).await?;

    // Only the owned writer LOGIN is unavailable. Existing reader/interest
    // sessions and liveness stay available, readiness fails, then reconnects.
    sqlx::query(&format!("ALTER ROLE {} NOLOGIN", f.writer_login))
        .execute(&mut f.admin)
        .await?;
    let killed:Vec<bool>=sqlx::query_scalar("SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity WHERE datname=$1 AND usename=$2")
        .bind(f.database.name()).bind(&f.writer_login).fetch_all(&mut f.admin).await?;
    ensure!(killed == vec![true]);
    f.wait_ready(false).await?;
    ensure!(
        f.client
            .get(format!("{}/health/live", f.base))
            .send()
            .await?
            .status()
            .is_success()
    );
    f.get("/v1/commander/context", READER).await?;
    f.get("/internal/v1/commander-interest", INTEREST).await?;
    sqlx::query(&format!("ALTER ROLE {} LOGIN", f.writer_login))
        .execute(&mut f.admin)
        .await?;
    f.wait_ready(true).await?;
    f.post(&batch(vec![record(3, json!({"event":"DockSRV"}))]))
        .await?;
    f.wait_through(3).await?;
    f.stop(true).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated SQL/API startup refuses a credential with the wrong SQL audience before touching raw authority"]
async fn sql_http_startup_refuses_swapped_sql_audiences_without_raw_mutation() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut f = Fixture::new().await?;
        let before = fs::read(f.raw.join(".commander-authority"))?;
        let mut config: Value = serde_json::from_slice(&fs::read(&f.config)?)?;
        config["reader"]["username"] = json!(f.interest_login);
        config["interest"]["username"] = json!(f.reader_login);
        let path = f.root.join("wrong-audience.json");
        write(&path, &serde_json::to_vec(&config)?)?;
        let mut child = LoggedChild::spawn(f.command(&path), f.root.join("refused.log"))?;
        let status = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(status) = child.child.try_wait()? {
                    return Ok::<_, anyhow::Error>(status);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        ensure!(
            !status.success() && !child.log()?.contains("listening on"),
            "wrong SQL audience reached HTTP readiness"
        );
        ensure!(
            fs::read(f.raw.join(".commander-authority"))? == before,
            "refused startup rewrote immutable authority"
        );
        ensure!(
            fs::read_dir(f.raw.join("records"))?.count() == 0
                && fs::read_dir(f.raw.join("batches"))?.count() == 0
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
            .fetch_one(&mut f.admin)
            .await?;
        ensure!(count == 0);
        f.cluster.assert_storage_bound()?;
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated SQL/API durable oversized live frame yields explicit lag and latest state instead of blocking receipts"]
async fn sql_http_oversized_private_frame_reports_lag_without_losing_raw_receipt() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut f = Fixture::new().await?;
        f.start().await?;
        let mut stream = Sse::connect(&f, "ReceiveText,LaunchSRV").await?;
        ensure!(stream.next().await?["type"] == "ready");
        // Accepted raw input can be just below its 1MiB limit while the live
        // envelope exceeds the smaller frame budget. This deterministically
        // exercises the same bounded lag notice without kernel-buffer timing.
        let mut large = record(1, json!({"event":"ReceiveText","Message":PRIVATE}));
        let padding = edda_journal_protocol::MAX_RECORD_BYTES - 512 - large.raw_line.len();
        large = record(
            1,
            json!({"event":"ReceiveText","Message":format!("{PRIVATE}{}","x".repeat(padding))}),
        );
        ensure!(large.raw_line.len() == edda_journal_protocol::MAX_RECORD_BYTES - 512);
        let ack = f.post(&batch(vec![large.clone()])).await?;
        ensure!(ack["received_through"] == 1 && ack["accepted"].as_array().unwrap().len() == 1);
        f.wait_through(1).await?;
        let mut lagged = false;
        for _ in 0..16 {
            let message = stream.next().await?;
            ensure!(
                message["type"] != "event",
                "oversized event escaped the live frame bound"
            );
            if message["type"] == "lagged" {
                ensure!(message["dropped"].as_u64().is_some_and(|n| n >= 1));
                lagged = true;
                break;
            }
        }
        ensure!(
            lagged,
            "durable oversized event disappeared without explicit live lag"
        );
        let duplicate = f.post(&batch(vec![large])).await?;
        ensure!(
            duplicate["duplicates"].as_array().unwrap().len() == 1,
            "lag was incorrectly treated as missing durable input"
        );
        f.post(&batch(vec![record(2, json!({"event":"LaunchSRV"}))]))
            .await?;
        f.wait_through(2).await?;
        ensure!(
            stream.event(2).await?["kind"] == "LaunchSRV",
            "lagged live subscriber failed to resume"
        );
        drop(stream);
        f.stop(true).await?;
        f.cluster.assert_storage_bound()?;
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(())
}
