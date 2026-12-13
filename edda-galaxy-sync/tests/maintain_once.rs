use anyhow::{Context, Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::Command,
	sync::Mutex,
};

fn dump(id: u64) -> Result<Vec<u8>> {
	let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	write!(
		gzip,
		"{}",
		json!([{"id64":id,"name":format!("Fixture {id}"),
		"coords":{"x":0,"y":0,"z":0},"date":"2026-12-10 21:59:00"}])
	)?;
	Ok(gzip.finish()?)
}

#[derive(Default)]
struct Fixture {
	release: usize,
	gets: Vec<String>,
}

fn command(root: &Path, database: &str) -> Command {
	let mut command = Command::new(env!("CARGO_BIN_EXE_edda-galaxy-sync"));
	command
		.arg("--root")
		.arg(root)
		.args(["--database-url", database, "--disk-reserve-bytes", "0"])
		.env_remove("PGOPTIONS")
		.kill_on_drop(true)
		.stdout(Stdio::piped())
		.stderr(Stdio::piped());
	command
}

async fn success(command: &mut Command) -> Result<Vec<u8>> {
	let output = tokio::time::timeout(Duration::from_secs(30), command.output()).await??;
	ensure!(
		output.status.success(),
		"fixture command failed: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(output.stdout)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit loopback HTTP and isolated PostgreSQL maintenance fixture"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture verifies the ordered bootstrap, resume, and coexistence steps"
)]
async fn maintain_once_bootstraps_chains_and_coexists() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	assert!(database.name().starts_with("edda_test_"));
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	let options = database.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	let roots = tempfile::tempdir()?;
	let full_root = roots.path().join("full");
	let rolling_root = roots.path().join("rolling");
	for root in [&full_root, &rolling_root] {
		success(command(root, url.as_str()).arg("init")).await?;
		success(command(root, url.as_str()).args(["configure-scope", "--all"])).await?;
	}
	let full_data = roots.path().join("baseline.gz");
	let full_manifest = roots.path().join("baseline.json");
	let full_bytes = dump(90)?;
	std::fs::write(&full_data, &full_bytes)?;
	std::fs::write(
		&full_manifest,
		serde_json::to_vec(&json!({
			"url":"https://example.invalid/full","bytes":full_bytes.len(),"sha256":null,
			"etag":"\"full\"","encoding":"gzip","kind":"full",
			"coverage_start":"1970-01-01T00:00:00Z","coverage_end":"2026-12-11T04:39:29Z"
		}))?,
	)?;
	success(
		command(&full_root, url.as_str())
			.arg("adopt")
			.arg("--manifest")
			.arg(&full_manifest)
			.arg("--input")
			.arg(&full_data),
	)
	.await?;

	let listener = TcpListener::bind("127.0.0.1:0").await?;
	let address = listener.local_addr()?;
	let fixture = Arc::new(Mutex::new(Fixture::default()));
	let server_fixture = Arc::clone(&fixture);
	let server = tokio::spawn(async move {
		while let Ok((socket, _)) = listener.accept().await {
			let mut socket = BufReader::new(socket);
			let mut request = String::new();
			socket.read_line(&mut request).await?;
			let mut fields = request.split_whitespace();
			let method = fields.next().context("method")?;
			let path = fields.next().context("path")?;
			ensure!(
				matches!(path, "/day" | "/week" | "/month"),
				"unexpected path {path}"
			);
			loop {
				let mut line = String::new();
				if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
					break;
				}
			}
			let (release, body) = {
				let mut state = server_fixture.lock().await;
				if method == "GET" {
					state.gets.push(path.into());
				}
				(state.release, dump(100 + state.release as u64)?)
			};
			let modified = [
				"Sat, 12 Dec 2026 04:39:29 GMT",
				"Sun, 13 Dec 2026 04:39:29 GMT",
				"Tue, 15 Dec 2026 04:39:29 GMT",
			][release];
			let etag = release;
			let headers = format!(
				"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"{path}-{etag}\"\r\nLast-Modified: {modified}\r\n\r\n",
				body.len()
			);
			socket.write_all(headers.as_bytes()).await?;
			if method == "GET" {
				socket.write_all(&body).await?;
			}
		}
		Ok::<_, anyhow::Error>(())
	});
	let cycle = || {
		let mut cmd = command(&rolling_root, url.as_str());
		cmd.args([
			"maintain",
			"--once",
			"--reserve-bytes",
			"0",
			"--allow-loopback-http",
		]);
		for tier in ["day", "week", "month"] {
			cmd.arg(format!("--{tier}-url"))
				.arg(format!("http://{address}/{tier}"));
		}
		cmd.arg("--full-url").arg(format!("http://{address}/full"));
		cmd
	};
	let refused = cycle().output().await?;
	assert!(!refused.status.success());
	assert!(String::from_utf8_lossy(&refused.stderr).contains("--bootstrap month"));
	assert_eq!(fixture.lock().await.gets, [] as [String; 0]);

	// Hold the same xact lock used by the bulk writer until both independent
	// import processes have reached the database write path.
	let mut gate = database.connect().await?;
	sqlx::raw_sql("BEGIN; SELECT pg_advisory_xact_lock(3671360037)")
		.execute(&mut gate)
		.await?;
	let full = command(&full_root, url.as_str())
		.arg("import")
		.arg("--manifest")
		.arg(&full_manifest)
		.spawn()?;
	let month = cycle().args(["--bootstrap", "month"]).spawn()?;
	tokio::time::timeout(Duration::from_secs(25), async {
		loop {
			let waiters: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=0 AND objid=3671360037::oid AND NOT granted")
				.fetch_one(&mut db).await?;
			if waiters == 2 {
				break Ok::<_, sqlx::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	}).await.context("both imports should wait on the shared database lock")??;
	sqlx::query("COMMIT").execute(&mut gate).await?;
	for child in [full, month] {
		let output =
			tokio::time::timeout(Duration::from_secs(30), child.wait_with_output()).await??;
		ensure!(
			output.status.success(),
			"concurrent fixture import failed: {}",
			String::from_utf8_lossy(&output.stderr)
		);
	}
	let state = |root: &Path| -> Result<Value> {
		Ok(serde_json::from_slice(&std::fs::read(
			root.join("maintenance.json"),
		)?)?)
	};
	let month = state(&rolling_root)?;
	assert_eq!(month["kind"], "month");
	assert_eq!(
		month["spansh_coverage"]["accepted_gap"],
		json!({
			"start":"1970-01-01T00:00:00Z","end":"2026-11-11T22:00:00Z","accepted_by_operator":true
		})
	);
	for (release, expected) in [(1, "day"), (2, "week")] {
		fixture.lock().await.release = release;
		success(&mut cycle()).await?;
		assert_eq!(state(&rolling_root)?["kind"], expected);
	}
	assert_eq!(
		state(&rolling_root)?["spansh_coverage"]["chain"]["covered_until"],
		"2026-12-14T22:00:00Z"
	);
	success(&mut cycle()).await?;
	assert_eq!(state(&rolling_root)?["result"], "no newer snapshot");
	assert_eq!(fixture.lock().await.gets, ["/month", "/day", "/week"]);
	let systems: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.baseline_system")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(systems, 4);
	server.abort();
	Ok(())
}
