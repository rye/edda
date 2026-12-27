//! Real MCP discovery/calls against an authenticated synthetic local API.
mod support;
use anyhow::{Result, ensure};
use axum::{
	Json, Router,
	extract::Path,
	http::{HeaderMap, StatusCode, header::AUTHORIZATION},
	routing::post,
};
use serde_json::{Value, json};
const TOKEN: &str = "synthetic-galaxy-reader-credential";

/// Answers like the API: with what it was asked, or with why not.
async fn typed_search(
	Path(kind): Path<String>,
	headers: HeaderMap,
	Json(query): Json<Value>,
) -> (StatusCode, Json<Value>) {
	if headers[AUTHORIZATION] != format!("Bearer {TOKEN}") {
		return (StatusCode::UNAUTHORIZED, Json(json!({})));
	}
	if query.get("center").is_none() && query["filter"]["name_prefix"] == "Sol" {
		return (
			StatusCode::CONFLICT,
			Json(json!({"error": "center_unavailable"})),
		);
	}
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

/// Whether a query has every argument, and every field of those that are objects.
fn has_sent(query: &Value, arguments: &Value) -> bool {
	let has_field = |(name, value): (&String, &Value)| match value.as_object() {
		Some(fields) => fields
			.keys()
			.all(|field| !query[name][field.as_str()].is_null()),
		None => &query[name] == value,
	};
	arguments
		.as_object()
		.is_some_and(|arguments| arguments.iter().all(has_field))
}

/// Tools, the kinds of searches that they send, and arguments.
fn searches() -> Vec<(&'static str, &'static str, Value)> {
	vec![
		("galaxy_systems", "systems", json!({"near_system": "Sol"})),
		(
			"galaxy_systems",
			"systems",
			json!({"center": [1.0, 2.0, 3.0], "filter": {"name_prefix": "Sol", "max_bodies": 5,
				"min_age_hours": 24, "catalog": ["undated", "missing_bodies"]}}),
		),
		(
			"galaxy_bodies",
			"bodies",
			json!({"filter": {"min_value_cr": 1_000_000, "order": "value",
				"signals": [{"name": "stratum", "include_unconfirmed": true}]}}),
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
		(
			"galaxy_carrier_materials",
			"carrier-materials",
			json!({"filter": {"material": "aerogel", "side": "sell"}}),
		),
		("galaxy_changes", "changes", json!({"filter": {"hours": 5}})),
		(
			"galaxy_colonies",
			"colonies",
			json!({"radius_ly": 150.0, "filter": {"weights": {"supplies": 10}, "must_have": ["landable_rocky"]}}),
		),
		(
			"galaxy_opportunities",
			"opportunities",
			json!({"radius_ly": 80.0, "filter": {"support": {"powers": ["aisling_duval"]},
				"oppose": {"factions": ["Example Guild"]}, "kinds": ["conflict"]}}),
		),
		(
			"galaxy_boxel_gaps",
			"boxel-gaps",
			json!({"boxel": "Wregoe BC-D d12-", "limit": 5, "continue_at": "10477373803"}),
		),
		(
			"galaxy_boxel_gaps",
			"boxel-gaps",
			json!({"bounds": {"low_ly": [0.0, 0.0, 0.0], "high_ly": [50.0, 50.0, 50.0]},
				"size_classes": ["c", "d"]}),
		),
		(
			"galaxy_read_systems",
			"read-systems",
			json!({"systems": ["Sol"], "bodies": true}),
		),
		("galaxy_read_station", "read-station", json!({"id": "7"})),
		("galaxy_history", "history", json!({"system": "Sol"})),
		("galaxy_terms", "terms", json!({"vocabulary": "economy"})),
	]
}

#[tokio::test]
async fn typed_searches_reach_their_routes_and_pass_on_refusals() -> Result<()> {
	let app = Router::new().route("/v1/galaxy/search/{kind}", post(typed_search));
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let url = format!("http://{}", listener.local_addr()?);
	let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	let token = support::TemporaryToken::new(TOKEN)?;
	let mut client = support::Client::start_at(&token.0, &url, None, &[]).await?;
	let tools = client.request("tools/list", json!({})).await?;
	for (tool, kind, arguments) in searches() {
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
		ensure!(
			has_sent(&answer["query"], &arguments),
			"{tool} sent {answer}"
		);
	}
	farming(&mut client).await?;
	route(&mut client).await?;
	tour(&mut client).await?;
	refusals(&mut client).await?;
	client.close().await?;
	wrong_credential(&url).await?;
	task.abort();
	Ok(())
}

async fn wrong_credential(url: &str) -> Result<()> {
	let wrong = support::TemporaryToken::new("synthetic-wrong-reader-credential")?;
	let mut client = support::Client::start_at(&wrong.0, url, None, &[]).await?;
	let call = json!({"name": "galaxy_systems", "arguments": {"near_system": "Sol"}});
	let result = client.request("tools/call", call).await?;
	ensure!(result["isError"] == true && result.to_string().contains("401"));
	client.close().await?;
	Ok(())
}

async fn farming(client: &mut support::Client) -> Result<()> {
	let answer = client
		.call(
			"galaxy_materials",
			json!({
				"center": [1.0, 2.0, 3.0], "radius_ly": 60, "limit": 20,
				"filter": {"materials": [{"name": "selenium"}], "farming": true, "farming_order": "distance"}
			}),
		)
		.await?;
	let query = &answer["query"];
	ensure!(answer["kind"] == "materials");
	ensure!(
		query["center"] == json!([1.0, 2.0, 3.0])
			&& query["radius_ly"] == 60.0
			&& query["limit"] == 20
	);
	ensure!(query["filter"]["materials"][0]["name"] == "selenium");
	ensure!(query["filter"]["farming"] == true && query["filter"]["farming_order"] == "distance");
	Ok(())
}

async fn route(client: &mut support::Client) -> Result<()> {
	let request = json!({
		"from_system": "Sol", "to_system": "Achenar",
		"rules": {"jump_range_ly": 40.5, "scoopable_every": 4, "avoid_remnants": false,
			"neutron_boost": true, "white_dwarf_boost": false}
	});
	let answer = client.call("galaxy_route", request.clone()).await?;
	ensure!(
		answer["kind"] == "route" && answer["query"] == request,
		"{answer}"
	);
	// Without a range there is no request at all.
	let call = json!({"name": "galaxy_route", "arguments": {"to_system": "Sol", "rules": {}}});
	let refused = client.request("tools/call", call).await?.to_string();
	ensure!(refused.contains("jump_range_ly"), "{refused}");
	Ok(())
}

async fn tour(client: &mut support::Client) -> Result<()> {
	let request = json!({
		"aim": "payday", "minutes": 90,
		"rules": {"jump_range_ly": 40.5, "avoid_remnants": true, "neutron_boost": false, "white_dwarf_boost": false},
		"stops": [{"address": "10477373803", "pinned": true}], "dropped": ["42"]
	});
	let answer = client.call("galaxy_grand_tour", request.clone()).await?;
	ensure!(
		answer["kind"] == "grand-tour" && answer["query"] == request,
		"{answer}"
	);
	Ok(())
}

async fn refusals(client: &mut support::Client) -> Result<()> {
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
		(
			json!({"filter": {"name_prefix": "Sol"}}),
			"center_unavailable",
			"withheld",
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
	Ok(())
}
