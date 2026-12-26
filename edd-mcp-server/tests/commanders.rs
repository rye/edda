#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
//! Real MCP calls against a synthetic API that has several commanders.
mod support;
use anyhow::Result;
use axum::{
	Json, Router,
	extract::Request,
	http::StatusCode,
	response::{IntoResponse, Response},
	routing::any,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "synthetic-commander-choice-reader";

#[derive(Default)]
struct Api {
	/// Path and query of every request.
	requests: Mutex<Vec<String>>,
}

fn answer(uri: &axum::http::Uri) -> Response {
	let query = uri.query().unwrap_or_default();
	let asked = query
		.split('&')
		.find_map(|part| part.strip_prefix("commander="));
	let refuse = |status, error| (status, Json(json!({"error": error}))).into_response();
	match (uri.path(), asked) {
		("/v1/commanders", None) => Json(json!({"commanders": [
			{"id": "one", "name": "First", "is_available": true},
			{"id": "two", "name": "Second", "is_available": false},
		]}))
		.into_response(),
		("/v1/dashboard/galaxy/write-timing", None) => {
			Json(json!({"status": "available", "phases": []})).into_response()
		}
		(_, None) => refuse(StatusCode::BAD_REQUEST, "commander_required"),
		(_, Some("two")) => refuse(StatusCode::SERVICE_UNAVAILABLE, "commander_unavailable"),
		// As an API answers that ignores the choice.
		(path, Some("ignored")) => Json(json!({"path": path, "schema_version": 2})).into_response(),
		(path, Some(id)) if id == "one" || id == "other" => (
			[("x-eddington-commander", id.to_owned())],
			Json(json!({"path": path, "schema_version": 2})),
		)
			.into_response(),
		_ => refuse(StatusCode::NOT_FOUND, "unknown_commander"),
	}
}

impl Api {
	async fn start() -> Result<(Arc<Self>, String)> {
		let api = Arc::new(Self::default());
		let log = Arc::clone(&api);
		let router = Router::new().fallback(any(async move |request: Request| {
			log.requests.lock().unwrap().push(request.uri().to_string());
			answer(request.uri())
		}));
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let url = format!("http://{}", listener.local_addr()?);
		tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
		Ok((api, url))
	}

	fn last(&self) -> String {
		self.requests.lock().unwrap().last().unwrap().clone()
	}
}

async fn refusal(client: &mut support::Client, tool: &str, arguments: Value) -> Result<String> {
	let call = json!({"name": tool, "arguments": arguments});
	let result = client.request("tools/call", call).await?;
	assert_eq!(result["isError"], true, "{result}");
	Ok(result["content"][0]["text"].as_str().unwrap().to_owned())
}

/// Reads of each kind that the bridge has, with the arguments that they need.
const READS: [(&str, &str); 9] = [
	("get_commander_context", "{}"),
	("get_material_inventory", "{}"),
	("get_missions", "{}"),
	("get_current_route", "{}"),
	("get_game_file", r#"{"name": "Cargo.json"}"#),
	("list_market_snapshots", r#"{"market_id": "7"}"#),
	("diff_market_snapshots", r#"{"market_id": "7"}"#),
	("recent_commander_events", "{}"),
	("galaxy_stations", "{}"),
];

fn arguments(text: &str, commander: Option<&str>) -> Value {
	let mut value: Value = serde_json::from_str(text).unwrap();
	if let Some(commander) = commander {
		value["commander"] = commander.into();
	}
	value
}

#[tokio::test]
async fn a_call_names_its_commander_and_a_result_says_whose_it_is() -> Result<()> {
	let (api, url) = Api::start().await?;
	let token = support::TemporaryToken::new(TOKEN)?;
	let mut client = support::Client::start_at(&token.0, &url, None, &[]).await?;

	let listed = client.call("list_commanders", json!({})).await?;
	assert_eq!(listed["commanders"][1]["name"], "Second");
	assert_eq!(listed["default"], Value::Null);
	client.call("get_write_timing", json!({})).await?;

	for (tool, text) in READS {
		let required = refusal(&mut client, tool, arguments(text, None)).await?;
		assert!(
			required.contains("commander_required"),
			"{tool}: {required}"
		);
		for (id, code) in [
			("two", "commander_unavailable"),
			("three", "unknown_commander"),
		] {
			let refused = refusal(&mut client, tool, arguments(text, Some(id))).await?;
			assert!(refused.contains(code), "{tool}: {refused}");
		}
	}
	for (tool, text) in READS {
		if tool == "recent_commander_events" || tool == "get_game_file" {
			continue; // The synthetic answer has not the shape that they check.
		}
		let ignored = refusal(&mut client, tool, arguments(text, Some("ignored"))).await?;
		assert!(ignored.contains("did not answer for"), "{tool}: {ignored}");
		let result = client.call(tool, arguments(text, Some("one"))).await?;
		assert_eq!(result["commander"], "one", "{tool}: {result}");
		assert!(api.last().contains("commander=one"), "{tool}");
	}
	for tool in ["nearby_eddn_events", "wait_for_events"] {
		let mut fields = arguments("{}", Some("three"));
		if tool == "wait_for_events" {
			fields["types"] = json!(["Docked"]);
		}
		let refused = refusal(&mut client, tool, fields).await?;
		assert!(refused.contains("unknown_commander"), "{tool}: {refused}");
	}
	for wrong in [json!(1), json!("one&two"), json!("")] {
		let call = json!({"name": "get_ranks", "arguments": {"commander": wrong}});
		client.request("tools/call", call).await.unwrap_err();
	}
	client.close().await
}

#[tokio::test]
async fn a_configured_commander_answers_calls_that_name_none() -> Result<()> {
	let (api, url) = Api::start().await?;
	let token = support::TemporaryToken::new(TOKEN)?;
	let mut client =
		support::Client::start_at(&token.0, &url, None, &["--commander", "other"]).await?;
	assert_eq!(
		client.call("list_commanders", json!({})).await?["default"],
		"other"
	);
	client.call("get_write_timing", json!({})).await?;
	let own = client.call("get_ranks", json!({})).await?;
	assert_eq!(own["commander"], "other");
	let named = client
		.call("get_ranks", json!({"commander": "one"}))
		.await?;
	assert_eq!(named["commander"], "one");
	assert_eq!(api.last(), "/v1/commander/ranks?commander=one");
	client.close().await
}
