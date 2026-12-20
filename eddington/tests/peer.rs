//! One instance asks another for a body search through the `eddington` command.
//! Everything is synthetic, owned by the test and bound to loopback.
#![cfg(all(unix, feature = "services"))]
use anyhow::{Context, Result, ensure};
use edd_galaxy_model::spansh;
use edd_galaxy_store::{Writer, install};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{
	fmt::Write as _,
	fs,
	path::PathBuf,
	process::{Output, Stdio},
	time::{Duration, Instant},
};
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	process::{Child, Command},
	task::JoinHandle,
};

const READER: &str = "synthetic-peer-reader-process-token";
const COLLECTOR: &str = "synthetic-peer-collector-process-token";
const WRONG: &str = "synthetic-peer-mismatched-process-token";

struct Files(PathBuf);
impl Files {
	fn new() -> Result<Self> {
		let root = std::env::temp_dir().join(format!("eddington-{}", uuid::Uuid::new_v4()));
		fs::create_dir(&root)?;
		let files = Self(root);
		for (name, token) in [
			("reader", READER),
			("collector", COLLECTOR),
			("wrong", WRONG),
		] {
			fs::write(files.0.join(name), token)?;
		}
		Ok(files)
	}

	fn configure(&self, peers: &[(&str, &str, &str)]) -> Result<()> {
		let mut text = String::new();
		for (name, address, token) in peers {
			writeln!(
				text,
				"[peers.{name}]\nendpoint = 'http://{address}'\ntoken_file = '{token}'\n\
				 allow_insecure_http = true"
			)?;
		}
		fs::write(self.0.join("eddington.toml"), text)?;
		Ok(())
	}

	/// Runs the caller with neither database settings nor service roles.
	async fn search(&self, peer: &str, options: &[&str]) -> Result<Output> {
		let mut command = Command::new(env!("CARGO_BIN_EXE_eddington"));
		command
			.env_clear()
			.current_dir(&self.0)
			.args(["peer", "--config", "eddington.toml", "bodies", peer])
			.args(options)
			.stdin(Stdio::null())
			.kill_on_drop(true);
		let output = tokio::time::timeout(Duration::from_secs(20), command.output()).await??;
		for text in [&output.stdout, &output.stderr] {
			let text = String::from_utf8_lossy(text);
			ensure!(
				![READER, COLLECTOR, WRONG]
					.iter()
					.any(|secret| text.contains(secret)),
				"the caller printed a credential"
			);
		}
		Ok(output)
	}

	async fn found(&self, peer: &str, options: &[&str]) -> Result<Value> {
		let output = self.search(peer, options).await?;
		ensure!(
			output.status.success(),
			"{}",
			String::from_utf8_lossy(&output.stderr)
		);
		Ok(serde_json::from_slice(&output.stdout)?)
	}

	async fn fails(&self, peer: &str, options: &[&str], expected: &str) -> Result<()> {
		let output = self.search(peer, options).await?;
		let error = String::from_utf8_lossy(&output.stderr);
		ensure!(!output.status.success(), "{expected}: succeeded");
		ensure!(output.stdout.is_empty(), "{expected}: printed a result");
		ensure!(
			error.contains(expected) && error.contains(&format!("peer {peer}")),
			"expected {expected}: {error}"
		);
		Ok(())
	}
}
impl Drop for Files {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

struct Instance {
	child: Child,
	address: String,
	_logs: JoinHandle<()>,
}
impl Instance {
	async fn start(
		files: &Files,
		pg: &IsolatedPostgres,
		name: &str,
		database: &str,
	) -> Result<Self> {
		let mut child = Command::new(env!("CARGO_BIN_EXE_eddington"))
			.env_clear()
			.env("PGHOST", pg.socket_dir())
			.env("PGPORT", pg.options().get_port().to_string())
			.current_dir(&files.0)
			.args([
				"ingest-api",
				"--no-config",
				"--bind",
				"127.0.0.1:0",
				"--collector-id",
				name,
			])
			.args(["--token-file", "collector", "--reader-token-file", "reader"])
			.args([
				"--galaxy-user",
				"peer_reader",
				"--galaxy-database",
				database,
			])
			.args(["--data-dir", name])
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::piped())
			.kill_on_drop(true)
			.spawn()?;
		let mut lines = BufReader::new(child.stderr.take().context("missing stderr")?).lines();
		let address = tokio::time::timeout(Duration::from_secs(10), async {
			while let Some(line) = lines.next_line().await? {
				if let Some((_, rest)) = line.split_once("listening on ") {
					let address = rest.split_whitespace().next().context("missing address")?;
					return Ok(address.to_owned());
				}
			}
			anyhow::bail!("the synthetic instance exited before it listened")
		})
		.await??;
		Ok(Self {
			child,
			address,
			_logs: tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} }),
		})
	}
}

