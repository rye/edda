#![cfg(unix)]

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result, ensure};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{
	fs,
	io::Write,
	process::Stdio,
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
	time::Duration,
};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::Command,
	task::JoinHandle,
	time::{sleep, timeout},
};

const WAIT: Duration = Duration::from_secs(90);

struct MonthFixture {
	base: String,
	release: Arc<AtomicUsize>,
	gets: Arc<AtomicUsize>,
	server: JoinHandle<Result<()>>,
}

impl MonthFixture {
	async fn start(original: Vec<u8>) -> Result<Self> {
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let base = format!("http://{}", listener.local_addr()?);
		let release = Arc::new(AtomicUsize::new(0));
		let gets = Arc::new(AtomicUsize::new(0));
		let current = Arc::clone(&release);
		let requests = Arc::clone(&gets);
		let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
		encoder.write_all(br#"[{"id64":4097,"name":"New fixture","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01T00:00:00Z"}]"#)?;
		let newer = encoder.finish()?;
		let server = tokio::spawn(async move {
			loop {
				let (socket, _) = listener.accept().await?;
				let mut socket = BufReader::new(socket);
				let mut request = String::new();
				socket.read_line(&mut request).await?;
				let mut words = request.split_whitespace();
				let method = words.next().context("HTTP method")?;
				let path = words.next().context("HTTP path")?;
				loop {
					let mut header = String::new();
					if socket.read_line(&mut header).await? == 0 || header == "\r\n" {
						break;
					}
				}
				let version = current.load(Ordering::Relaxed);
				let (body, modified) = if version == 0 {
					(&original, "Sat, 31 Oct 2026 04:39:29 GMT")
				} else {
					(&newer, "Sun, 01 Nov 2026 04:39:29 GMT")
				};
				let headers = format!(
					"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"{path}-{version}\"\r\nLast-Modified: {modified}\r\n\r\n",
					body.len()
				);
				socket.write_all(headers.as_bytes()).await?;
				if method == "GET" {
					requests.fetch_add(1, Ordering::Relaxed);
					socket.write_all(body).await?;
				}
			}
		});
		Ok(Self {
			base,
			release,
			gets,
			server,
		})
	}

	fn maintain(&self, command: &mut Command) {
		command.args([
			"maintain",
			"--once",
			"--bootstrap",
			"month",
			"--reserve-bytes",
			"0",
			"--allow-loopback-http",
		]);
		for tier in ["day", "week", "month"] {
			command
				.arg(format!("--{tier}-url"))
				.arg(format!("{}/{tier}", self.base));
		}
	}
}

impl Drop for MonthFixture {
	fn drop(&mut self) {
		self.server.abort();
	}
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL fixture proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture verifies interruption and resume against the same committed prefix"
)]
async fn import_signals_checkpoint_and_resume() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	for (signal, bootstrap) in [
		(libc::SIGTERM, false),
		(libc::SIGINT, false),
		(libc::SIGTERM, true),
	] {
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		edd_galaxy::migrate(&mut db).await?;
		edd_galaxy_store::install(&mut db).await?;
		let options = database.options();
		let mut url = reqwest::Url::parse("postgresql:///postgres")?;
		url.set_path(database.name());
		url.query_pairs_mut()
			.append_pair(
				"host",
				pg.socket_dir().to_str().context("fixture socket path")?,
			)
			.append_pair("port", &options.get_port().to_string())
			.append_pair("user", options.get_username());

		let temp = tempfile::tempdir()?;
		let root = temp.path().join("sync");
		let source = temp.path().join("source.json.gz");
		let manifest = temp.path().join("manifest.json");
		let stderr = temp.path().join("import.stderr");
		let systems: Vec<_> = (1..=4096)
			.map(|n| {
				json!({
					"id64": n, "name": format!("Fixture {n}"),
					"coords": {"x":0,"y":0,"z":0}, "date":"2026-10-30T21:59:00Z"
				})
			})
			.collect();
		let mut encoder =
			flate2::write::GzEncoder::new(fs::File::create(&source)?, flate2::Compression::fast());
		serde_json::to_writer(&mut encoder, &systems)?;
		encoder.finish()?;
		fs::write(
			&manifest,
			serde_json::to_vec(&json!({
				"url":"https://example.invalid/source.json", "bytes":source.metadata()?.len(),
				"etag":"\"fixture\"", "encoding":"gzip", "kind":"full",
				"coverage_start":"2026-10-30T00:00:00Z", "coverage_end":"2026-10-31T00:00:00Z"
			}))?,
		)?;
		let command = || {
			let mut cmd = Command::from(eddington::command("galaxy"));
			cmd.arg("--root")
				.arg(&root)
				.args(["--database-url", url.as_str(), "--disk-reserve-bytes", "0"])
				.kill_on_drop(true);
			cmd
		};
		let manifest_arg = manifest.to_str().context("manifest path")?;
		for args in [
			vec!["init"],
			vec!["configure-scope", "--all"],
			vec![
				"adopt",
				"--manifest",
				manifest_arg,
				"--input",
				source.to_str().context("source path")?,
			],
			vec!["configure-budget", "--manifest", manifest_arg],
		] {
			let output = timeout(WAIT, command().args(&args).output()).await??;
			ensure!(
				output.status.success(),
				"{args:?}: {}",
				String::from_utf8_lossy(&output.stderr)
			);
		}

		// Hold a later chunk after earlier groups have committed. The same
		// trigger rejects any attempt to write a committed row during resume.
		sqlx::raw_sql(
			"
			CREATE FUNCTION import_gate() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN
				IF TG_NARGS > 0 THEN
					IF NEW.address <= TG_ARGV[0]::bigint THEN
						RAISE EXCEPTION 'import replayed committed address %', NEW.address;
					END IF;
				ELSIF NEW.address = 1025 THEN
					PERFORM pg_advisory_xact_lock(144);
				END IF;
				RETURN NEW;
			END $$;
			CREATE TRIGGER import_gate BEFORE INSERT ON galaxy.system
				FOR EACH ROW EXECUTE FUNCTION import_gate();
			SELECT pg_advisory_lock(144);
		",
		)
		.execute(&mut db)
		.await?;
		let fixture = if bootstrap {
			Some(MonthFixture::start(fs::read(&source)?).await?)
		} else {
			None
		};
		let import = || {
			let mut cmd = command();
			if let Some(fixture) = &fixture {
				fixture.maintain(&mut cmd);
			} else {
				cmd.args(["import", "--manifest", manifest_arg]);
			}
			cmd
		};
		let mut child = import()
			.stderr(Stdio::from(fs::File::create(&stderr)?))
			.spawn()?;
		timeout(WAIT, async {
			loop {
				ensure!(child.try_wait()?.is_none(), "import exited: {}", fs::read_to_string(&stderr)?);
				let waiting: bool = sqlx::query_scalar(
					"SELECT EXISTS (SELECT FROM pg_locks WHERE locktype = 'advisory' AND objid = 144 AND NOT granted)"
				).fetch_one(&mut db).await?;
				if waiting {
					break Ok::<_, anyhow::Error>(());
				}
				sleep(Duration::from_millis(50)).await;
			}
		}).await.context("waiting for the import transaction gate")??;
		// SAFETY: the child is still alive, blocked at the gate, and owned by this test.
		ensure!(
			unsafe { libc::kill(child.id().context("import PID")? as libc::pid_t, signal) } == 0,
			"send signal: {}",
			std::io::Error::last_os_error()
		);
		timeout(WAIT, async {
			loop {
				if fs::read_to_string(&stderr)?.contains("Import shutdown requested") {
					break Ok::<_, anyhow::Error>(());
				}
				ensure!(
					child.try_wait()?.is_none(),
					"import did not handle signal {signal}"
				);
				sleep(Duration::from_millis(50)).await;
			}
		})
		.await
		.context("waiting for signal acknowledgment")??;
		sqlx::query("SELECT pg_advisory_unlock(144)")
			.execute(&mut db)
			.await?;
		let status = timeout(WAIT, child.wait()).await??;
		ensure!(
			status.code() == Some(130),
			"{status}: {}",
			fs::read_to_string(&stderr)?
		);

		let (count, committed): (i64, i64) =
			sqlx::query_as("SELECT count(*), max(address) FROM galaxy.system")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(count, committed);
		let checkpoint = fs::read_dir(root.join("imports"))?
			.next()
			.context("checkpoint")??
			.path();
		let progress: Value = serde_json::from_slice(&fs::read(&checkpoint)?)?;
		assert!((1025..4096).contains(&committed));
		assert_eq!(progress["ordinal"], committed);
		assert_eq!(progress["complete"], false);
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"
			DROP TRIGGER import_gate ON galaxy.system;
			CREATE TRIGGER import_gate BEFORE INSERT ON galaxy.system
				FOR EACH ROW EXECUTE FUNCTION import_gate('{committed}');
		"
		)))
		.execute(&mut db)
		.await?;
		if bootstrap {
			// The service script runs `migrate` before each start, also in between.
			let output = timeout(WAIT, command().arg("migrate").output()).await??;
			ensure!(
				output.status.success(),
				"migrate: {}",
				String::from_utf8_lossy(&output.stderr)
			);
		}

		let status = || async {
			let output = timeout(
				WAIT,
				command().args(["status", "--spansh-coverage"]).output(),
			)
			.await??;
			ensure!(
				output.status.success(),
				"fixture status failed: {}",
				String::from_utf8_lossy(&output.stderr)
			);
			Ok::<Value, anyhow::Error>(serde_json::from_slice(&output.stdout)?)
		};
		let pin = root.join("spansh-bootstrap.json");
		if let Some(fixture) = &fixture {
			assert_eq!(fixture.gets.load(Ordering::Relaxed), 1);
			assert!(pin.is_file());
			let pending = status().await?;
			assert_eq!(pending["month_pin"]["reason"], "month bootstrap");
			assert_eq!(pending["month_pin"]["manifest"]["etag"], r#""/month-0""#);
			assert!(
				checkpoint
					.file_name()
					.context("checkpoint name")?
					.to_string_lossy()
					.starts_with(
						pending["month_pin"]["artifact"]
							.as_str()
							.context("pinned artifact")?
					)
			);
			fixture.release.store(1, Ordering::Relaxed);

			let artifact = pending["month_pin"]["artifact"]
				.as_str()
				.context("pinned artifact")?;
			let local = root.join("artifacts").join(format!("{artifact}.artifact"));
			let backup = temp.path().join("pinned-backup.gz");
			fs::rename(&local, &backup)?;
			let missing = timeout(WAIT, import().output()).await??;
			fs::rename(backup, local)?;
			assert!(!missing.status.success());
			let error = String::from_utf8_lossy(&missing.stderr);
			assert!(
				error.contains(&format!("pinned month artifact {artifact}"))
					&& error.contains("spansh-bootstrap.json"),
				"missing pinned bytes: {error}"
			);
			assert!(pin.is_file());
			assert_eq!(fixture.gets.load(Ordering::Relaxed), 1);
		}

		let output = timeout(WAIT, import().output()).await??;
		ensure!(
			output.status.success(),
			"resume: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		let progress: Value = serde_json::from_slice(&fs::read(checkpoint)?)?;
		assert_eq!(progress["ordinal"], 4096);
		assert_eq!(progress["complete"], true);
		if let Some(fixture) = &fixture {
			assert_eq!(fixture.gets.load(Ordering::Relaxed), 1);
			assert!(!pin.exists());
			// The stopped run, the one without its bytes and the last one each took the lease.
			let (token, host, phase, tier, ordinal): (i64, String, String, String, i64) =
				sqlx::query_as(
					"SELECT l.fencing_token, l.host, s.phase, s.tier, s.ordinal
					FROM edda_galaxy.maintenance_lease l, edda_galaxy.maintenance_status s",
				)
				.fetch_one(&mut db)
				.await?;
			assert_eq!(token, 3);
			assert_ne!(host, "");
			assert_eq!(
				(phase.as_str(), tier.as_str(), ordinal),
				("idle", "month", 4096)
			);
			let coverage = status().await?;
			assert!(coverage.get("month_pin").is_none());
			// Coverage ends at the newest observed record, before the nominal cutoff.
			assert_eq!(coverage["chain"]["covered_until"], "2026-10-30T21:59:00Z");
			let output = timeout(WAIT, import().output()).await??;
			ensure!(
				output.status.success(),
				"rolling cycle: {}",
				String::from_utf8_lossy(&output.stderr)
			);
			let report: Value = serde_json::from_slice(&fs::read(root.join("maintenance.json"))?)?;
			assert_eq!(report["kind"], "day");
			assert_eq!(fixture.gets.load(Ordering::Relaxed), 2);
		}
	}
	pg.stop().await
}
