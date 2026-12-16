use anyhow::{Context, Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::Command,
	sync::Mutex,
};

fn dump(id: u64, dates: &[&str], older: Option<Value>) -> Result<Vec<u8>> {
	let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	let mut records: Vec<_> = dates
		.iter()
		.enumerate()
		.map(|(index, date)| {
			let id = id + index as u64;
			json!({"id64":id,"name":format!("Fixture {id}"),
			"coords":{"x":0,"y":0,"z":0},"date":date})
		})
		.collect();
	records.extend(older);
	serde_json::to_writer(&mut gzip, &records)?;
	Ok(gzip.finish()?)
}

#[derive(Default)]
struct Fixture {
	release: usize,
	gets: Vec<String>,
	not_modified: usize,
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
	let full_bytes = dump(90, &["2020-12-10 21:59:00"], None)?;
	std::fs::write(&full_data, &full_bytes)?;
	std::fs::write(
		&full_manifest,
		serde_json::to_vec(&json!({
			"url":"https://example.invalid/full","bytes":full_bytes.len(),"sha256":null,
			"etag":"\"full\"","encoding":"gzip","kind":"full",
			"coverage_start":"1970-01-01T00:00:00Z","coverage_end":"2020-12-11T04:39:29Z"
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
			let mut validator = String::new();
			loop {
				let mut line = String::new();
				if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
					break;
				}
				if let Some((name, value)) = line.split_once(':')
					&& name.eq_ignore_ascii_case("if-none-match")
				{
					validator = value.trim().to_owned();
				}
			}
			let (release, body) = {
				let mut state = server_fixture.lock().await;
				if method == "GET" {
					state.gets.push(path.into());
				}
				let dates: &[&str] = match state.release {
					0 => &[
						"2020-12-11 21:59:00",
						"2020-11-18 01:00:00",
						"2019-01-01 00:00:00",
					],
					1 => &["2020-12-11 21:59:00"],
					2 => &["2020-12-12 21:59:00"],
					3 => &["2020-12-14 21:59:00"],
					4 => &["2020-12-15 21:59:00"],
					5 => &["2021-01-24 21:59:00", "2020-12-27 01:00:00"],
					_ if path == "/month" => &["2021-01-25 21:59:00", "2020-12-26 22:00:00"],
					_ => &["2021-01-25 21:59:00"],
				};
				let older = (state.release == 5).then(|| {
					json!({
						"id64":140,"name":"Older name","coords":{"x":0,"y":0,"z":0},
						"date":"2020-12-01 00:00:00"
					})
				});
				(
					state.release,
					dump(100 + 10 * state.release as u64, dates, older)?,
				)
			};
			let modified = [
				"Sat, 12 Dec 2020 04:39:29 GMT",
				"Sat, 12 Dec 2020 22:30:00 GMT",
				"Sun, 13 Dec 2020 04:39:29 GMT",
				"Tue, 15 Dec 2020 04:39:29 GMT",
				"Wed, 16 Dec 2020 04:39:29 GMT",
				"Mon, 25 Jan 2021 04:39:29 GMT",
				"Tue, 26 Jan 2021 04:39:29 GMT",
			][release];
			let etag = release;
			if method == "HEAD" && validator == format!("\"{path}-{etag}\"") {
				server_fixture.lock().await.not_modified += 1;
				socket
					.write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n")
					.await?;
				continue;
			}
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
	let cycle_for = |root: &Path, database: &str| {
		let mut cmd = command(root, database);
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
	let cycle = || cycle_for(&rolling_root, url.as_str());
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
	let contender = cycle_for(&full_root, url.as_str()).output().await?;
	assert!(!contender.status.success());
	assert!(String::from_utf8_lossy(&contender.stderr).contains("lease is held"));
	assert_eq!(fixture.lock().await.gets, ["/month"]);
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
			"start":"1970-01-01T00:00:00Z","end":"2020-11-18T01:00:00Z","accepted_by_operator":true
		})
	);
	for (release, expected) in [(1, "day"), (2, "day"), (3, "week")] {
		fixture.lock().await.release = release;
		success(&mut cycle()).await?;
		let cycle_state = state(&rolling_root)?;
		assert_eq!(cycle_state["kind"], expected);
		if release == 1 {
			assert_eq!(
				cycle_state["generation"]["nominal_cutoff"],
				"2020-12-12T22:00:00Z"
			);
			assert_eq!(
				cycle_state["generation"]["observed_data_cutoff"],
				"2020-12-11T21:59:00Z"
			);
			assert_eq!(cycle_state["generation"]["shortfall_seconds"], 86_460);
			assert_eq!(
				cycle_state["spansh_coverage"]["chain"]["covered_until"],
				"2020-12-11T21:59:00Z"
			);
		}
	}
	assert_eq!(
		state(&rolling_root)?["spansh_coverage"]["chain"]["covered_until"],
		"2020-12-14T21:59:00Z"
	);
	success(&mut cycle()).await?;
	assert!(fixture.lock().await.not_modified > 0);
	assert_eq!(state(&rolling_root)?["result"], "no newer snapshot");
	// The collector ran beside these cycles, without its extension.
	let performance: String =
		sqlx::query_scalar("SELECT state FROM edda_galaxy.query_collector_status")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(performance, "extension_missing");
	assert_eq!(
		fixture.lock().await.gets,
		["/month", "/day", "/day", "/week"]
	);
	let systems: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.system_record_location")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(systems, 7);
	let status: Value = serde_json::from_slice(
		&success(command(&rolling_root, url.as_str()).args(["status", "--spansh-coverage"]))
			.await?,
	)?;
	assert_eq!(
		status["latest_generations"][0]["nominal_cutoff"],
		"2020-12-12T22:00:00Z"
	);
	assert_eq!(
		status["latest_generations"][0]["observed_data_cutoff"],
		"2020-12-12T21:59:00Z"
	);
	edda_galaxy_store::install(&mut db).await?;
	success(
		command(&rolling_root, url.as_str())
			.arg("--database-volume")
			.arg(&rolling_root)
			.args(["explorer-tiles", "build"]),
	)
	.await?;
	let snapshot: Value = sqlx::query_scalar(
		"SELECT data->'spansh_coverage' FROM edda_galaxy.coverage_snapshot WHERE kind='store' ORDER BY id DESC LIMIT 1",
	).fetch_one(&mut db).await?;
	assert_eq!(snapshot, status);

	let before = cycle().args(["--rebootstrap", "month"]).output().await?;
	assert!(!before.status.success());
	assert_eq!(fixture.lock().await.gets.len(), 4);

	let artifacts = rolling_root.join("artifacts");
	let (abandoned_id, manifest) = std::fs::read_dir(&artifacts)?
		.find_map(|entry| {
			let path = entry.ok()?.path();
			let id = path
				.file_name()?
				.to_str()?
				.strip_suffix(".discovered.json")?
				.to_owned();
			let manifest = std::fs::read(&path).ok()?;
			let value: Value = serde_json::from_slice(&manifest).ok()?;
			(value["etag"] == "\"/month-3\"").then_some((id, manifest))
		})
		.context("previous month pin")?;
	std::fs::write(
		artifacts.join(format!("{abandoned_id}.manifest.json")),
		manifest,
	)?;
	let part = artifacts.join(format!("{abandoned_id}.part"));
	let offset = part.with_extension("part.synced");
	std::fs::write(&part, b"partial")?;
	std::fs::write(&offset, b"7")?;
	fixture.lock().await.release = 4;
	success(&mut cycle()).await?;
	assert!(!part.exists() && !offset.exists());
	let report = state(&rolling_root)?;
	let events = report["retirements"].as_array().context("retirements")?;
	assert_eq!(events.len(), 2);
	assert!(events.iter().any(|event| event["artifact"] == abandoned_id));
	let retirement = events
		.iter()
		.find(|event| event["kind"] == "day")
		.context("day retirement")?;
	assert_eq!(retirement["kind"], "day");
	let retired = retirement["artifact"]
		.as_str()
		.context("retired artifact id")?;
	assert!(!artifacts.join(format!("{retired}.artifact")).exists());
	assert!(artifacts.join(format!("{retired}.complete.json")).exists());
	assert!(artifacts.join(format!("{retired}.manifest.json")).exists());

	fixture.lock().await.release = 5;
	assert!(!cycle().output().await?.status.success());
	let broken = state(&rolling_root)?["broken_chain"].clone();
	assert_eq!(broken["gap_seconds"], 10 * 24 * 60 * 60 + 60);
	let status = |root: &Path| {
		let mut cmd = command(root, url.as_str());
		cmd.args(["status", "--spansh-coverage"]);
		cmd
	};
	let report: Value = serde_json::from_slice(&success(&mut status(&rolling_root)).await?)?;
	assert_eq!(report["broken_chain"], broken);
	sqlx::raw_sql(
		"CREATE FUNCTION public.reject_month_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN RAISE EXCEPTION 'fixture rejects the first month write'; END $$;
		CREATE TRIGGER reject_month_fixture BEFORE INSERT ON edda_galaxy.system_record_location
			FOR EACH ROW EXECUTE FUNCTION public.reject_month_fixture()",
	)
	.execute(&mut db)
	.await?;
	let failed = cycle().args(["--rebootstrap", "month"]).output().await?;
	assert!(!failed.status.success());
	assert!(rolling_root.join("spansh-rebootstrap.json").exists());
	sqlx::query("DROP TRIGGER reject_month_fixture ON edda_galaxy.system_record_location")
		.execute(&mut db)
		.await?;
	let downloads = fixture.lock().await.gets.len();
	fixture.lock().await.release = 6;
	success(cycle().args(["--rebootstrap", "month"])).await?;
	assert_eq!(fixture.lock().await.gets.len(), downloads);
	assert!(!rolling_root.join("spansh-rebootstrap.json").exists());
	let old_month = month["artifact"]
		.as_str()
		.context("original month artifact")?;
	assert!(!artifacts.join(format!("{old_month}.artifact")).exists());
	assert!(
		artifacts
			.join(format!("{old_month}.complete.json"))
			.exists()
	);
	let name: String = sqlx::query_scalar(
		"SELECT data->>'name' FROM edda_galaxy.entity WHERE world='live' AND kind='system' AND key='140'",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(name, "Fixture 140");
	let report: Value = serde_json::from_slice(&success(&mut status(&rolling_root)).await?)?;
	assert_eq!(
		report["accepted_gaps"]
			.as_array()
			.context("accepted gaps")?
			.len(),
		2
	);
	assert_eq!(report["accepted_gaps"][1]["start"], "2020-12-15T21:59:00Z");
	assert_eq!(report["accepted_gaps"][1]["end"], "2020-12-27T01:00:00Z");
	assert!(report.get("broken_chain").is_none());

	fixture.lock().await.release = 6;
	let refused = cycle().args(["--rebootstrap", "month"]).output().await?;
	assert!(!refused.status.success());
	assert!(String::from_utf8_lossy(&refused.stderr).contains("can extend the continuous chain"));
	let zero = cycle()
		.args(["--retain-completed-per-tier", "0"])
		.output()
		.await?;
	assert!(!zero.status.success());
	success(&mut cycle()).await?;
	let latest = state(&rolling_root)?;
	assert_eq!(latest["kind"], "day");
	// The newest completed month, week, and day generations keep their bytes.
	let mut retained: Vec<_> = std::fs::read_dir(&artifacts)?
		.filter_map(|entry| {
			let name = entry.ok()?.file_name().into_string().ok()?;
			name.strip_suffix(".artifact").map(str::to_owned)
		})
		.collect();
	retained.sort();
	assert_eq!(retained.len(), 3);
	assert!(retained.iter().any(|id| latest["artifact"] == id.as_str()));

	let legacy = roots.path().join("legacy");
	success(command(&legacy, url.as_str()).arg("init")).await?;
	success(command(&legacy, url.as_str()).args(["configure-scope", "--all"])).await?;
	std::fs::write(legacy.join("coverage.json"), br#""2020-12-14T22:00:00Z""#)?;
	success(cycle_for(&legacy, url.as_str()).args(["--rebootstrap", "month"])).await?;
	let report: Value = serde_json::from_slice(&success(&mut status(&legacy)).await?)?;
	assert_eq!(report["chain"]["legacy_watermark"], "2020-12-14T22:00:00Z");
	assert_eq!(report["accepted_gaps"][0]["end"], "2020-12-26T22:00:00Z");
	server.abort();
	Ok(())
}

#[tokio::test]
#[ignore = "explicit process takeover with an isolated PostgreSQL fixture"]
async fn standby_takes_over_after_killed_process_lease_expires() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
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
	let server = TcpListener::bind("127.0.0.1:0").await?;
	let address = server.local_addr()?;
	let mut runners = Vec::new();
	for name in ["holder", "standby"] {
		let root = roots.path().join(name);
		success(command(&root, url.as_str()).arg("init")).await?;
		success(command(&root, url.as_str()).args(["configure-scope", "--all"])).await?;
		let mut runner = command(&root, url.as_str());
		runner.args(["maintain", "--allow-loopback-http", "--reserve-bytes", "0"]);
		for tier in ["day", "week", "month"] {
			runner
				.arg(format!("--{tier}-url"))
				.arg(format!("http://{address}/{name}/{tier}"));
		}
		runners.push(runner);
	}
	let mut holder = runners[0].spawn()?;
	let (mut first, _) = tokio::time::timeout(Duration::from_secs(10), server.accept()).await??;
	let mut request = String::new();
	BufReader::new(&mut first).read_line(&mut request).await?;
	assert!(request.starts_with("HEAD /holder/day "));
	let mut standby = runners[1].spawn()?;
	assert!(
		tokio::time::timeout(Duration::from_millis(500), server.accept())
			.await
			.is_err()
	);
	holder.kill().await?;
	// Keep the expiry in the future while checking that killing the process
	// alone does not transfer ownership. Shorten the fixture's remaining wait.
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_lease SET expires_at = clock_timestamp() + interval '1 second'",
	)
	.execute(&mut db)
	.await?;
	assert!(
		tokio::time::timeout(Duration::from_millis(500), server.accept())
			.await
			.is_err()
	);
	let (socket, _) = tokio::time::timeout(Duration::from_secs(10), server.accept()).await??;
	request.clear();
	BufReader::new(socket).read_line(&mut request).await?;
	assert!(request.starts_with("HEAD /standby/day "));
	let token: i64 = sqlx::query_scalar("SELECT fencing_token FROM edda_galaxy.maintenance_lease")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(token, 2);
	standby.kill().await?;
	Ok(())
}
