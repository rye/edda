//! Optional Mac role attachment. Only paths and the tunnel identifier cross argv.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
	path::{Path, PathBuf},
	process::Stdio,
};
use tokio::{process::Command, sync::watch};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
	tunnel_id: String,
	tunnel_client: PathBuf,
	runtime_key_file: PathBuf,
	reader_token_file: Option<PathBuf>,
}

pub(super) struct Bridge(Command);

impl Config {
	pub(super) fn prepare(&self, path: &Path, api: &edd_ingest_api::Settings) -> Result<Bridge> {
		ensure!(cfg!(unix), "cloud-events supervision requires Unix");
		ensure!(
			self.tunnel_id
				.strip_prefix("tunnel_")
				.is_some_and(|id| id.len() == 32
					&& id
						.bytes()
						.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))),
			"invalid cloud-events tunnel_id"
		);
		let root = path
			.canonicalize()?
			.parent()
			.context("missing config directory")?
			.to_owned();
		let (address, reader) = api.local_event_feed()?;
		let reader = self
			.reader_token_file
			.as_ref()
			.map_or_else(|| std::path::absolute(reader), |file| Ok(root.join(file)))?;
		let runtime = root.join(&self.runtime_key_file);
		let client = root.join(&self.tunnel_client);
		ensure!(
			client.is_file(),
			"missing cloud-events tunnel_client executable"
		);
		for (file, name) in [(&reader, "private reader"), (&runtime, "tunnel runtime")] {
			ensure!(
				file.metadata()
					.is_ok_and(|m| m.is_file() && (1..=4097).contains(&m.len())),
				"missing or invalid {name} credential file"
			);
		}
		ensure!(
			!runtime
				.with_file_name("rotate-required.sha256")
				.try_exists()?,
			"tunnel runtime key was revoked; configure a replacement before starting"
		);
		api.check_event_credentials(&reader, &runtime)?;
		let mut child = Command::new("python3");
		// Only the role receives terminal interrupts. Closing the control
		// pipe tells the supervisor to reap its own runtime and stdio child.
		#[cfg(unix)]
		child.process_group(0);
		child
			.env_clear()
			.env(
				"PATH",
				std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
			)
			.arg("-I")
			.arg("-c")
			.arg(include_str!("../../../scripts/supervise-cloud-events.py"))
			.arg(format!("http://{address}"))
			.arg(reader)
			.arg(client)
			.arg(runtime)
			.arg(&self.tunnel_id)
			.arg(root.join("scripts/edd-cloud-events.py"))
			.current_dir(root)
			.stdin(Stdio::piped())
			.stdout(Stdio::null())
			.kill_on_drop(true);
		Ok(Bridge(child))
	}
}

impl Bridge {
	pub(super) async fn run(mut self, mut stop: watch::Receiver<bool>) -> Result<()> {
		let mut child = self
			.0
			.spawn()
			.context("cannot launch cloud-events supervisor with python3")?;
		let pipe = child.stdin.take();
		tokio::select! {
			biased;
			// Drop the watch read guard before waiting for process exit.
			() = async { let _ = stop.wait_for(|value|*value).await; } => {
				drop(pipe);
				ensure!(child.wait().await?.success(),"cloud-events cleanup failed");
			}
			status=child.wait()=>anyhow::bail!("cloud-events supervisor stopped ({})", status?),
		}
		Ok(())
	}
}