/// Creates a catalog in which Sol has some bodies with names of its own.
async fn catalog(pg: &IsolatedPostgres, label: &str, bodies: u64) -> Result<String> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy::grant_reader(&mut db, "peer_reader").await?;
	install(&mut db).await?;
	sqlx::raw_sql(
		"GRANT USAGE ON SCHEMA galaxy TO peer_reader;
		GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO peer_reader",
	)
	.execute(&mut db)
	.await?;
	let at = "2026-01-02T00:00:00Z";
	let bodies: Vec<_> = (1..=bodies)
		.map(|id| {
			json!({"id64": (id << 55) + 10_477_373_803, "bodyId": id, "name": format!("{label} {id}"),
				"type": "Planet", "subType": "Water world", "updateTime": at})
		})
		.collect();
	let record = json!({"id64": 10_477_373_803_u64, "name": "Sol", "date": at,
		"coords": {"x": 0, "y": 0, "z": 0}, "bodies": bodies});
	Writer::new(database.connect().await?)
		.await?
		.reports(vec![spansh::read(record.to_string().as_bytes())?])
		.await?;
	Ok(database.name().to_owned())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server and two loopback API instances"]
async fn the_named_instance_answers_from_its_own_catalog() -> Result<()> {
	let files = Files::new()?;
	let mut pg = IsolatedPostgres::start().await?;
	sqlx::raw_sql("CREATE ROLE peer_reader LOGIN")
		.execute(&mut pg.connect().await?)
		.await?;
	let near = catalog(&pg, "Near", 1).await?;
	let far = catalog(&pg, "Far", 3).await?;
	let near = Instance::start(&files, &pg, "near", &near).await?;
	let mut far = Instance::start(&files, &pg, "far", &far).await?;
	files.configure(&[
		("near", &near.address, "reader"),
		("far", &far.address, "reader"),
		("denied", &far.address, "wrong"),
	])?;

	for (peer, label, count) in [("near", "Near", 1), ("far", "Far", 3)] {
		let answer = files.found(peer, &["--near-system", "Sol"]).await?;
		ensure!(answer["peer"] == peer, "{answer}");
		ensure!(answer["search"] == "bodies", "{answer}");
		let rows = answer["result"]["rows"].as_array().context("no rows")?;
		ensure!(rows.len() == count, "{answer}");
		for row in rows {
			let name = row["name"].as_str().context("no name")?;
			ensure!(name.starts_with(label), "{answer}");
		}
	}
	let limited = files
		.found("far", &["--near-system", "Sol", "--limit", "2"])
		.await?;
	ensure!(limited["result"]["rows"].as_array().map(Vec::len) == Some(2));

	// An empty answer is a success; every failure is not.
	let empty = files
		.found(
			"far",
			&["--center", "-500", "0", "500", "--radius-ly", "10"],
		)
		.await?;
	ensure!(empty["peer"] == "far" && empty["result"]["rows"] == json!([]));
	ensure!(empty["result"]["search_complete"] == true, "{empty}");
	let sol = ["--near-system", "Sol"];
	files.fails("denied", &sol, "unauthorized").await?;
	files
		.fails("far", &["--near-system", "Nowhere"], "refused")
		.await?;

	// The other instance still has data, but nothing falls back to it.
	far.child.kill().await?;
	files.fails("far", &sol, "unreachable").await?;
	ensure!(files.found("near", &sol).await?["peer"] == "near");
	drop(near);
	pg.stop().await
}

