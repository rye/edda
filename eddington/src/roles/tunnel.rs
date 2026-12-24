//! The private tunnel owned by a role. It runs `tunnel-client` in its own process
//! group with the MCP server as the stdio child. Only paths and the tunnel
//! identifier cross argv.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
	ffi::OsString,
	path::{Path, PathBuf},
	process::Stdio,
	time::Duration,
};
use tokio::{
	process::{Child, Command},
	sync::watch,
	time::Instant,
};

/// How long a tunnel may stay without an authorized stream and a successful
/// control-plane poll before the role stops.
const GRACE: Duration = Duration::from_secs(45);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
	tunnel_id: String,
	tunnel_client: PathBuf,
	runtime_key_file: PathBuf,
	reader_token_file: Option<PathBuf>,
}

pub(super) struct Tunnel {
	id: String,
	client: PathBuf,
	runtime: PathBuf,
	reader: PathBuf,
	server: String,
	root: PathBuf,
	/// The stdio server that tunnel-client launches, before any per-run argument.
	command: Vec<OsString>,
	/// Variables the stdio server needs from the role's environment.
	exports: Vec<(String, OsString)>,
}

fn valid_id(id: &str) -> bool {
	id.strip_prefix("tunnel_").is_some_and(|id| {
		id.len() == 32
			&& id
				.bytes()
				.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
	})
}

impl Config {
	pub(super) fn prepare(&self, path: &Path, api: &edd_ingest_api::Settings) -> Result<Tunnel> {
		ensure!(cfg!(unix), "tunnel supervision requires Unix");
		ensure!(valid_id(&self.tunnel_id), "invalid tunnel_id");
		let root = path
			.canonicalize()?
			.parent()
			.context("missing config directory")?
			.to_owned();
		let (address, reader) = api
			.local_event_feed()
			.context("tunnel needs the local reader API")?;
		let reader = self
			.reader_token_file
			.as_ref()
			.map_or_else(|| std::path::absolute(reader), |file| Ok(root.join(file)))?;
		let runtime = root.join(&self.runtime_key_file);
		let client = root.join(&self.tunnel_client);
		ensure!(client.is_file(), "missing tunnel_client executable");
		for (file, what) in [(&reader, "private reader"), (&runtime, "tunnel runtime")] {
			ensure!(
				file.metadata()
					.is_ok_and(|m| m.is_file() && (1..=4097).contains(&m.len())),
				"missing or invalid {what} credential file"
			);
		}
		ensure!(
			!runtime
				.with_file_name("rotate-required.sha256")
				.try_exists()?,
			"tunnel runtime key was revoked; configure a replacement before starting"
		);
		api.check_event_credentials(&reader, &runtime)?;
		let server = format!("http://{address}");
		let state = root
			.join(edd_config::state_root(&root))
			.join("cloud-events");
		let command: Vec<OsString> = vec![
			std::env::current_exe()
				.context("cannot locate this executable")?
				.into(),
			"--workspace".into(),
			root.clone().into(),
			"mcp".into(),
			"--".into(),
			// Follow this role's listener, not a configured remote reader.
			"--server".into(),
			server.clone().into(),
			"--allow-insecure-http".into(),
			"--token-file".into(),
			reader.clone().into(),
			"--event-state-dir".into(),
			state.into(),
		];
		// The catalog login may read ~/.pgpass or PG* settings.
		let exports = std::env::vars_os()
			.filter_map(|(key, value)| Some((key.into_string().ok()?, value)))
			.filter(|(key, _)| {
				key == "HOME"
					|| (key.starts_with("PG") && key.bytes().all(|b| b.is_ascii_uppercase()))
			})
			.collect();
		Ok(Tunnel {
			id: self.tunnel_id.clone(),
			client,
			runtime,
			reader,
			server,
			root,
			command,
			exports,
		})
	}
}

fn quote(value: &std::ffi::OsStr) -> Result<String> {
	let value = value
		.to_str()
		.context("tunnel paths and settings must be UTF-8")?;
	Ok(format!("'{}'", value.replace('\'', r"'\''")))
}

/// Signal a process group this role created for its own child.
#[cfg(unix)]
fn signal_group(pid: Option<u32>, signal: i32) {
	if let Some(pid) = pid.and_then(|pid| i32::try_from(pid).ok()) {
		// SAFETY: killpg only sends a signal. The group is the one this role
		// created for its child; it is never read from a shared pid file.
		unsafe {
			libc::killpg(pid, signal);
		}
	}
}

