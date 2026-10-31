//! Bounded maintenance client for the actual pinned rmcp stdio server.
//! Deliberately uses wire JSON-RPC so stdout contamination also fails the proof.
#![allow(dead_code)]
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub const MAX_LINE_BYTES: usize = 1024 * 1024;
pub const TOOLS: [&str; 12] = [
    "get_construction_depot",
    "list_market_snapshots",
    "get_game_file",
    "get_commander_context",
    "get_material_inventory",
    "get_body_context",
    "get_exploration_opportunities",
    "wait_for_events",
    "search_bodies",
    "get_system",
    "get_body",
    "get_cache_coverage",
];
pub const LIVE_TYPES: [&str; 6] = [
    "Disembark",
    "Embark",
    "Scan",
    "FSSBodySignals",
    "Docked",
    "Touchdown",
];

pub fn validate_config(
    server: &str,
    reader_token_file: &Path,
    allow_insecure_http: bool,
    seconds: u64,
) -> Result<()> {
    ensure!(
        (1..=10).contains(&seconds),
        "live wait must be 1–10 seconds"
    );
    let url = reqwest::Url::parse(server).context("invalid server URL")?;
    ensure!(
        url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "server URL must have a host and no credentials, query or fragment"
    );
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && allow_insecure_http),
        "HTTPS required; development HTTP requires explicit --allow-insecure-http"
    );
    let mut token = String::new();
    File::open(reader_token_file)
        .context("unable to open private-reader credential file")?
        .take(4097)
        .read_to_string(&mut token)
        .context("unable to read bounded private-reader credential")?;
    ensure!(
        token.len() <= 4096
            && !token.trim().is_empty()
            && token.trim().bytes().all(|b| b.is_ascii_graphic()),
        "private-reader credential must contain 1–4096 bytes and no embedded whitespace/control characters"
    );
    Ok(())
}

pub async fn sibling_binary() -> Result<PathBuf> {
    // Offline metadata honors the repository's configured Cargo target path.
    // This never builds, downloads or chooses a caller-supplied executable.
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--offline",
                "--no-deps",
                "--format-version",
                "1",
            ])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("local Cargo metadata deadline exceeded")??;
    ensure!(
        output.status.success() && output.stdout.len() <= MAX_LINE_BYTES,
        "unable to read bounded local Cargo target metadata"
    );
    let metadata: Value =
        serde_json::from_slice(&output.stdout).context("invalid local Cargo target metadata")?;
    let path = PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .context("local Cargo target directory missing")?,
    )
    .join("debug")
    .join(format!("edda-mcp-server{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        path.is_file(),
        "build the MCP binary first: cargo build -p edda-mcp-server"
    );
    Ok(path)
}

async fn line<R: AsyncBufRead + Unpin>(input: &mut R) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        let part = input.fill_buf().await.context("MCP stdout read failed")?;
        ensure!(
            !part.is_empty(),
            "MCP closed before a complete JSON-RPC response"
        );
        let length = part
            .iter()
            .position(|b| *b == b'\n')
            .map_or(part.len(), |n| n + 1);
        ensure!(
            bytes.len() + length <= MAX_LINE_BYTES,
            "MCP JSON-RPC line exceeds limit"
        );
        bytes.extend_from_slice(&part[..length]);
        input.consume(length);
        if bytes.last() == Some(&b'\n') {
            return Ok(bytes);
        }
    }
}

pub struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}
impl Client {
    pub async fn start(
        binary: &Path,
        server: &str,
        reader_token_file: &Path,
        allow_insecure_http: bool,
    ) -> Result<Self> {
        let mut command = Command::new(binary);
        command
            .args(["--server", server, "--token-file"])
            .arg(reader_token_file);
        if allow_insecure_http {
            command.arg("--allow-insecure-http");
        }
        // No catalog/demand configuration, subscriptions, journal writes or
        // audio. Suppress child diagnostics rather than echo private errors.
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("unable to start MCP child")?;
        let input = child.stdin.take().context("MCP stdin missing")?;
        let output = BufReader::new(child.stdout.take().context("MCP stdout missing")?);
        let mut client = Self {
            child,
            input,
            output,
            id: 0,
        };
        let initialized=client.request("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"edda-rust-bridge-check","version":"1"}}),Duration::from_secs(5)).await?;
        ensure!(
            initialized["result"]["capabilities"].get("tools").is_some(),
            "MCP did not advertise tool capability"
        );
        client
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        Ok(client)
    }
    async fn send(&mut self, value: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&value)?;
        ensure!(
            bytes.len() <= 16384,
            "maintenance MCP request exceeds limit"
        );
        bytes.push(b'\n');
        self.input
            .write_all(&bytes)
            .await
            .context("MCP request write failed")?;
        self.input
            .flush()
            .await
            .context("MCP request flush failed")?;
        Ok(())
    }
    pub async fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Duration,
    ) -> Result<Value> {
        self.id += 1;
        let id = self.id;
        tokio::time::timeout(deadline, async {
            self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .await?;
            for _ in 0..32 {
                let bytes = line(&mut self.output).await?;
                let value: Value =
                    serde_json::from_slice(&bytes).context("MCP stdout is not JSON-RPC")?;
                ensure!(
                    value["jsonrpc"] == "2.0",
                    "MCP stdout omitted JSON-RPC version"
                );
                if value["id"] == id {
                    return Ok(value);
                }
                ensure!(
                    value.get("id").is_none() && value["method"].is_string(),
                    "unexpected MCP response identifier"
                );
            }
            anyhow::bail!("MCP notification limit exceeded")
        })
        .await
        .context("MCP response deadline exceeded")?
    }
    pub async fn result(
        &mut self,
        method: &str,
        params: Value,
        deadline: Duration,
    ) -> Result<Value> {
        let response = self.request(method, params, deadline).await?;
        ensure!(
            response.get("error").is_none() && response.get("result").is_some(),
            "MCP protocol request failed; details withheld"
        );
        Ok(response["result"].clone())
    }
    pub async fn call(
        &mut self,
        name: &str,
        arguments: Value,
        deadline: Duration,
    ) -> Result<Value> {
        let response = self
            .result(
                "tools/call",
                json!({"name":name,"arguments":arguments}),
                deadline,
            )
            .await?;
        ensure!(
            response["isError"] != true,
            "MCP tool failed; details withheld"
        );
        let text = response["content"][0]["text"]
            .as_str()
            .context("MCP result text missing")?;
        serde_json::from_str(text).context("MCP tool result is not JSON")
    }
    pub async fn close(mut self) -> Result<()> {
        self.input
            .shutdown()
            .await
            .context("MCP input shutdown failed")?;
        drop(self.input);
        match tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await {
            Ok(status) => ensure!(
                status.context("MCP child reap failed")?.success(),
                "MCP child exited unsuccessfully; details withheld"
            ),
            Err(_) => {
                self.child
                    .kill()
                    .await
                    .context("MCP child termination failed")?;
                self.child.wait().await.context("MCP child reap failed")?;
                anyhow::bail!("MCP child shutdown deadline exceeded");
            }
        }
        Ok(())
    }
}

