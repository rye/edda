#![allow(dead_code)]
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};
pub struct Client {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    id: u64,
}
impl Client {
    pub async fn start(
        token: &std::path::Path,
        database: &str,
        user: &str,
        extra: &[&str],
    ) -> Result<Self> {
        Self::start_at(token, "http://127.0.0.1:9", Some((database, user)), extra).await
    }
    pub async fn start_at(
        token: &std::path::Path,
        server: &str,
        catalog: Option<(&str, &str)>,
        extra: &[&str],
    ) -> Result<Self> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_edda-mcp-server"));
        command
            .args(["--server", server, "--allow-insecure-http", "--token-file"])
            .arg(token);
        if let Some((database, user)) = catalog {
            command.args(["--catalog-database", database, "--catalog-user", user]);
        }
        let mut child = command
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        let input = child.stdin.take().context("MCP stdin missing")?;
        let output = BufReader::new(child.stdout.take().context("MCP stdout missing")?).lines();
        let mut client = Self {
            child,
            input,
            output,
            id: 0,
        };
        client.request("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"edda-rust-public-proof","version":"1"}})).await?;
        client
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        Ok(client)
    }
    pub async fn send(&mut self, value: Value) -> Result<()> {
        let mut raw = serde_json::to_vec(&value)?;
        raw.push(b'\n');
        self.input.write_all(&raw).await?;
        self.input.flush().await?;
        Ok(())
    }
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let line = self
                    .output
                    .next_line()
                    .await?
                    .context("MCP closed before response")?;
                let value: Value = serde_json::from_str(&line)?;
                if value["id"] == id {
                    ensure!(
                        value.get("error").is_none(),
                        "MCP protocol error: {}",
                        value["error"]
                    );
                    return Ok(value["result"].clone());
                }
            }
        })
        .await
        .context("MCP deadline exceeded")?
    }
    pub async fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let response = self
            .request("tools/call", json!({"name":name,"arguments":arguments}))
            .await?;
        ensure!(response["isError"] != true, "MCP tool failed: {response}");
        Ok(serde_json::from_str(
            response["content"][0]["text"]
                .as_str()
                .context("MCP text missing")?,
        )?)
    }
    pub async fn close(mut self) -> Result<()> {
        self.input.shutdown().await?;
        drop(self.input);
        if tokio::time::timeout(Duration::from_secs(3), self.child.wait())
            .await
            .is_err()
        {
            self.child.kill().await?;
        }
        Ok(())
    }
}

pub struct TemporaryToken(pub PathBuf);
impl TemporaryToken {
    pub fn new(value: &str) -> Result<Self> {
        use std::io::Write;
        let token =
            Self(std::env::temp_dir().join(format!("edda-mcp-{}.token", uuid::Uuid::new_v4())));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&token.0)?.write_all(value.as_bytes())?;
        Ok(token)
    }
}
impl Drop for TemporaryToken {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
