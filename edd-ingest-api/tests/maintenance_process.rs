#![cfg(unix)]

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use anyhow::{Context, Result, ensure};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{
	fs, os::unix::fs::PermissionsExt, path::Path, process::Stdio, sync::Arc, time::Duration,
};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::{Child, Command},
	sync::Mutex,
};

const WAIT: Duration = Duration::from_secs(25);
const MONTH_END: &str = "2020-12-11T21:59:00Z";
const DAY_END: &str = "2020-12-12T21:59:00Z";

#[tokio::test]
#[ignore = "explicit API process, loopback HTTP and isolated PostgreSQL fixture"]
async fn opt_in_api_maintains_a_spansh_chain() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy_store::install(&mut db).await?;
	let options = database.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	let directory = tempfile::tempdir()?;
	let dir = directory.path();
	initialize(dir)?;
	let requests = Arc::new(Mutex::new(Vec::new()));
	let server = TcpListener::bind("127.0.0.1:0").await?;
	let address = server.local_addr()?;
	let log = Arc::clone(&requests);
	let http = tokio::spawn(serve_dumps(server, log));
	let mut disabled = api(dir, url.as_str(), "").await?;
	let empty: bool =
		sqlx::query_scalar("SELECT NOT EXISTS (SELECT FROM edda_galaxy.maintenance_lease)")
			.fetch_one(&mut db)
			.await?;
	assert!(empty);
	assert!(requests.lock().await.is_empty());
	stop(&mut disabled).await?;

	let table = format!(
		"[edd-ingest-api.maintenance]\nroot = 'rolling'\nreserve_bytes = 0\nbootstrap_month = true\nallow_loopback_http = true\nmonth_url = 'http://{address}/month'\nweek_url = 'http://{address}/week'\nday_url = 'http://{address}/day'\n"
	);
	for (end, ordinal) in [(MONTH_END, 2), (DAY_END, 1)] {
		let mut child = api(dir, url.as_str(), &table).await?;
		let status: Value = tokio::time::timeout(WAIT, async {
			loop {
				let row: Option<Value> = sqlx::query_scalar(
					"SELECT to_jsonb(s) FROM edda_galaxy.maintenance_status s
					WHERE phase='idle' AND chain_state #>> '{chain,covered_until}' = $1",
				)
				.bind(end)
				.fetch_optional(&mut db)
				.await?;
				if let Some(row) = row {
					break Ok::<_, anyhow::Error>(row);
				}
				tokio::time::sleep(Duration::from_millis(25)).await;
			}
		})
		.await??;
		assert_eq!(status["ordinal"], ordinal);
		assert!(status["lease_holder"].is_string());
		assert!(status["next_poll"].is_string());
		assert!(status["last_modified"].is_string());
		assert!(status["bytes"].as_u64().unwrap() > 0);
		stop(&mut child).await?;
	}
	let gets: Vec<_> = requests
		.lock()
		.await
		.iter()
		.filter_map(|request| request.strip_prefix("GET ").map(str::to_owned))
		.collect();
	assert_eq!(gets, ["/month", "/day"]);
	let system: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT FROM galaxy.system WHERE address = 12)")
			.fetch_one(&mut db)
			.await?;
	assert!(system);
	http.abort();
	Ok(())
}

fn initialize(dir: &Path) -> Result<()> {
	let root = dir.join("rolling");
	fs::create_dir_all(root.join("artifacts"))?;
	fs::create_dir(root.join("imports"))?;
	edd_eddn::spool::initialize(&root)?;
	fs::write(root.join("scope.json"), r#"{"all":true}"#)?;
	for (file, token) in [
		("collector.token", "fixture-collector-credential"),
		("reader.token", "fixture-reader-credential"),
	] {
		let path = dir.join(file);
		fs::write(&path, token)?;
		fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
	}
	Ok(())
}

async fn api(dir: &Path, url: &str, table: &str) -> Result<Child> {
	let config = dir.join("eddington.toml");
	fs::write(
		&config,
		format!(
			"[edd-ingest-api]\nbind = '127.0.0.1:0'\ndata_dir = 'data'\ntoken_file = 'collector.token'\nreader_token_file = 'reader.token'\ncollector_id = 'fixture'\n{table}"
		),
	)?;
	let mut child = Command::from(eddington::command("ingest-api"))
		.arg("--config")
		.arg(config)
		.env("DATABASE_URL", url)
		.env_remove("PGOPTIONS")
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::piped())
		.kill_on_drop(true)
		.spawn()?;
	let mut logs = BufReader::new(child.stderr.take().context("fixture stderr")?).lines();
	let address = tokio::time::timeout(WAIT, async {
		let mut last_line = String::new();
		while let Some(line) = logs.next_line().await? {
			if let Some((address, _)) = line
				.strip_prefix("Eddington journal prototype listening on ")
				.and_then(|value| value.split_once(' '))
			{
				return Ok::<_, anyhow::Error>(address.parse::<std::net::SocketAddr>()?);
			}
			last_line = line;
		}
		anyhow::bail!("API exited before binding: {last_line}")
	})
	.await??;
	ensure!(address.ip().is_loopback(), "fixture API must use loopback");
	reqwest::Client::builder()
		.no_proxy()
		.timeout(WAIT)
		.build()?
		.get(format!("http://{address}/health"))
		.send()
		.await?
		.error_for_status()?;
	tokio::spawn(async move {
		while let Ok(Some(line)) = logs.next_line().await {
			eprintln!("{line}");
		}
	});
	Ok(child)
}

async fn stop(child: &mut Child) -> Result<()> {
	let pid = i32::try_from(child.id().context("fixture API already exited")?)?;
	// The fixture owns this child.
	ensure!(
		unsafe { libc::kill(pid, libc::SIGTERM) } == 0,
		"fixture SIGTERM failed"
	);
	ensure!(
		tokio::time::timeout(WAIT, child.wait()).await??.success(),
		"fixture API failed"
	);
	Ok(())
}

async fn serve_dumps(server: TcpListener, requests: Arc<Mutex<Vec<String>>>) -> Result<()> {
	let mut bootstrapped = false;
	loop {
		let (socket, _) = server.accept().await?;
		let mut socket = BufReader::new(socket);
		let mut line = String::new();
		socket.read_line(&mut line).await?;
		let mut fields = line.split_whitespace();
		let method = fields.next().context("fixture method")?.to_owned();
		let path = fields.next().context("fixture path")?.to_owned();
		loop {
			line.clear();
			if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
				break;
			}
		}
		requests.lock().await.push(format!("{method} {path}"));
		let (modified, records) = if bootstrapped && path == "/day" {
			("Sun, 13 Dec 2020 04:39:29 GMT", vec![record(12, DAY_END)])
		} else {
			(
				"Sat, 12 Dec 2020 04:39:29 GMT",
				vec![record(10, MONTH_END), record(11, "2020-11-18T01:00:00Z")],
			)
		};
		let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
		serde_json::to_writer(&mut gzip, &records)?;
		let body = gzip.finish()?;
		let headers = format!(
			"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"{path}-{modified}\"\r\nLast-Modified: {modified}\r\n\r\n",
			body.len()
		);
		socket.write_all(headers.as_bytes()).await?;
		if method == "GET" {
			socket.write_all(&body).await?;
			bootstrapped = true;
		}
	}
}

fn record(id: u64, date: &str) -> Value {
	json!({"id64": id, "name": format!("Fixture {id}"), "coords": {"x": 0, "y": 0, "z": 0}, "date": date})
}