/// The tunnel-client child and its process group, killed if dropped early.
struct Group(Option<Child>);

impl Group {
	fn exited(&mut self) -> Result<Option<std::process::ExitStatus>> {
		Ok(match self.0.as_mut() {
			Some(child) => child.try_wait()?,
			None => None,
		})
	}

	async fn stop(mut self) {
		let Some(mut child) = self.0.take() else {
			return;
		};
		let pid = child.id();
		#[cfg(unix)]
		signal_group(pid, libc::SIGTERM);
		if tokio::time::timeout(Duration::from_secs(5), child.wait())
			.await
			.is_err()
		{
			#[cfg(unix)]
			signal_group(pid, libc::SIGKILL);
			let _ = child.wait().await;
		}
	}
}

impl Drop for Group {
	fn drop(&mut self) {
		#[cfg(unix)]
		signal_group(self.0.as_ref().and_then(Child::id), libc::SIGKILL);
	}
}

#[derive(Default)]
struct Upstream {
	ok: bool,
	succeeded: bool,
	rejected: bool,
}

async fn health(http: &reqwest::Client, file: &Path) -> Upstream {
	let Ok(text) = tokio::fs::read_to_string(file).await else {
		return Upstream::default();
	};
	// Never follow redirects, use a proxy or probe a non-loopback address.
	let Ok(mut url) = reqwest::Url::parse(text.trim()) else {
		return Upstream::default();
	};
	let loopback = url
		.host_str()
		.map(|host| host.trim_start_matches('[').trim_end_matches(']'))
		.and_then(|host| host.parse::<std::net::IpAddr>().ok())
		.is_some_and(|ip| ip.is_loopback());
	if url.scheme() != "http" || !loopback {
		return Upstream::default();
	}
	url.set_path("/health");
	url.set_query(Some("details=true"));
	let Ok(response) = http.get(url).send().await else {
		return Upstream::default();
	};
	if response.status() != reqwest::StatusCode::OK {
		return Upstream::default();
	}
	let Ok(body) = response.json::<serde_json::Value>().await else {
		return Upstream::default();
	};
	let plane = &body["components"]["control-plane"];
	let details = &plane["details"];
	Upstream {
		ok: plane["status"] == "ok",
		succeeded: details["last_success"]
			.as_str()
			.is_some_and(|value| !value.is_empty()),
		rejected: matches!(details["http_status"].as_u64(), Some(401 | 403)),
	}
}

impl Tunnel {
	/// Check that the API is ready and accepts the reader.
	async fn ready(&self, http: &reqwest::Client) -> Result<()> {
		let unreachable = || anyhow::anyhow!("cannot reach local ingest-api readiness checks");
		let response = http
			.get(format!("{}/health/ready", self.server))
			.send()
			.await
			.map_err(|_| unreachable())?;
		let ready = response.status() == reqwest::StatusCode::OK
			&& response
				.json::<serde_json::Value>()
				.await
				.is_ok_and(|body| body["status"] == "ready");
		ensure!(ready, "ingest-api is not ready; check the journal writer");
		let token = std::fs::read_to_string(&self.reader).context("cannot read private reader")?;
		let status = http
			.head(format!("{}/health/reader", self.server))
			.bearer_auth(token.trim())
			.send()
			.await
			.map_err(|_| unreachable())?
			.status();
		ensure!(
			status == reqwest::StatusCode::OK || status == reqwest::StatusCode::NO_CONTENT,
			"reader rejected; check the private reader credential"
		);
		eprintln!("ingest-api ready, reader verified");
		Ok(())
	}

