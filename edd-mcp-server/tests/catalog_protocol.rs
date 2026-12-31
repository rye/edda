//! Explicit read-only proof against prepared public data, independent of live journals.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::Write;
use std::{collections::BTreeMap, fs, path::PathBuf};
mod support;
use support::{Client, TemporaryToken};

#[tokio::test]
#[ignore = "explicit read-only proof; requires retained HIP 76875 v1/v2 extracts and edda-dev reader"]
#[expect(
	clippy::too_many_lines,
	reason = "Each step of this scenario needs the state that the steps before it left"
)]
async fn manual_real_public_catalog() -> Result<()> {
	let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
	let extract =
		root.join(".eddington/regions/hip76875-rust-single-system/extracts/000/systems.jsonl");
	let row: Value = serde_json::from_str(fs::read_to_string(extract)?.trim())?;
	let mut expected = BTreeMap::new();
	for body in row["system"]["bodies"]
		.as_array()
		.context("public body array missing")?
	{
		if body["landable"] == true
			&& let Some(percent) = body["material_percent"]["polonium"].as_f64()
		{
			expected.insert(
				body["name"]
					.as_str()
					.context("body name missing")?
					.to_owned(),
				percent,
			);
		}
	}
	ensure!(
		expected.len() == 4,
		"real proof requires four source-reported Polonium bodies"
	);
	let token = TemporaryToken(
		std::env::temp_dir().join(format!("edd-public-mcp-{}.token", uuid::Uuid::new_v4())),
	);
	let mut options = fs::OpenOptions::new();
	options.write(true).create_new(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600);
	}
	options
		.open(&token.0)?
		.write_all(b"synthetic-unused-public-proof-token")?;
	let mut client = Client::start(&token.0, "edda-dev", "edda_material_reader", &[]).await?;
	let outcome = async {
		let tools = client.request("tools/list", json!({})).await?;
		ensure!(
			tools["tools"]
				.as_array()
				.context("tools missing")?
				.iter()
				.any(|t| t["name"] == "search_bodies"),
			"material tool not discovered"
		);
		let response = client
			.request(
				"tools/call",
				json!({
					"name":"search_bodies",
					"arguments":{
						"material":"polonium",
						"radius_ly":0,
						"center_ly":{"x":103.59375,"y":79,"z":265.15625}
					}
				}),
			)
			.await?;
		ensure!(
			response["isError"] != true,
			"material query failed: {response}"
		);
		let result: Value = serde_json::from_str(
			response["content"][0]["text"]
				.as_str()
				.context("MCP text missing")?,
		)?;
		let mut actual = BTreeMap::new();
		for body in result["results"].as_array().context("results missing")? {
			ensure!(
				body["system_address"] == "1419260217731" && body["distance_ly"] == 0.0,
				"unexpected public system/distance"
			);
			actual.insert(
				body["body_name"]
					.as_str()
					.context("body name missing")?
					.to_owned(),
				body["material_percent"]
					.as_f64()
					.context("material percent missing")?,
			);
		}
		ensure!(
			actual == expected,
			"MCP results differ from independently read public extract"
		);
		let public = client
			.call(
				"get_system",
				json!({"system_address":"1419260217731","limit":2}),
			)
			.await?;
		ensure!(
			public["status"] == "resolved" && public["bodies_have_more"] == true,
			"public system lookup/bounds failed"
		);
		let alias = client
			.call(
				"get_system",
				json!({
					"provider":"edsm",
					"provider_key":"id:214325",
					"limit":2
				}),
			)
			.await?;
		ensure!(
			alias["status"] == "resolved"
				&& alias["alternatives"][0]["system_address"] == "1419260217731",
			"public provider alias lookup failed"
		);
		let candidate = &result["results"][0];
		let body = client
			.call(
				"get_body",
				json!({
					"system_address":"1419260217731",
					"game_body_id":candidate["game_body_id"]
				}),
			)
			.await?;
		ensure!(
			body["body"]["detail_status"] == "retained"
				&& body["body"]["materials"]
					.as_array()
					.context("body materials missing")?
					.iter()
					.any(
						|m| m["key"] == "polonium" && m["percent"] == candidate["material_percent"]
					),
			"public body lookup disagrees with material search"
		);
		let coverage = client
			.call(
				"get_cache_coverage",
				json!({"system_address":"1419260217731","limit":100}),
			)
			.await?;
		ensure!(
			coverage["status"] == "partial"
				&& coverage["source_tiers"]
					.as_array()
					.context("source coverage missing")?
					.len()
					>= 3,
			"coverage tool implied full coverage or omitted source tiers"
		);
		ensure!(
			result["coverage"]["status"] == "partial"
				&& result["center_context"]["kind"] == "explicit_position",
			"coverage/center evidence lost"
		);
		ensure!(
			result["hydration"]["status"] == "unavailable",
			"unsupported hydration implied"
		);
		fs::create_dir_all(root.join(".eddington/results"))?;
		fs::write(
			root.join(".eddington/results/material-mcp-hip76875.json"),
			serde_json::to_vec_pretty(&result)?,
		)?;
		println!(
			"Verified four real source-reported Polonium candidates through MCP; source \
			coverage is partial."
		);
		Ok(())
	}
	.await;
	client.close().await?;
	outcome
}
