use anyhow::{Result, ensure};
use edd_eddn::{CaptureStatus, Config, Listener, retry::Outage, spool::Queue};
use edd_galaxy::storage_limit::{CONFIG_FILE, StorageLimit};
use std::{path::Path, time::Duration};
use tokio::sync::watch;

const FIRST_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(300);

pub(crate) struct Capture {
	config: Config,
	listener: Listener,
}

impl Capture {
	pub(crate) fn new(config: Config) -> Result<Self> {
		Ok(Self {
			listener: Listener::new(config.clone())?,
			config,
		})
	}

	pub(crate) fn root(&self) -> &Path {
		&self.config.spool_root
	}

	pub(crate) fn status(&self) -> CaptureStatus {
		self.listener.status()
	}

	async fn supervise(self, mut shutdown: watch::Receiver<u64>) -> Result<()> {
		let status = self.status();
		let mut listener = self.listener;
		let mut delay = FIRST_RETRY;
		while *shutdown.borrow() == 0 {
			let started = tokio::time::Instant::now();
			let result = run_attempt(listener, self.config.clone(), shutdown.clone()).await;
			if *shutdown.borrow() != 0 {
				return result;
			}
			let error = result
				.err()
				.unwrap_or_else(|| anyhow::anyhow!("embedded capture exited without shutdown"));
			if started.elapsed() >= MAX_RETRY {
				delay = FIRST_RETRY;
			}
			eprintln!(
				"warning: EDDN capture failed; trying again in {} seconds: {error:#}",
				delay.as_secs()
			);
			status.retry_scheduled(error.root_cause().to_string(), chrono::Utc::now() + delay);
			tokio::select! {
				biased;
				_ = shutdown.wait_for(|count| *count != 0) => break,
				() = tokio::time::sleep(delay) => {}
			}
			delay = (delay * 2).min(MAX_RETRY);
			listener = Listener::new(self.config.clone())?.with_status(status.clone());
			status.retry_started();
		}
		status.retry_cancelled();
		Ok(())
	}
}

async fn run_attempt(
	listener: Listener,
	config: Config,
	mut shutdown: watch::Receiver<u64>,
) -> Result<()> {
	// Budget inputs that cannot be read for the moment are read again. A limit
	// that was read and refuses capture ends it.
	const READING: &str = "reading the capture budget";
	let mut outage = Outage::new("EDDN capture budget", config.storage_patience());
	let limits = config.limits();
	let spool_root = config.spool_root;
	let budget_root = spool_root.clone();
	let mut seen = 0;
	let listener = listener.with_admission(move |admit| async move {
		let has_disk_floor = outage
			.retry(READING, std::future::pending::<()>(), async || {
				check_capture_budget(&budget_root)
			})
			.await?;
		admit.grant().await?;
		loop {
			tokio::time::sleep(Duration::from_secs(30)).await;
			let checked = outage
				.retry(READING, std::future::pending::<()>(), async || {
					check_capture_budget(&budget_root)
				})
				.await?;
			ensure!(checked == has_disk_floor, "capture budget mode changed");
		}
	});
	listener
		.controller()
		.until_shutdown(
			listener.run(move |lock| {
				ensure!(
					spool_root.join("queue.sqlite").try_exists()?,
					"initialize the EDDN spool with eddington galaxy init"
				);
				Queue::open_locked(lock, limits)
			}),
			async move || {
				shutdown
					.wait_for(|count| *count > seen)
					.await
					.map_err(std::io::Error::other)?;
				seen += 1;
				Ok(())
			},
		)
		.await
}

/// Unauthenticated capture health. Error text can name local paths, so only
/// the reader-authorized dashboard status includes `last_error`.
pub(crate) fn health(status: Option<CaptureStatus>) -> axum::Router {
	use axum::{Json, http::header, routing::get};
	axum::Router::new().route(
		"/health",
		get(move || {
			let capture = status.as_ref().map(|status| {
				let mut snapshot = serde_json::json!(status.snapshot());
				if let Some(fields) = snapshot.as_object_mut() {
					fields.remove("last_error");
				}
				snapshot
			});
			async move {
				(
					[(header::CACHE_CONTROL, "no-store")],
					Json(serde_json::json!({
						"status": "ok",
						"eddn_capture": capture,
					})),
				)
			}
		}),
	)
}

fn check_capture_budget(root: &Path) -> Result<bool> {
	if exists(&root.join("allocation-ledger.json"))? {
		anyhow::bail!(
			"an EDDN spool with a combined storage ledger requires eddington galaxy listen"
		);
	}
	if exists(&root.join(CONFIG_FILE))? {
		let limit = StorageLimit::load(root)?;
		ensure!(
			limit.disk_floor.is_some(),
			"an EDDN spool with a combined storage ceiling requires eddington galaxy listen"
		);
		limit.check_floor(root)?;
		return Ok(true);
	}
	Ok(false)
}