pub fn validate_discovery(value: &Value) -> Result<()> {
    let tools = value["tools"].as_array().context("MCP tool list missing")?;
    let mut names = tools
        .iter()
        .map(|v| v["name"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    names.sort_unstable();
    let mut expected = TOOLS.to_vec();
    expected.sort_unstable();
    ensure!(
        names == expected,
        "MCP tool inventory differs from the twelve-tool contract"
    );
    for tool in tools {
        let search = tool["name"] == "search_bodies";
        ensure!(
            tool["inputSchema"]["type"] == "object",
            "MCP tool schema is not an object"
        );
        ensure!(
            tool["annotations"]["readOnlyHint"] == !search
                && tool["annotations"]["idempotentHint"] == !search
                && tool["annotations"]["destructiveHint"] == false,
            "MCP tool side-effect annotations differ from the current contract"
        );
    }
    Ok(())
}

fn text(value: &Value, max: usize) -> Value {
    value
        .as_str()
        .map(|value| {
            Value::String(
                value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(max)
                    .collect(),
            )
        })
        .unwrap_or(Value::Null)
}
fn timestamp(value: &Value) -> Value {
    match value.as_str() {
        Some(value)
            if value.len() <= 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b"TtZz-:+. ".contains(&b)) =>
        {
            json!(value)
        }
        _ => Value::Null,
    }
}
fn address(value: &Value) -> Value {
    value
        .as_str()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 20
                && v.bytes().all(|b| b.is_ascii_digit())
                && v.parse::<u64>().is_ok()
        })
        .map_or(Value::Null, |v| json!(v))
}
pub fn summary(context: &Value, wait: &Value) -> Result<Value> {
    let location = &context["confirmed_location"];
    let events = wait["events"]
        .as_array()
        .context("event wait omitted bounded event list")?;
    ensure!(
        events.len() <= 5,
        "event wait exceeded maintenance result limit"
    );
    let stop = wait["stop_reason"]
        .as_str()
        .filter(|v| ["deadline", "limit", "lagged", "disconnected"].contains(v))
        .context("event wait returned an unknown stop reason")?;
    let result = json!({"status":"passed","tools":TOOLS.len(),"context":{"system_name":text(&location["system_name"],128),"system_address":address(&location["system_address"]),"processed_through":context["processed_through"].as_u64(),"location_observed_at":timestamp(&location["observed_at"]),"transport_gap":context["transport_gap"].as_bool()},"wait":{"after_sequence":wait["after_sequence"].as_u64(),"events":events.iter().map(|event|json!({"kind":text(&event["kind"],64),"summary":text(&event["summary"],512),"sequence":event["sequence"].as_u64(),"observed_at":timestamp(&event["observed_at"])})).collect::<Vec<_>>(),"stop_reason":stop,"dropped":wait["dropped"].as_u64()}});
    ensure!(
        serde_json::to_vec(&result)?.len() <= 32768,
        "maintenance summary exceeds output limit"
    );
    Ok(result)
}

pub async fn read_once(
    binary: &Path,
    server: &str,
    token_file: &Path,
    allow_insecure_http: bool,
    seconds: u64,
) -> Result<Value> {
    validate_config(server, token_file, allow_insecure_http, seconds)?;
    let mut client = Client::start(binary, server, token_file, allow_insecure_http).await?;
    let result = async {
        let discovery = client
            .result("tools/list", json!({}), Duration::from_secs(5))
            .await?;
        validate_discovery(&discovery)?;
        let context = client
            .call("get_commander_context", json!({}), Duration::from_secs(10))
            .await?;
        let wait = client
            .call(
                "wait_for_events",
                json!({"types":LIVE_TYPES,"timeout_seconds":seconds,"max_events":5}),
                Duration::from_secs(seconds + 4),
            )
            .await?;
        summary(&context, &wait)
    }
    .await;
    let closed = client.close().await;
    let result = result?;
    closed?;
    Ok(result)
}