	/// Write the stdio launcher. tunnel-client takes a comma-separated command
	/// field, so give it a fixed relative path instead of interpolated paths.
	fn wrapper(&self, dir: &Path) -> Result<()> {
		use std::fmt::Write;
		let mut script = format!(
			"#!/bin/sh\ncd {} || exit 1\n",
			quote(self.root.as_os_str())?
		);
		for (key, value) in &self.exports {
			writeln!(script, "export {key}={}", quote(value)?)?;
		}
		let mut command = self.command.clone();
		command.extend(["--event-status-file".into(), dir.join("stream").into()]);
		script.push_str("exec");
		for arg in &command {
			script.push(' ');
			script.push_str(&quote(arg)?);
		}
		script.push('\n');
		let file = dir.join("bridge");
		std::fs::write(&file, script)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))?;
		}
		Ok(())
	}

	pub(super) async fn run(self, mut stop: watch::Receiver<bool>) -> Result<()> {
		let http = reqwest::Client::builder()
			.no_proxy()
			.redirect(reqwest::redirect::Policy::none())
			.timeout(Duration::from_secs(3))
			.build()?;
		self.ready(&http).await?;
		let dir = tempfile::Builder::new()
			.prefix("eddington-tunnel-")
			.tempdir()?;
		self.wrapper(dir.path())?;
		let mut key = OsString::from("file:");
		key.push(&self.runtime);
		let mut command = Command::new(&self.client);
		// Only the role receives terminal interrupts; it stops this group itself.
		#[cfg(unix)]
		command.process_group(0);
		// No inherited control-plane credentials, proxy or profile overrides.
		command
			.env_clear()
			.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
			.env("HOME", dir.path())
			.env("LOG_HTTP_RAW_UNSAFE", "false")
			.env("TRACING_ENABLED", "false")
			.env("MCP_STDIO_SEND_INITIALIZED_NOTIFICATION", "true");
		command
			.arg("run")
			.arg("--control-plane.tunnel-id")
			.arg(&self.id)
			.arg("--control-plane.api-key")
			.arg(key)
			.arg("--mcp.command")
			.arg("command=./bridge")
			.arg("--health.listen-addr")
			.arg("127.0.0.1:0")
			.arg("--health.url-file")
			.arg(dir.path().join("health.url"))
			.current_dir(dir.path())
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::null());
		let child = command.spawn().context("cannot launch tunnel_client")?;
		let mut group = Group(Some(child));
		let result = tokio::select! {
			biased;
			// Drop the watch read guard before stopping the group.
			() = async { let _ = stop.wait_for(|value| *value).await; } => Ok(()),
			result = self.watch(&http, &mut group, dir.path()) => result,
		};
		group.stop().await;
		result
	}

	async fn watch(&self, http: &reqwest::Client, group: &mut Group, dir: &Path) -> Result<()> {
		let mut last = None;
		let mut deadline = Instant::now() + GRACE;
		loop {
			let upstream = health(http, &dir.join("health.url")).await;
			ensure!(
				!upstream.rejected,
				"tunnel upstream rejected runtime key (401/403); check expiry and tunnel permissions"
			);
			if let Some(status) = group.exited()? {
				bail!(
					"tunnel exited ({status}); check tunnel_client, tunnel_id and the MCP server"
				);
			}
			let connected = upstream.ok && upstream.succeeded;
			let stream = tokio::fs::read_to_string(dir.join("stream"))
				.await
				.unwrap_or_else(|_| "pending".into());
			ensure!(
				stream != "unauthorized",
				"event stream unauthorized; check private reader credential and audience"
			);
			let receiving = stream == "receiving";
			let active = receiving || stream == "waiting";
			let current = (active, receiving, connected);
			if last != Some(current) {
				eprintln!(
					"event stream {}, collector: {}, tunnel upstream {}, delivery unverified",
					if active { "authorized" } else { "unavailable" },
					if receiving {
						"recent events"
					} else {
						"no recent events"
					},
					if connected {
						"connected"
					} else {
						"unconfirmed"
					},
				);
				last = Some(current);
			}
			if active && connected {
				deadline = Instant::now() + GRACE;
			} else if Instant::now() > deadline {
				if active {
					bail!("tunnel upstream unavailable");
				}
				bail!("event stream unavailable; check the API and the MCP server");
			}
			tokio::time::sleep(Duration::from_millis(300)).await;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tunnel_ids_are_checked() {
		assert!(valid_id("tunnel_0123456789abcdef0123456789abcdef"));
		assert!(!valid_id("tunnel_0123456789ABCDEF0123456789ABCDEF"));
		assert!(!valid_id("tunnel_0123"));
		assert!(!valid_id("0123456789abcdef0123456789abcdef"));
	}

	#[test]
	fn quoting_survives_single_quotes() {
		assert_eq!(quote("a'b c".as_ref()).unwrap(), r"'a'\''b c'");
	}
}