fn exists(path: &Path) -> Result<bool> {
	match std::fs::symlink_metadata(path) {
		Ok(_) => Ok(true),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
		Err(error) => Err(error.into()),
	}
}

pub(crate) async fn serve_with_capture(
	capture: Option<Capture>,
	shutdown: watch::Sender<u64>,
	serve: impl Future<Output = Result<()>>,
) -> Result<()> {
	let task = capture.map(|capture| {
		let stop = shutdown.subscribe();
		tokio::spawn(async move {
			if let Err(error) = capture.supervise(stop).await {
				eprintln!("error: EDDN capture ended, and is not started again: {error:#}");
			}
		})
	});
	let result = serve.await;
	shutdown.send_if_modified(|count| {
		if *count != 0 {
			return false;
		}
		*count = 1;
		true
	});
	if let Some(task) = task {
		task.await?;
	}
	result
}

#[cfg(test)]
mod tests {
	use super::*;
	use flate2::{Compression, write::ZlibEncoder};
	use std::io::Write;
	use zeromq::{PubSocket, Socket, SocketSend};

	fn frame(json: &[u8]) -> Result<Vec<u8>> {
		let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
		encoder.write_all(json)?;
		Ok(encoder.finish()?)
	}

	#[tokio::test]
	async fn queue_quota_failure_is_visible_and_capture_restarts() -> Result<()> {
		let dir = tempfile::tempdir()?;
		edd_eddn::spool::initialize(dir.path())?;
		let mut publisher = PubSocket::new();
		let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
		let capture = Capture::new(Config {
			spool_root: dir.path().into(),
			endpoint: endpoint.to_string(),
			queue_bytes: 256,
			reserve_bytes: 0,
			max_record_bytes: 1024,
			..Config::default()
		})?;
		let status = capture.status();
		let probe = health(Some(status.clone()));
		let (shutdown, stop) = watch::channel(0);
		let task = tokio::spawn(capture.supervise(stop));
		let oversized = frame(
			serde_json::to_vec(&serde_json::json!({"padding": "x".repeat(512)}))?.as_slice(),
		)?;
		tokio::time::timeout(Duration::from_secs(15), async {
			while !status.snapshot().failed {
				publisher.send(oversized.clone().into()).await?;
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
			Ok::<_, anyhow::Error>(())
		})
		.await??;
		let response = tower::ServiceExt::oneshot(
			probe,
			axum::http::Request::builder()
				.uri("/health")
				.body(axum::body::Body::empty())?,
		)
		.await?;
		assert_eq!(response.status(), 200);
		let body = axum::body::to_bytes(response.into_body(), 4096).await?;
		let failure = &serde_json::from_slice::<serde_json::Value>(&body)?["eddn_capture"];
		assert_eq!(failure["failed"], true);
		assert_eq!(failure["restarts"], 0);
		assert!(failure.get("last_error").is_none());
		assert!(
			status
				.snapshot()
				.last_error
				.unwrap()
				.contains("queue quota reached")
		);
		assert!(failure["next_retry_at"].is_string());

		let small = frame(br#"{"restarted":true}"#)?;
		let reader = edd_eddn::spool::Reader::open(dir.path())?;
		tokio::time::timeout(Duration::from_secs(15), async {
			while reader.raw(1).is_err() {
				if status.snapshot().connected {
					publisher.send(small.clone().into()).await?;
				}
				// Messages sent during a slow start are stored as one batch,
				// which must fit the tiny quota.
				tokio::time::sleep(Duration::from_millis(500)).await;
			}
			Ok::<_, anyhow::Error>(())
		})
		.await??;
		assert_eq!(reader.raw(1)?, b"{\"restarted\":true}\n");
		let snapshot = status.snapshot();
		assert_eq!(snapshot.restarts, 1);
		assert!(!snapshot.failed);
		assert!(snapshot.next_retry_at.is_none());
		assert!(snapshot.last_error.unwrap().contains("queue quota reached"));
		shutdown.send(1)?;
		tokio::time::timeout(Duration::from_secs(15), task).await???;
		Ok(())
	}

	/// A privileged user is never refused, which weakens the test only.
	#[cfg(unix)]
	#[tokio::test]
	async fn capture_waits_for_budget_inputs_it_may_not_read() -> Result<()> {
		use std::os::unix::fs::PermissionsExt;
		let dir = tempfile::tempdir()?;
		let root = dir.path().join("spool");
		let closed = dir.path().join("closed");
		let volume = closed.join("volume");
		std::fs::create_dir(&root)?;
		std::fs::create_dir_all(&volume)?;
		edd_eddn::spool::initialize(&root)?;
		std::fs::write(
			root.join(CONFIG_FILE),
			serde_json::to_vec(&serde_json::json!({
				"ceiling_bytes": null,
				"disk_floor": {"database_volume": volume, "reserve_bytes": 1}
			}))?,
		)?;
		let mut publisher = PubSocket::new();
		let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
		let capture = Capture::new(Config {
			spool_root: root.clone(),
			endpoint: endpoint.to_string(),
			reserve_bytes: 0,
			..Config::default()
		})?;
		let status = capture.status();
		let mode = |mode| std::fs::set_permissions(&closed, PermissionsExt::from_mode(mode));
		mode(0)?;
		let (shutdown, stop) = watch::channel(0);
		let task = tokio::spawn(capture.supervise(stop));
		tokio::time::sleep(Duration::from_millis(300)).await;
		mode(0o700)?;
		tokio::time::timeout(Duration::from_secs(15), async {
			while !status.snapshot().connected {
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		})
		.await?;
		assert_eq!(status.snapshot().restarts, 0);
		assert!(status.snapshot().last_error.is_none());
		shutdown.send(1)?;
		tokio::time::timeout(Duration::from_secs(15), task).await???;
		Ok(())
	}

	#[tokio::test]
	async fn configured_capture_persists_and_stops_when_server_exits() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path().join("spool");
		std::fs::create_dir(&root)?;
		edd_eddn::spool::initialize(&root)?;
		std::fs::write(
			root.join(CONFIG_FILE),
			serde_json::to_vec(&serde_json::json!({
				"ceiling_bytes": null,
				"disk_floor": {"database_volume": dir.path(), "reserve_bytes": 1}
			}))?,
		)?;
		let mut publisher = PubSocket::new();
		let endpoint = publisher.bind("tcp://127.0.0.1:0").await?;
		let config = dir.path().join("eddington.toml");
		std::fs::write(
			&config,
			format!(
				r#"[edd-ingest-api]
data_dir = "data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
[edd-ingest-api.eddn]
endpoint = "{endpoint}"
spool_root = "spool"
reserve_bytes = 0
queue_bytes = 1048576
max_record_bytes = 1024
"#
			),
		)?;
		let (_, settings) = crate::config::parse_from([
			"edd-ingest-api".into(),
			"--config".into(),
			config.into_os_string(),
		])?;
		let settings = settings.eddn.unwrap();
		assert_eq!(settings.endpoint, endpoint.to_string());
		let capture = Capture::new(settings)?;
		assert_eq!(capture.root(), root);
		let status = capture.status();
		let (shutdown, mut stop) = watch::channel(0);
		let wire = frame(br#"{"synthetic":true}"#)?;
		let serve = async {
			tokio::time::timeout(Duration::from_secs(15), async {
				// PUB can silently discard sends until the subscription arrives.
				loop {
					publisher.send(wire.clone().into()).await?;
					if status.snapshot().last_frame_at.is_some() {
						break;
					}
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
				assert!(status.snapshot().connected);
				Ok::<_, anyhow::Error>(())
			})
			.await??;
			Ok(())
		};
		serve_with_capture(Some(capture), shutdown, serve).await?;
		assert_eq!(*stop.wait_for(|count| *count != 0).await?, 1);
		let reader = edd_eddn::spool::Reader::open(&root)?;
		assert_eq!(reader.raw(1)?, b"{\"synthetic\":true}\n");
		let events = std::fs::read_to_string(root.join("capture-events.jsonl"))?;
		assert!(events.contains("\"kind\":\"capture_stop\""));
		assert!(!status.snapshot().running);
		assert!(!status.snapshot().connected);
		assert_eq!(status.snapshot().channel_depth_bytes, 0);
		Queue::open(&root, edd_eddn::spool::Limits::quota(1_048_576))?;
		Ok(())
	}

	#[tokio::test]
	async fn no_eddn_table_keeps_capture_off() -> Result<()> {
		let (_, settings) = crate::config::parse_from(
			[
				"edd-ingest-api",
				"--no-config",
				"--data-dir=data",
				"--token-file=collector.token",
				"--reader-token-file=reader.token",
				"--collector-id=fixture",
			]
			.map(std::ffi::OsString::from),
		)?;
		assert!(settings.eddn.is_none());
		let capture = settings.eddn.map(Capture::new).transpose()?;
		let (shutdown, stop) = watch::channel(0);
		serve_with_capture(capture, shutdown, async { Ok(()) }).await?;
		assert_eq!(*stop.borrow(), 1);
		Ok(())
	}
}
