//! Real MCP discovery/calls against an authenticated synthetic local API.
mod support;
use anyhow::{Result, ensure};
use axum::{
	Json, Router,
	extract::{Path, State},
	http::{HeaderMap, StatusCode},
	routing::post,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
async fn exploration_target(
	State(log): State<Arc<Mutex<Vec<Value>>>>,
	headers: HeaderMap,
	Json(query): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
	let credential = headers.get("authorization").and_then(|h| h.to_str().ok());
	if credential != Some("Bearer synthetic-galaxy-reader-credential") {
		return Err(StatusCode::UNAUTHORIZED);
	}
	log.lock().unwrap().push(query);
	Ok(Json(json!({
		"results": [{"system_address": "18446744073709551615", "body_id": "7", "body_name": null,
			"footfall_status": "no_footfall_reported"}],
		"search_complete": true
	})))
}

#[tokio::test]
async fn galaxy_tool_uses_http_without_catalog_and_preserves_results() -> Result<()> {
	let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
	let app = Router::new()
	.route("/v1/galaxy/find-system", post(|State(log):State<Arc<Mutex<Vec<Value>>>>, headers:HeaderMap, Json(query):Json<Value>| async move {
		if headers.get("authorization").and_then(|h|h.to_str().ok()) != Some("Bearer synthetic-galaxy-reader-credential") { return Err(StatusCode::UNAUTHORIZED); }
		if query["name_prefix"] == "require-context" { return Err(StatusCode::CONFLICT); }
		log.lock().unwrap().push(query);
		Ok(Json(json!({"results":[{"system_address":"18446744073709551615","population":null}],"searched_radius_ly":40.5,"search_complete":false})))
	}))
	.route("/v1/galaxy/find-exploration-target", post(exploration_target))
	.with_state(requests.clone());
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let url = format!("http://{}", listener.local_addr()?);
	let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	let token = support::TemporaryToken::new("synthetic-galaxy-reader-credential")?;
	let mut client = support::Client::start_at(&token.0, &url, None, &[]).await?;
	let tools = client.request("tools/list", json!({})).await?;
	let missing_center = client
		.request(
			"tools/call",
			json!({"name":"find_system","arguments":{"name_prefix":"require-context"}}),
		)
		.await?;
	ensure!(
		missing_center["isError"] == true
			&& missing_center.to_string().contains("center_unavailable")
	);
	verify_system_tool(&mut client, &tools, &requests).await?;
	verify_exploration_tool(&mut client, &tools, &requests).await?;
	client.close().await?;
	let wrong = support::TemporaryToken::new("synthetic-wrong-reader-credential")?;
	let mut client = support::Client::start_at(&wrong.0, &url, None, &[]).await?;
	let result = client
		.request(
			"tools/call",
			json!({"name":"find_system","arguments":{"center":[0,0,0]}}),
		)
		.await?;
	ensure!(result["isError"] == true && result.to_string().contains("401"));
	client.close().await?;
	task.abort();
	Ok(())
}

async fn verify_system_tool(
	client: &mut support::Client,
	tools: &Value,
	requests: &Mutex<Vec<Value>>,
) -> Result<()> {
	let tool = tools["tools"]
		.as_array()
		.unwrap()
		.iter()
		.find(|t| t["name"] == "find_system")
		.unwrap();
	ensure!(tool["annotations"]["readOnlyHint"] == true);
	let schema = &tool["inputSchema"];
	ensure!(schema["additionalProperties"] == false && schema.get("required").is_none());
	ensure!(
		schema["properties"]["star_classes"]["items"]["enum"]
			== json!(edda_domain::query::STAR_CLASSES)
	);
	for field in [
		"name_prefix",
		"max_population",
		"min_age_seconds",
		"radius_ly",
	] {
		ensure!(schema["properties"][field]["description"].is_string());
	}
	let result = client
		.call(
			"find_system",
			json!({"star_classes":["N"],"max_population":0}),
		)
		.await?;
	ensure!(result["results"][0]["system_address"] == "18446744073709551615");
	ensure!(result["results"][0]["population"].is_null());
	ensure!(result["search_complete"] == false && result["searched_radius_ly"] == 40.5);
	client
		.call("find_system", json!({"name_prefix":"Sol"}))
		.await?;
	let sent = requests.lock().unwrap()[..].to_vec();
	ensure!(
		sent == [
			json!({"star_classes":["N"],"max_population":0,"limit":20}),
			json!({"name_prefix":"Sol","limit":20}),
		],
		"omitted cutoffs, center and radius stay omitted: {sent:?}"
	);
	for invalid in [
		json!({"star_classes":["N0"]}),
		json!({"min_bodies":2,"max_bodies":1}),
	] {
		let refused = client
			.request(
				"tools/call",
				json!({"name":"find_system","arguments":invalid}),
			)
			.await?;
		ensure!(refused["isError"] == true && refused.to_string().contains("invalid_system_query"));
	}
	ensure!(requests.lock().unwrap().len() == 2);
	Ok(())
}

async fn verify_exploration_tool(
	client: &mut support::Client,
	tools: &Value,
	requests: &Mutex<Vec<Value>>,
) -> Result<()> {
	const TOOL: &str = "find_exploration_target";
	let tool = tools["tools"]
		.as_array()
		.unwrap()
		.iter()
		.find(|t| t["name"] == TOOL)
		.unwrap();
	ensure!(tool["annotations"]["readOnlyHint"] == true);
	let description = tool["description"].as_str().unwrap();
	ensure!(description.contains("no footfall reported") && !description.contains("unvisited"));
	let schema = &tool["inputSchema"];
	ensure!(schema["additionalProperties"] == false && schema["required"] == json!(["kind"]));
	let genera = schema["properties"]["genus"]["enum"].as_array().unwrap();
	ensure!(genera.len() == edda_domain::query::GENERA.len() + 1);
	ensure!(genera.contains(&json!("Stratum")) && genera.contains(&Value::Null));
	ensure!(
		schema["properties"]["atmosphere"]["enum"]
			.as_array()
			.unwrap()
			.contains(&json!("thin ammonia"))
	);
	let result = client.call(TOOL, json!({"kind":"first_footfall"})).await?;
	ensure!(result["results"][0]["system_address"] == "18446744073709551615");
	ensure!(result["results"][0]["body_name"].is_null());
	ensure!(result["search_complete"] == true);
	client
		.call(TOOL, json!({"kind":"biology","genus":"Stratum","limit":5}))
		.await?;
	let sent = requests.lock().unwrap()[2..].to_vec();
	ensure!(
		sent == [
			json!({"kind":"first_footfall","sort":"distance","landable_only":false,
				"include_unconfirmed":false,"radius_ly":100.0,"limit":20}),
			json!({"kind":"biology","genus":"Stratum","sort":"distance","landable_only":false,
				"include_unconfirmed":false,"radius_ly":100.0,"limit":5}),
		],
		"omitted cutoffs and center stay omitted: {sent:?}"
	);
	for invalid in [
		json!({"kind":"biology","genus":"Strattum"}),
		json!({"kind":"first_footfall","min_value":1}),
	] {
		let refused = client
			.request("tools/call", json!({"name":TOOL,"arguments":invalid}))
			.await?;
		ensure!(refused["isError"] == true);
		ensure!(refused.to_string().contains("invalid_exploration_query"));
	}
	ensure!(requests.lock().unwrap().len() == 4);
	Ok(())
}

/// Answers like the API: with what it was asked, or with why not.
async fn typed_search(
	Path(kind): Path<String>,
	Json(query): Json<Value>,
) -> (StatusCode, Json<Value>) {
	if query["filter"]["governments"][0] == "tea party" {
		return (
			StatusCode::BAD_REQUEST,
			Json(json!({"error": "refused", "detail": "known are anarchy, democracy"})),
		);
	}
	if query["near_system"] == "Nowhere" {
		return (
			StatusCode::BAD_REQUEST,
			Json(json!({"error": "another", "detail": "private text"})),
		);
	}
	(StatusCode::OK, Json(json!({"kind": kind, "query": query})))
}

#[tokio::test]
async fn typed_searches_reach_their_routes_and_pass_on_refusals() -> Result<()> {
	let app = Router::new().route("/v1/galaxy/search/{kind}", post(typed_search));
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let url = format!("http://{}", listener.local_addr()?);
	let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	let token = support::TemporaryToken::new("synthetic-galaxy-reader-credential")?;
	let mut client = support::Client::start_at(&token.0, &url, None, &[]).await?;
	let tools = client.request("tools/list", json!({})).await?;
	for (tool, kind, arguments) in [
		("galaxy_systems", "systems", json!({"near_system": "Sol"})),
		(
			"galaxy_bodies",
			"bodies",
			json!({"filter": {"landable": true}}),
		),
		("galaxy_stations", "stations", json!({})),
		(
			"galaxy_markets",
			"markets",
			json!({"filter": {"commodity": "gold"}}),
		),
		("galaxy_trades", "trades", json!({})),
		(
			"galaxy_hotspots",
			"hotspots",
			json!({"filter": {"mineral": "platinum"}}),
		),
		(
			"galaxy_materials",
			"materials",
			json!({"filter": {"materials": [{"name": "iron"}]}}),
		),
		("galaxy_changes", "changes", json!({"filter": {"hours": 5}})),
		(
			"galaxy_read_systems",
			"read-systems",
			json!({"systems": ["Sol"], "bodies": true}),
		),
		("galaxy_read_station", "read-station", json!({"id": "7"})),
		("galaxy_history", "history", json!({"system": "Sol"})),
		("galaxy_terms", "terms", json!({"vocabulary": "economy"})),
	] {
		let listed = tools["tools"]
			.as_array()
			.unwrap()
			.iter()
			.find(|listed| listed["name"] == tool)
			.unwrap();
		ensure!(listed["annotations"]["readOnlyHint"] == true, "{tool}");
		ensure!(
			listed["inputSchema"]["additionalProperties"] == false,
			"{tool}"
		);
		let answer = client.call(tool, arguments.clone()).await?;
		ensure!(answer["kind"] == kind, "{tool}: {answer}");
		for (name, value) in arguments.as_object().unwrap() {
			let sent = &answer["query"][name];
			let matches = match value.as_object() {
				Some(fields) => fields
					.keys()
					.all(|field| sent.get(field).is_some_and(|sent| !sent.is_null())),
				None => sent == value,
			};
			ensure!(matches, "{tool} sent {answer}");
		}
	}
	for (arguments, expected, hidden) in [
		(
			json!({"filter": {"governments": ["tea party"]}}),
			"refused: known are anarchy",
			"withheld",
		),
		(
			json!({"near_system": "Nowhere"}),
			"withheld",
			"private text",
		),
	] {
		let result = client
			.request(
				"tools/call",
				json!({"name": "galaxy_systems", "arguments": arguments}),
			)
			.await?;
		let text = result.to_string();
		ensure!(
			result["isError"] == true && text.contains(expected),
			"{text}"
		);
		ensure!(!text.contains(hidden), "{text}");
	}
	client.close().await?;
	task.abort();
	Ok(())
}
