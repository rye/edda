#![cfg(unix)]
//! Asks the real API, the dashboard's route and the real MCP server the same
//! search in a made-up galaxy. All three must give the same answer, and it must be
//! the right one. The systems, stations and journals here are synthetic: they say
//! nothing about places in the game.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "search_parity/brokers.rs"]
mod brokers;
#[path = "search_parity/farming.rs"]
mod farming;
#[path = "support/galaxy_api.rs"]
mod galaxy_api;
#[path = "search_parity/hotspots.rs"]
mod hotspots;
#[path = "../../edd-private-journal/tests/support/mod.rs"]
mod private_fixture;
mod support;
use anyhow::{Context, Result};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use galaxy_api::{Api, catalog};
use private_fixture::{Archive, Temp, record};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Client, TemporaryToken};

const READER: &str = "synthetic-parity-reader-token";
const COLLECTOR: &str = "synthetic-parity-collector-token";
const AT: &str = "2026-12-01T09:00:00Z";
const AGES: [&str; 3] = ["age_hours", "receipt_age_seconds", "source_age_seconds"];
const API: &str = "/v1/galaxy/search";
const DASHBOARD: &str = "/v1/dashboard/search/galaxy";

/// A galaxy that several commanders can ask.
struct Galaxy {
	database: IsolatedDatabase,
	server: IsolatedPostgres,
	temp: Temp,
	tokens: [TemporaryToken; 2],
}

impl Galaxy {
	async fn new(systems: &[Value]) -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		Ok(Self {
			database: catalog(&server, systems).await?,
			server,
			temp: Temp::new("parity")?,
			tokens: [
				TemporaryToken::new(READER)?,
				TemporaryToken::new(COLLECTOR)?,
			],
		})
	}

	/// The API and MCP server of a commander with these journal events.
	async fn open(&self, name: &str, journal: &[Value]) -> Result<Access> {
		let archive = Archive::new(&self.temp.0, name, "synthetic-collector", name)?;
		let records: Vec<_> = (1..)
			.zip(journal)
			.map(|(sequence, event)| record(sequence, event.clone()))
			.collect();
		if !records.is_empty() {
			archive.batch(&records)?;
		}
		let api = Api::start(&archive, &self.database, self.tokens.each_ref()).await?;
		let mcp = Client::start_at(&self.tokens[0].0, &api.base, None, &[]).await?;
		Ok(Access { mcp, api })
	}

	async fn close(mut self, access: impl IntoIterator<Item = Access>) -> Result<()> {
		for one in access {
			one.mcp.close().await?;
		}
		self.server.stop().await
	}
}

struct Access {
	mcp: Client,
	api: Api,
}

impl Access {
	/// The one answer of the API, the dashboard's route and the MCP tool.
	async fn ask(&mut self, kind: &str, request: &Value) -> Result<Value> {
		let (status, api) = self
			.api
			.post(&format!("{API}/{kind}"), READER, request)
			.await?;
		assert_eq!(status, StatusCode::OK, "{api}");
		let (status, dashboard) = self
			.api
			.post(&format!("{DASHBOARD}/{kind}"), READER, request)
			.await?;
		assert_eq!(status, StatusCode::OK, "{dashboard}");
		let mut mcp = self
			.mcp
			.call(&format!("galaxy_{kind}"), request.clone())
			.await?;
		let fields = mcp.as_object_mut().context("not an object")?;
		// The API names the commander in a header instead.
		assert_eq!(fields.remove("commander"), Some(json!("synthetic")));
		let answer = without_ages(&api);
		assert_eq!(without_ages(&dashboard), answer, "dashboard, {request}");
		assert_eq!(without_ages(&mcp), answer, "MCP, {request}");
		Ok(api)
	}

	/// The search is refused everywhere, for the same reason.
	async fn refused(&mut self, kind: &str, request: &Value, reason: &str) -> Result<()> {
		for path in [API, DASHBOARD] {
			let (status, answer) = self
				.api
				.post(&format!("{path}/{kind}"), READER, request)
				.await?;
			assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {answer}");
			assert!(answer.to_string().contains(reason), "{path}: {answer}");
		}
		let call = json!({"name": format!("galaxy_{kind}"), "arguments": request});
		// Arguments that do not fit the tool are a protocol error.
		let refusal = match self.mcp.request("tools/call", call).await {
			Ok(result) => {
				assert_eq!(result["isError"], true, "{result}");
				result.to_string()
			}
			Err(error) => error.to_string(),
		};
		assert!(refusal.contains(reason), "{refusal}");
		Ok(())
	}

	/// Nothing is said to a client with another token.
	async fn unauthorized(&self, kind: &str, request: &Value) -> Result<()> {
		for path in [API, DASHBOARD] {
			for token in ["another-token-that-is-wrong", COLLECTOR] {
				let (status, answer) = self
					.api
					.post(&format!("{path}/{kind}"), token, request)
					.await?;
				assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
				assert!(answer.is_null(), "{path}: {answer}");
			}
		}
		Ok(())
	}
}

/// The answer without ages, which differ a moment later. The times that they come
/// from stay.
fn without_ages(answer: &Value) -> Value {
	match answer {
		Value::Array(items) => items.iter().map(without_ages).collect(),
		Value::Object(fields) => fields
			.iter()
			.filter(|(name, _)| !AGES.contains(&name.as_str()))
			.map(|(name, value)| (name.clone(), without_ages(value)))
			.collect(),
		_ => answer.clone(),
	}
}

fn system(name: &str, number: u64, at: [f64; 3], fields: &Value) -> Value {
	galaxy_api::system(name, number, at, AT, fields)
}

/// One field of every row.
fn each<'a>(rows: &'a Value, pointer: &str) -> Vec<&'a Value> {
	rows.as_array()
		.unwrap()
		.iter()
		.map(|row| row.pointer(pointer).unwrap_or(&Value::Null))
		.collect()
}
