//! Real MCP discovery/calls against an authenticated synthetic local API.
mod support;
use anyhow::{Result, ensure};
use axum::{
	Json, Router,
	extract::State,
	http::{HeaderMap, StatusCode},
	routing::post,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[tokio::test]
async fn galaxy_tool_uses_http_without_catalog_and_preserves_results() -> Result<()> {
	let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
	let app = Router::new().route("/v1/galaxy/find-commodity", post(|State(log):State<Arc<Mutex<Vec<Value>>>>, headers:HeaderMap, Json(query):Json<Value>| async move {
		if headers.get("authorization").and_then(|h|h.to_str().ok()) != Some("Bearer synthetic-galaxy-reader-credential") { return Err(StatusCode::UNAUTHORIZED); }
		if query["commodity"] == "require-context" { return Err(StatusCode::CONFLICT); }
			log.lock().unwrap().push(query.clone());
		Ok(Json(json!({"status":"ok","query":query,"results":[{"commodity":"gold","distance_ly":2,"stock":40,"buy_price":100,"sell_price":90,"age_seconds":60,"observed_at":"2026-10-31T00:00:00Z","provenance":{"source":"fixture"}}],"coverage":{"complete":false}})))
	})).with_state(requests.clone());
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let url = format!("http://{}", listener.local_addr()?);
	let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	let token = support::TemporaryToken::new("synthetic-galaxy-reader-credential")?;
	let mut client = support::Client::start_at(&token.0, &url, None, &[]).await?;
	let tools = client.request("tools/list", json!({})).await?;
	let tool = tools["tools"]
		.as_array()
		.unwrap()
		.iter()
		.find(|t| t["name"] == "find_commodity")
		.unwrap();
	ensure!(
		tool["annotations"]["readOnlyHint"] == true
			&& tool["inputSchema"]["additionalProperties"] == false
	);
	for args in [
		json!({"commodity":"gold","center":[0,0,0]}),
		json!({"commodity":"gold","radius_ly":500,"min_stock":20,"max_age_seconds":60,"include_carriers":false,"limit":4}),
	] {
		let result = client.call("find_commodity", args).await?;
		ensure!(
			result["results"][0]["provenance"]["source"] == "fixture"
				&& result["coverage"]["complete"] == false
		);
	}
	let received = requests.lock().unwrap().clone();
	ensure!(
		received.len() == 2
			&& received[0]["radius_ly"].as_f64() == Some(100.0)
			&& received[0]["limit"] == 20
			&& received[0]["min_stock"] == 1
			&& received[0]["include_carriers"] == true
			&& received[1].get("center").is_none()
	);
	for args in [
		json!({"commodity":"gold","limit":0}),
		json!({"commodity":"gold","radius_ly":-1}),
		json!({"commodity":"gold","unknown":1}),
	] {
		let result = client
			.request(
				"tools/call",
				json!({"name":"find_commodity","arguments":args}),
			)
			.await?;
		ensure!(result["isError"] == true);
	}
	ensure!(requests.lock().unwrap().len() == 2);
	let missing_center = client
		.request(
			"tools/call",
			json!({"name":"find_commodity","arguments":{"commodity":"require-context"}}),
		)
		.await?;
	ensure!(
		missing_center["isError"] == true
			&& missing_center.to_string().contains("center_unavailable")
	);
	client.close().await?;
	let wrong = support::TemporaryToken::new("synthetic-wrong-reader-credential")?;
	let mut client = support::Client::start_at(&wrong.0, &url, None, &[]).await?;
	let result = client
		.request(
			"tools/call",
			json!({"name":"find_commodity","arguments":{"commodity":"gold","center":[0,0,0]}}),
		)
		.await?;
	ensure!(result["isError"] == true && result.to_string().contains("401"));
	client.close().await?;
	task.abort();
	Ok(())
}
