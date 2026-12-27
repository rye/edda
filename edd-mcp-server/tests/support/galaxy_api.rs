#![allow(dead_code, reason = "each test uses part of this module")]
//! A made-up galaxy in a database of its own, and the real API that reads it.
use super::{
	private_fixture::Archive,
	support::{TemporaryToken, eddington},
};
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	spansh,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
	io::{AsyncBufReadExt, BufReader},
	process::{Child, Command},
};

/// A system with the addresses of its bodies, which contain its own.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "places are near Sol"
)]
pub(crate) fn system(
	name: &str,
	number: u64,
	[x, y, z]: [f64; 3],
	at: &str,
	fields: &Value,
) -> Value {
	let cube = |at: f64, corner: f64| ((at + corner) / 1280.0) as u16;
	let cube = Cube::new(7, [cube(x, 49_985.0), cube(y, 40_985.0), cube(z, 24_105.0)]).unwrap();
	let address = SystemAddress::from_parts(cube, number).unwrap().get();
	let mut system = json!({"id64": address, "name": name, "date": at,
		"coords": {"x": x, "y": y, "z": z}});
	let known = system.as_object_mut().unwrap();
	known.extend(fields.as_object().unwrap().clone());
	for body in system["bodies"].as_array_mut().into_iter().flatten() {
		body["id64"] = json!(address + (body["bodyId"].as_u64().unwrap() << 55));
	}
	system
}

/// A database with these systems and nothing else.
pub(crate) async fn catalog(
	server: &IsolatedPostgres,
	systems: &[Value],
) -> Result<IsolatedDatabase> {
	let database = server.create_database().await?;
	install(&mut database.connect().await?).await?;
	let reports = systems
		.iter()
		.map(|system| spansh::read(system.to_string().as_bytes()))
		.collect::<Result<Vec<_>, _>>()?;
	let mut writer = Writer::new(database.connect().await?).await?;
	writer.reports(reports).await?;
	Ok(database)
}

/// The same with numbers that are equal however they are written, such as 13.00.
pub(crate) fn by_value(value: &Value) -> Value {
	match value {
		Value::Number(number) => json!(number.as_f64()),
		Value::Array(items) => items.iter().map(by_value).collect(),
		Value::Object(fields) => {
			let fields = fields.iter();
			fields
				.map(|(name, value)| (name.clone(), by_value(value)))
				.collect()
		}
		_ => value.clone(),
	}
}

pub(crate) struct Api {
	_child: Child,
	pub base: String,
}

impl Api {
	/// An API that reads the galaxy, for the commander of the archive.
	pub(crate) async fn start(
		archive: &Archive,
		database: &IsolatedDatabase,
		[reader, collector]: [&TemporaryToken; 2],
	) -> Result<Self> {
		let options = database.options();
		let mut child = Command::from(eddington::command("ingest-api"))
			.env("PGHOST", options.get_socket().context("no socket")?)
			.env("PGPORT", options.get_port().to_string())
			.env_remove("PGHOSTADDR")
			.env_remove("PGPASSWORD")
			.args(["--bind", "127.0.0.1:0", "--commander-id", "synthetic"])
			.arg("--data-dir")
			.arg(&archive.path)
			.args(["--collector-id", &archive.collector])
			.arg("--reader-token-file")
			.arg(&reader.0)
			.arg("--token-file")
			.arg(&collector.0)
			.args(["--galaxy-database", database.name(), "--galaxy-user"])
			.arg(options.get_username())
			.arg("--galaxy-allow-privileged-login")
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::piped())
			.kill_on_drop(true)
			.spawn()?;
		let mut lines = BufReader::new(child.stderr.take().context("no stderr")?).lines();
		let base = tokio::time::timeout(Duration::from_secs(20), async {
			while let Some(line) = lines.next_line().await? {
				if let Some(address) = line
					.strip_prefix("Eddington journal prototype listening on ")
					.and_then(|rest| rest.split_whitespace().next())
				{
					return Ok(format!("http://{address}"));
				}
			}
			anyhow::bail!("the API ended before it listened")
		})
		.await??;
		tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
		Ok(Self {
			_child: child,
			base,
		})
	}

	/// Sends a search to the path as an HTTP client does. No body gives null.
	pub(crate) async fn post(
		&self,
		path: &str,
		token: &str,
		request: &Value,
	) -> Result<(StatusCode, Value)> {
		let response = reqwest::Client::new()
			.post(format!("{}{path}", self.base))
			.bearer_auth(token)
			.body(request.to_string())
			.timeout(Duration::from_secs(10))
			.send()
			.await?;
		let status = response.status();
		let body = response.bytes().await?;
		let answer = if body.is_empty() {
			Value::Null
		} else {
			serde_json::from_slice(&body)?
		};
		Ok((status, answer))
	}
}
