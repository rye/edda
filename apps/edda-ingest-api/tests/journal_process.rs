//! Explicit real-process acceptance with synthetic journals and no speech.
//! Build sibling binaries first: cargo build -p edda-collector -p edda-events-client.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime},
};

const TOKEN: &str = "synthetic-journal-process-authentication-token";
const READER_TOKEN: &str = "synthetic-journal-process-private-reader-token";
const PRIVATE_CHAT: &str = "PRIVATE_TEST_CHAT_SHOULD_NOT_APPEAR";

struct Temporary(PathBuf);
impl Temporary {
    fn new() -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let path =
            std::env::temp_dir().join(format!("edda-journal-process-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct LoggedChild {
    child: Child,
    log: PathBuf,
}
impl LoggedChild {
    fn spawn(mut command: Command, log: PathBuf) -> Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(&log)?;
        let child = command
            .stdin(Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()?;
        Ok(Self { child, log })
    }
    fn log(&self) -> Result<String> {
        ensure!(
            fs::metadata(&self.log)?.len() <= 4 * 1024 * 1024,
            "synthetic child diagnostics exceeded bound"
        );
        let value = fs::read_to_string(&self.log)?;
        ensure!(
            !value.contains(TOKEN) && !value.contains(READER_TOKEN),
            "child logged its authentication credential"
        );
        Ok(value)
    }
    async fn stop(&mut self, graceful: bool) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        if graceful {
            let pid = i32::try_from(self.child.id())?;
            ensure!(
                unsafe { libc::kill(pid, libc::SIGINT) } == 0,
                "failed to signal test-owned child"
            );
        } else {
            self.child.kill()?;
        }
        let status = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(status) = self.child.try_wait()? {
                    return Ok::<_, anyhow::Error>(status);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .context("test-owned process failed to stop")??;
        ensure!(
            !graceful || status.success(),
            "server failed graceful shutdown with an active SSE client"
        );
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

struct Binaries {
    collector: PathBuf,
    events: PathBuf,
}
impl Binaries {
    async fn locate() -> Result<Self> {
        // Cargo's configured shared target directory is not necessarily ./target.
        // This reads metadata only and never recursively builds or downloads.
        let mut command = tokio::process::Command::new(env!("CARGO"));
        command
            .args([
                "metadata",
                "--no-deps",
                "--offline",
                "--format-version",
                "1",
            ])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(10), command.output()).await??;
        ensure!(
            output.status.success(),
            "unable to read local Cargo target metadata"
        );
        let metadata: Value = serde_json::from_slice(&output.stdout)?;
        let directory = PathBuf::from(
            metadata["target_directory"]
                .as_str()
                .context("Cargo target directory missing")?,
        )
        .join("debug");
        let result = Self {
            collector: directory.join("edda-collector"),
            events: directory.join("edda-events-client"),
        };
        ensure!(
            result.collector.is_file() && result.events.is_file(),
            "build sibling binaries first: cargo build -p edda-collector -p edda-events-client"
        );
        Ok(result)
    }
}

struct Harness {
    // Children drop before temporary state, including after an assertion fails.
    server: Option<LoggedChild>,
    events: Option<LoggedChild>,
    temp: Temporary,
    binary: Binaries,
    http: reqwest::Client,
    bind: SocketAddr,
    base: String,
    generation: u32,
}
impl Harness {
    async fn new() -> Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let temp = Temporary::new()?;
        let journals = temp.0.join("journals");
        fs::create_dir(&journals)?;
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/journal/Journal.2026-10-24T230000.01.log"),
            journals.join("Journal.2026-10-24T230000.01.log"),
        )?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temp.0.join("auth.token"))?
            .write_all(TOKEN.as_bytes())?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temp.0.join("reader.token"))?
            .write_all(READER_TOKEN.as_bytes())?;
        Ok(Self {
            server: None,
            events: None,
            temp,
            binary: Binaries::locate().await?,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            bind: "127.0.0.1:0".parse()?,
            base: String::new(),
            generation: 0,
        })
    }
    fn journal(&self) -> PathBuf {
        self.temp
            .0
            .join("journals/Journal.2026-10-24T230000.01.log")
    }
    fn data(&self) -> PathBuf {
        self.temp.0.join("server")
    }
    async fn start(&mut self) -> Result<()> {
        ensure!(self.server.is_none(), "test server already running");
        self.generation += 1;
        let mut command = Command::new(env!("CARGO_BIN_EXE_edda-ingest-api"));
        command
            .args(["--bind", &self.bind.to_string(), "--data-dir"])
            .arg(self.data())
            .arg("--token-file")
            .arg(self.temp.0.join("auth.token"))
            .arg("--reader-token-file")
            .arg(self.temp.0.join("reader.token"))
            .args(["--collector-id", "integration"]);
        self.server = Some(LoggedChild::spawn(
            command,
            self.temp.0.join(format!("server-{}.log", self.generation)),
        )?);
        let address = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let process = self.server.as_mut().unwrap();
                ensure!(
                    process.child.try_wait()?.is_none(),
                    "synthetic server exited during startup"
                );
                let log = process.log()?;
                // A diagnostic file can be observed between stderr writes.
                // Only parse complete lines, never a partial IP/port prefix.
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
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        self.bind = address;
        self.base = format!("http://{address}");
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Ok(response) = self
                    .http
                    .get(format!("{}/health/ready", self.base))
                    .send()
                    .await
                    && response.status().is_success()
                {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        Ok(())
    }
    async fn stop(&mut self, graceful: bool) -> Result<()> {
        if let Some(mut server) = self.server.take() {
            server.stop(graceful).await?;
        }
        Ok(())
    }
    async fn request(&self, path: &str, body: Option<Value>) -> Result<Value> {
        let token = if body.is_some() { TOKEN } else { READER_TOKEN };
        let request = if let Some(body) = body {
            self.http.post(format!("{}{path}", self.base)).json(&body)
        } else {
            self.http.get(format!("{}{path}", self.base))
        };
        Ok(request
            .bearer_auth(token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
    async fn assert_unauthenticated(&self, path: &str) -> Result<()> {
        ensure!(
            self.http
                .get(format!("{}{path}", self.base))
                .send()
                .await?
                .status()
                == reqwest::StatusCode::UNAUTHORIZED,
            "private endpoint accepted unauthenticated request"
        );
        Ok(())
    }
    async fn collect(&self, success: bool) -> Result<String> {
        let mut command = tokio::process::Command::new(&self.binary.collector);
        command
            .args([
                "--server",
                &self.base,
                "--collector-id",
                "integration",
                "--journal-dir",
            ])
            .arg(self.temp.0.join("journals"))
            .arg("--state-dir")
            .arg(self.temp.0.join("collector"))
            .arg("--token-file")
            .arg(self.temp.0.join("auth.token"))
            .args(["--once", "--allow-insecure-http"])
            .kill_on_drop(true);
        let result = tokio::time::timeout(Duration::from_secs(30), command.output()).await??;
        let stderr = String::from_utf8(result.stderr)?;
        ensure!(!stderr.contains(TOKEN), "collector logged its credential");
        ensure!(
            result.status.success() == success,
            "collector result did not match expected success={success}: {stderr}"
        );
        Ok(stderr)
    }
    fn archive_files(&self) -> Result<Vec<PathBuf>> {
        let mut paths = vec![];
        for directory in ["records", "batches"] {
            for entry in fs::read_dir(self.data().join(directory))? {
                let path = entry?.path();
                if path.extension().is_some_and(|v| v == "json") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        Ok(paths)
    }
    fn archive_times(&self) -> Result<BTreeMap<PathBuf, SystemTime>> {
        self.archive_files()?
            .into_iter()
            .map(|p| Ok((p.clone(), fs::metadata(p)?.modified()?)))
            .collect()
    }
    fn records(&self) -> Result<Vec<Value>> {
        let mut records = vec![];
        for path in self.archive_files()? {
            let value: Value = serde_json::from_slice(&fs::read(&path)?)?;
            if path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|v| v == "records")
            {
                records.push(value);
            } else {
                records.extend(
                    value["records"]
                        .as_array()
                        .context("archive records missing")?
                        .iter()
                        .cloned(),
                );
            }
        }
        records.sort_by_key(|v| v["record"]["sequence"].as_u64());
        Ok(records)
    }
    fn append(&self, bytes: &[u8]) -> Result<()> {
        OpenOptions::new()
            .append(true)
            .open(self.journal())?
            .write_all(bytes)?;
        Ok(())
    }
    fn append_event(&self, mut value: Value) -> Result<()> {
        value
            .as_object_mut()
            .context("event must be an object")?
            .entry("timestamp")
            .or_insert_with(|| {
                json!(chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).to_rfc3339())
            });
        let mut bytes = serde_json::to_vec(&value)?;
        bytes.push(b'\n');
        self.append(&bytes)
    }
    fn start_events(&mut self) -> Result<()> {
        let mut command = Command::new(&self.binary.events);
        command
            .args(["--server", &self.base, "--token-file"])
            .arg(self.temp.0.join("reader.token"))
            .arg("--state-dir")
            .arg(self.temp.0.join("events-client"))
            .arg("--allow-insecure-http"); // Deliberately no --speak.
        self.events = Some(LoggedChild::spawn(
            command,
            self.temp.0.join("events-client.log"),
        )?);
        Ok(())
    }
    async fn wait_events(&mut self, text: &str, count: usize) -> Result<String> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let events = self.events.as_mut().context("event process missing")?;
                let log = events.log()?;
                ensure!(
                    events.child.try_wait()?.is_none(),
                    "synthetic event client exited"
                );
                if log.matches(text).count() >= count {
                    return Ok::<_, anyhow::Error>(log);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .with_context(|| format!("event client did not report {text}"))?
    }
}

#[tokio::test]
#[ignore = "explicit real collector/server/event-client process proof; build sibling binaries first"]
async fn journal_raw_fidelity_offline_spool_restart_and_live_event_privacy() -> Result<()> {
    let mut test = Harness::new().await?;
    test.start().await?;
    test.assert_unauthenticated("/v1/commander/context").await?;
    test.collect(true).await?;
    let context = test.request("/v1/commander/context", None).await?;
    ensure!(context["confirmed_location"]["system_name"] == "Edda Synthetic Origin");
    ensure!(context["confirmed_location"]["system_address"] == "18446744073709551615");
    ensure!(context["confirmed_location"]["star_pos_ly"] == json!([10.0, -20.0, 30.0]));
    ensure!(context["unknown_events"] == 1);
    ensure!(
        test.request("/v1/commander/inventory", None).await?["materials"]["Raw"]["polonium"] == 15
    );
    ensure!(test.records()?.len() == 6);
    let initial = test.archive_times()?;
    ensure!(
        !test.collect(true).await?.contains("captured "),
        "ordinary collector restart recaptured source bytes"
    );
    ensure!(
        initial == test.archive_times()?,
        "ordinary restart rewrote raw archives"
    );
    let stored = test.records()?[3]["record"].clone();
    let enrollment: Value =
        serde_json::from_slice(&fs::read(test.data().join("enrollment.json"))?)?;
    let receipt = test.request("/v1/collector/events", Some(json!({"schema_version":1,"collector_id":"integration","stream_id":enrollment["stream_id"],"batch_id":"duplicate-check","records":[stored]}))).await?;
    ensure!(receipt["duplicates"] == json!([stored["event_id"]]));
    ensure!(
        test.request("/v1/commander/inventory", None).await?["materials"]["Raw"]["polonium"] == 15
    );
    test.stop(false).await?;
    // Upgrade from the original per-record representation, in this store only.
    for archive in test.archive_files()? {
        if archive
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|v| v == "batches")
        {
            let value: Value = serde_json::from_slice(&fs::read(&archive)?)?;
            for item in value["records"].as_array().unwrap() {
                let seq = item["record"]["sequence"].as_u64().unwrap();
                fs::write(
                    test.data().join("records").join(format!("{seq:020}.json")),
                    serde_json::to_vec(item)?,
                )?;
            }
            fs::remove_file(archive)?;
        }
    }
    test.start().await?;
    ensure!(
        test.request("/v1/commander/context", None).await?["confirmed_location"]["star_pos_ly"]
            == json!([10.0, -20.0, 30.0])
    );
    ensure!(
        test.request("/v1/commander/inventory", None).await?["materials"]["Raw"]["polonium"] == 15
    );
    test.append(br#"{"event":"FSDJump","StarSystem":"Edda Synthetic Arrival","SystemAddress":42,"StarPos":[11,-21,31]}"#)?;
    test.collect(true).await?;
    ensure!(test.records()?.len() == 6, "partial line was uploaded");
    test.append(b"\n")?;
    test.collect(true).await?;
    ensure!(test.records()?.len() == 7);
    ensure!(
        test.request("/v1/commander/context", None).await?["confirmed_location"]["star_pos_ly"]
            == json!([11.0, -21.0, 31.0])
    );
    test.stop(false).await?;
    test.append(b"{\"event\":\"MaterialCollected\",\"Category\":\"Raw\",\"Name\":\"polonium\",\"Count\":2}\n")?;
    test.collect(false).await?;
    let complete_length = fs::metadata(test.journal())?.len();
    let mut oversized = vec![b'x'; 1024 * 1024 + 1];
    oversized.push(b'\n');
    test.append(&oversized)?;
    test.start().await?;
    ensure!(
        test.collect(false)
            .await?
            .contains("delivery durable through sequence 8"),
        "pending spool did not deliver before later invalid source input"
    );
    OpenOptions::new()
        .write(true)
        .open(test.journal())?
        .set_len(complete_length)?;
    test.collect(true).await?;
    ensure!(test.records()?.len() == 8);
    ensure!(
        test.request("/v1/commander/inventory", None).await?["materials"]["Raw"]["polonium"] == 17
    );
    test.start_events()?;
    ensure!(
        test.wait_events("event stream connected;", 1)
            .await?
            .contains("speech=false")
    );
    for event in [
        json!({"event":"Bounty","TotalReward":1234}),
        json!({"event":"CommitCrime","Bounty":200,"Fine":100}),
        json!({"event":"Touchdown","PlayerControlled":true}),
        json!({"event":"Docked","StationName":"Synthetic Port"}),
        json!({"event":"ReceiveText","Message":PRIVATE_CHAT}),
        json!({"event":"FSDJump","SystemAddress":99,"StarSystem":"Synthetic Biology","StarPos":[12,-22,32],"Population":0}),
        json!({"event":"Scan","SystemAddress":99,"BodyID":7,"BodyName":"Synthetic Biology 7","Landable":true,"WasMapped":false,"WasFootfalled":false}),
        json!({"event":"FSSBodySignals","SystemAddress":99,"BodyID":7,"Signals":[{"Type":"$PlanetaryMiningLocation_Name;","Count":17}]}),
    ] {
        test.append_event(event)?;
    }
    test.collect(true).await?;
    ensure!(test.request("/v1/commander/opportunities", None).await?["opportunities"] == json!([]));
    for text in [
        "Bounty voucher awarded: 1234 credits.",
        "Bounty incurred: 200 credits.",
        "surface landing recorded",
        "Synthetic Port",
        "Planetary mining locations: 17.",
    ] {
        ensure!(
            !test.wait_events(text, 1).await?.contains(PRIVATE_CHAT),
            "private chat leaked into client output"
        );
    }
    test.append_event(json!({"event":"FSSBodySignals","SystemAddress":99,"BodyID":7,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]}))?;
    test.collect(true).await?;
    let opportunities = test.request("/v1/commander/opportunities", None).await?;
    ensure!(opportunities["system_address"] == "99" && opportunities["speech_enabled"] == false);
    ensure!(opportunities["opportunities"].as_array().unwrap().len() == 1);
    let opportunity = &opportunities["opportunities"][0];
    ensure!(
        opportunity["biological_signals"] == 3
            && opportunity["footfall_status"] == "reported_absent"
    );
    test.append_event(json!({"event":"Scan","SystemAddress":99,"BodyID":7,"BodyName":"Synthetic Biology 7","Landable":true,"WasMapped":false,"WasFootfalled":false}))?;
    test.collect(true).await?;
    let repeated = test.request("/v1/commander/opportunities", None).await?;
    ensure!(repeated["opportunities"][0]["evidence_key"] == opportunity["evidence_key"]);
    ensure!(
        repeated["opportunities"][0]["evidence_change_sequence"]
            == opportunity["evidence_change_sequence"]
    );
    test.stop(true).await?;
    test.start().await?;
    ensure!(
        test.request("/v1/commander/opportunities", None).await?["opportunities"][0]["evidence_key"]
            == opportunity["evidence_key"]
    );
    test.wait_events("event stream connected;", 2).await?;
    test.append_event(json!({"event":"Bounty","TotalReward":5678}))?;
    test.collect(true).await?;
    let log = test
        .wait_events("Bounty voucher awarded: 5678 credits.", 1)
        .await?;
    ensure!(
        log.matches("Bounty voucher awarded: 1234 credits.").count() == 1,
        "reconnect repeated historical bounty"
    );
    test.append_event(json!({"event":"SAAScanComplete","SystemAddress":99,"BodyID":7}))?;
    test.collect(true).await?;
    ensure!(test.request("/v1/commander/opportunities", None).await?["opportunities"] == json!([]));
    test.assert_unauthenticated("/v1/commander/opportunities")
        .await?;
    let preserved = test
        .records()?
        .into_iter()
        .map(|v| v["record"]["raw_line"].as_str().unwrap().to_owned())
        .collect::<String>();
    ensure!(
        preserved.as_bytes() == fs::read(test.journal())?,
        "raw source bytes changed during capture/replay"
    );
    ensure!(!test.events.as_ref().unwrap().log()?.contains(PRIVATE_CHAT));
    test.events.as_mut().unwrap().stop(false).await?;
    test.stop(true).await?;
    Ok(())
}