/// Answers every connection with the same bytes, or holds it open without any.
async fn answering(response: Option<String>) -> Result<(String, JoinHandle<()>)> {
	let listener = TcpListener::bind("127.0.0.1:0").await?;
	let address = listener.local_addr()?.to_string();
	let task = tokio::spawn(async move {
		let mut held = Vec::new();
		while let Ok((mut socket, _)) = listener.accept().await {
			if let Some(response) = &response {
				// Read the whole request, or closing the socket could reset it.
				let mut request = Vec::new();
				while !request.ends_with(b"}}") {
					if socket.read_buf(&mut request).await.unwrap_or(0) == 0 {
						break;
					}
				}
				let _ = socket.write_all(response.as_bytes()).await;
			} else {
				held.push(socket);
			}
		}
	});
	Ok((address, task))
}

fn http(status: &str, body: &str) -> String {
	format!(
		"HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
		body.len()
	)
}

#[tokio::test]
#[ignore = "opens loopback listeners"]
async fn failures_stay_distinct_and_bounded() -> Result<()> {
	let files = Files::new()?;
	let options = ["--center", "0", "0", "0", "--limit", "1"];
	let row = r#"{"name":"Synthetic"}"#;
	let many = format!(
		r#"{{"rows":[{row},{row}],"search_complete":true,"searched_radius_ly":1,"center_ly":[0,0,0],"center_context":null}}"#
	);
	let sample = |rows: &str, center: i32, radius: i32| {
		http(
			"200 OK",
			&format!(
				r#"{{"rows":{rows},"search_complete":true,"searched_radius_ly":{radius},"center_ly":[{center},0,0],"center_context":{{"kind":"explicit_coordinates","center_ly":[{center},0,0]}}}}"#
			),
		)
	};
	let echoed = format!(r#"{{"error":"refused","detail":"bad {READER}"}}"#);
	for (response, expected) in [
		(http("401 Unauthorized", ""), "unauthorized"),
		(http("403 Forbidden", ""), "unauthorized"),
		(http("404 Not Found", ""), "unsupported"),
		(http("429 Too Many Requests", ""), "unavailable: busy"),
		(
			http(
				"503 Service Unavailable",
				r#"{"error":"galaxy_query_timeout"}"#,
			),
			"unavailable: galaxy_query_timeout",
		),
		(
			http("503 Service Unavailable", r#"{"error":"private text"}"#),
			"http_503: response body withheld",
		),
		(http("400 Bad Request", &echoed), "refused: bad [redacted]"),
		(
			"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
				.to_owned(),
			"http_302",
		),
		(http("200 OK", "{}"), "invalid_response"),
		(sample("[{}]",0,1), "invalid body identity"),
		(sample(r#"[{"body_id":1,"system":{"address":"wrong"}}]"#,0,1), "invalid body identity"),
		(sample("[]",1,1), "invalid search center"),
		(sample("[]",0,-1), "invalid search center"),
		(http("200 OK", &many), "more rows than requested"),
		(
			"HTTP/1.1 200 OK\r\nContent-Length: 9999999\r\nConnection: close\r\n\r\n".to_owned(),
			"exceeds the size limit",
		),
		(
			"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{".to_owned(),
			"interrupted",
		),
	] {
		let (address, task) = answering(Some(response)).await?;
		files.configure(&[("fake", &address, "reader")])?;
		files.fails("fake", &options, expected).await?;
		task.abort();
	}

	let (address, task) = answering(None).await?;
	files.configure(&[("silent", &address, "reader")])?;
	let started = Instant::now();
	let mut limited = options.to_vec();
	limited.extend(["--timeout-seconds", "1"]);
	files.fails("silent", &limited, "timeout").await?;
	ensure!(started.elapsed() < Duration::from_secs(6));
	task.abort();
	Ok(())
}
