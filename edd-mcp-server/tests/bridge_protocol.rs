//! The MCP server as a process: the handshake, its tools, and failures of the API.

#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "support/bridge_check.rs"]
mod bridge_check;
mod support;
use anyhow::{Context, Result, ensure};
use bridge_check::Client;
use serde_json::{Value, json};
use std::{
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	net::{TcpListener, TcpStream},
	task::{JoinHandle, JoinSet},
};

const SECRET: &str = "synthetic-mcp-private-reader-token";
const PRIVATE: &str = "synthetic-private-chat-must-not-leak";
const DEADLINE: Duration = Duration::from_secs(8);
#[derive(Clone)]
enum Mode {
	Normal,
	MalformedTimes,
	Redirect(String),
	OversizedJson,
	OversizedUnframedJson,
	OversizedCompactResult,
}
struct Server {
	url: String,
	requests: Arc<Mutex<Vec<String>>>,
	task: JoinHandle<()>,
}
impl Drop for Server {
	fn drop(&mut self) {
		self.task.abort();
	}
}
impl Server {
	async fn start(mode: Mode) -> Result<Self> {
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let url = format!("http://{}", listener.local_addr()?);
		let requests = Arc::new(Mutex::new(Vec::new()));
		let log = Arc::clone(&requests);
		let task = tokio::spawn(async move {
			let mut clients = JoinSet::new();
			loop {
				tokio::select! {
					accepted = listener.accept() => match accepted {
						Ok((socket, _)) => {let mode = mode.clone();let log = Arc::clone(&log);clients.spawn(async move {let _ = serve(socket, mode, log).await;});}
						Err(_) => break,
					},
					_ = clients.join_next(), if !clients.is_empty() => {},
				}
			}
		});
		Ok(Self {
			url,
			requests,
			task,
		})
	}
	fn requests(&self) -> Vec<String> {
		self.requests.lock().unwrap().clone()
	}
}
async fn json_response(socket: &mut TcpStream, status: &str, value: Value) -> Result<()> {
	let bytes = serde_json::to_vec(&value)?;
	socket
		.write_all(
			format!(
				"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: \
				{}\r\nConnection: close\r\n\r\n",
				bytes.len()
			)
			.as_bytes(),
		)
		.await?;
	socket.write_all(&bytes).await?;
	Ok(())
}
async fn frame(socket: &mut TcpStream, value: Value) -> Result<()> {
	let bytes = format!("event: edda\ndata: {}\n\n", serde_json::to_string(&value)?).into_bytes();
	// Actual network fragmentation exercises the real decoder and rmcp server.
	for part in bytes.chunks(17) {
		socket.write_all(part).await?;
		tokio::task::yield_now().await;
	}
	Ok(())
}
fn event(sequence: u64, kind: &str, payload: &Value, replay: bool) -> Value {
	json!({
		"type":"event",
		"event":{
			"id":format!("synthetic:{sequence}"),
			"sequence":sequence,
			"kind":kind,
			"observed_at":"2026-10-25T00:00:00Z",
			"received_at_unix":100,
			"system_address":"42",
			"payload":payload,
			"replay":replay
		}
	})
}
#[expect(
	clippy::too_many_lines,
	reason = "Fixture keeps the complete protocol trace and its routes together"
)]
async fn serve(mut socket: TcpStream, mode: Mode, log: Arc<Mutex<Vec<String>>>) -> Result<()> {
	let mut bytes = Vec::new();
	tokio::time::timeout(Duration::from_secs(2), async {
		while !bytes.ends_with(b"\r\n\r\n") {
			ensure!(bytes.len() < 8192, "synthetic request header too large");
			bytes.push(socket.read_u8().await?);
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	let headers = std::str::from_utf8(&bytes)?;
	let first = headers.lines().next().context("request line missing")?;
	let mut words = first.split_whitespace();
	let method = words.next().unwrap_or_default();
	let path = words.next().unwrap_or_default();
	log.lock().unwrap().push(format!("{method} {path}"));
	let authorized = headers.lines().any(|line| {
		line.split_once(':').is_some_and(|(key, value)| {
			key.eq_ignore_ascii_case("authorization") && value.trim() == format!("Bearer {SECRET}")
		})
	});
	if !authorized {
		return json_response(
			&mut socket,
			"401 Unauthorized",
			json!({"private_error":PRIVATE,"secret":SECRET}),
		)
		.await;
	}
	ensure!(method == "GET", "maintenance proof attempted a write");
	let url = reqwest::Url::parse(&format!("http://fixture{path}"))?;
	if url.path() == "/v1/commander/events" {
		let types = url
			.query_pairs()
			.find(|(key, _)| key == "types")
			.map_or_default(|(_, v)| v.into_owned());
		socket
			.write_all(
				b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
			)
			.await?;
		if types == "NoReadyTest" {
			frame(
				&mut socket,
				event(41, "NoReadyTest", &json!({"event":"NoReadyTest"}), false),
			)
			.await?;
			return Ok(());
		}
		frame(
			&mut socket,
			json!({
				"type":"ready",
				"schema_version":1,
				"live_only":types!="BadReadyTest",
				"latest_sequence":40
			}),
		)
		.await?;
		match types.as_str() {
			"LagTest" => frame(&mut socket, json!({"type":"lagged","dropped":3})).await?,
			"TimeoutTest" => tokio::time::sleep(Duration::from_millis(1300)).await,
			"OversizedFrameTest" => {
				socket.write_all(&vec![b'x'; 1024 * 1024 + 1]).await?;
			}
			"BadReadyTest" => {}
			_ => {
				for value in [
					event(
						40,
						"Bounty",
						&json!({"event":"Bounty","TotalReward":999_999}),
						false,
					),
					event(
						41,
						"Bounty",
						&json!({"event":"Bounty","TotalReward":777_777}),
						true,
					),
					event(
						41,
						"Bounty",
						&json!({"event":"Bounty","TotalReward":42,"Message":PRIVATE}),
						false,
					),
					event(
						41,
						"Bounty",
						&json!({"event":"Bounty","TotalReward":42}),
						false,
					),
					event(
						42,
						"ReceiveText",
						&json!({"event":"ReceiveText","Message":PRIVATE,"From":PRIVATE}),
						false,
					),
					event(
						43,
						"Touchdown",
						&json!({"event":"Touchdown","Body":"Synthetic 7"}),
						false,
					),
				] {
					frame(&mut socket, value).await?;
				}
			}
		}
		return Ok(());
	}
	if url.path() == "/v1/commander/context" {
		match mode {
			Mode::Redirect(target) => {
				socket.write_all(format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
				return Ok(());
			}
			Mode::OversizedJson => {
				socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1048577\r\nConnection: close\r\n\r\n").await?;
				return Ok(());
			}
			Mode::OversizedUnframedJson => {
				socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n").await?;
				socket.write_all(&vec![b'x'; 1024 * 1024 + 1]).await?;
				return Ok(());
			}
			Mode::OversizedCompactResult => {
				return json_response(
					&mut socket,
					"200 OK",
					json!({
						"confirmed_location":{
							"system_name":"s".repeat(256*1024),
							"private_chat":PRIVATE
						},
						"private_chat":PRIVATE
					}),
				)
				.await;
			}
			Mode::Normal | Mode::MalformedTimes => {}
		}
	}
	let mut value = match url.path() {
		"/v1/commander/construction" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("market_id").map(String::as_str) == Some("4397861635")
					&& params.get("commodity").map(String::as_str) == Some("structuralregulators")
			);
			ensure!(params.get("at_time").map(String::as_str) == Some("2026-10-31T22:46:30Z"));
			json!({
				"schema_version":1,
				"status":"ok",
				"processed_through":"33769",
				"snapshot":{
					"evidence":{"sequence":"33713","observed_at":"2026-10-31T22:46:30Z"},
					"resources":[{"name":"structuralregulators","remaining":535}]
				}
			})
		}
		"/v1/commander/construction/haul" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("market_id").map(String::as_str) == Some("4397861635")
					&& params.get("cargo_capacity").map(String::as_str) == Some("64")
					&& params.get("public_supply").map(String::as_str) == Some("true")
					&& params.get("min_pad").map(String::as_str) == Some("large")
					&& params.get("radius_ly").and_then(|v| v.parse::<f64>().ok()) == Some(40.0)
					&& !params.contains_key("max_arrival_ls")
			);
			json!({
				"status":"ok",
				"market":{"source":"public_market","market_id":"128"},
				"total_units":64,
				"requirements":[{"commodity":"steel","status":"supplied"}]
			})
		}
		"/v1/commander/unsold-data" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("view").map(String::as_str) == Some("lost_systems")
					&& params.get("offset").map(String::as_str) == Some("20")
					&& !params.contains_key("limit")
			);
			let mut reply = json!({
				"schema_version":1,
				"page":{
					"view":"lost_systems",
					"offset":20,
					"total":21,
					"rows":[{"system_address":u64::MAX.to_string()}]
				}
			});
			if params.len() > 2 {
				ensure!(
					params.get("earnings_from").map(String::as_str)
						== Some("2026-12-01T11:00:00+01:00")
				);
				ensure!(
					params.get("earnings_to").map(String::as_str) == Some("2026-12-01T12:00:00Z")
				);
				reply["realized_earnings"] = json!({"credits":800_000,"credits_per_hour":400_000});
			}
			reply
		}
		"/v1/commander/ships" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("view").map(String::as_str) == Some("modules")
					&& params.get("ship_id").map(String::as_str) == Some("7")
					&& !params.contains_key("limit")
			);
			json!({
				"schema_version":1,
				"ship":{"ship_id":"7"},
				"page":{"view":"modules","total":0,"rows":[]}
			})
		}
		"/v1/commander/missions" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("view").map(String::as_str) == Some("ended")
					&& params.get("limit").map(String::as_str) == Some("5")
			);
			json!({
				"schema_version":1,
				"page":{"view":"ended","total":1,"rows":[{"mission_id":u64::MAX.to_string()}]}
			})
		}
		"/v1/commander/vouchers" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("view").map(String::as_str) == Some("lost")
					&& params.get("limit").map(String::as_str) == Some("5")
			);
			json!({
				"schema_version":1,
				"bounties":{"credits":null,"reasons":["uncertain_death"]},
				"page":{
					"view":"lost",
					"total":1,
					"rows":[
						{
							"type":"bounty",
							"faction":"Synthetic",
							"credits":1000,
							"loss_is_certain":false
						}
					]
				}
			})
		}
		"/v1/commander/crime-debts" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("view").map(String::as_str) == Some("crimes")
					&& params.get("limit").map(String::as_str) == Some("5")
			);
			json!({
				"schema_version":1,
				"standing":"may_owe",
				"fines":{"credits":null,"reasons":["start_unknown"]},
				"page":{
					"view":"crimes",
					"total":1,
					"rows":[
						{
							"type":"bounty",
							"name":"Synthetic",
							"crime":"assault",
							"credits":1000,
							"may_be_paid":true
						}
					]
				}
			})
		}
		"/v1/commander/trades" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("from").map(String::as_str) == Some("2026-01-01T00:00:00+01:00")
					&& params.get("limit").map(String::as_str) == Some("5")
					&& !params.contains_key("to")
			);
			json!({
				"schema_version":1,
				"trades":{"sales":{"profit":-20},"reasons":["unreadable_line"]},
				"cargo":{"cost":null},
				"page":{
					"view":"trades",
					"total":1,
					"rows":[{"type":"sale","commodity":"gold","profit":-20,"stolen":false}]
				}
			})
		}
		"/v1/commander/system-survey" => {
			ensure!(url.query().is_none());
			json!({
				"schema_version":1,
				"current_system":{
					"system_address":u64::MAX.to_string(),
					"survey":{"body_count":null,"bodies_found":2}
				}
			})
		}
		"/v1/commander/community-goals" => {
			ensure!(url.query().is_none());
			json!({
				"schema_version":1,
				"joined":[
					{
						"cgid":"726",
						"status":"joined",
						"player_contribution":null,
						"expiry":"2099-01-20T06:00:00Z"
					}
				],
				"ended":[
					{"cgid":"800","status":"rewarded","reward":5_000_000,"end_may_be_missed":false},
					{"cgid":"900","status":"not_listed","reward":null,"end_may_be_missed":true}
				]
			})
		}
		"/v1/commander/powerplay" => {
			ensure!(url.query().is_none());
			json!({
				"schema_version":1,
				"status":"pledged",
				"pledge":{"power":"Synthetic Power","rank":{"value":4},"merits":null},
				"gains":[
					{
						"merits_gained":100,
						"total_merits":1150,
						"difference":-10,
						"system":{"system_address":u64::MAX.to_string()}
					}
				]
			})
		}
		"/v1/commander/profile" => {
			ensure!(url.query().is_none());
			json!({
				"schema_version":1,
				"name":"Synthetic",
				"credits":1500,
				"loan":null,
				"totals":{"time":{"played_seconds":3600},"combat":{"bounties_claimed":null}}
			})
		}
		"/v1/commander/wealth" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(params.len() == 2 && params["offset"] == "2" && params["limit"] == "1");
			json!({
				"schema_version":1,
				"page":{
					"view":"game_starts",
					"offset":2,
					"total":3,
					"next_offset":null,
					"rows":[{"credits":null,"current_wealth":900}]
				}
			})
		}
		"/v1/commander/factions" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(params.len() == 2 && params["offset"] == "0" && params["limit"] == "1");
			json!({
				"schema_version":1,
				"page":{
					"view":"factions",
					"total":1,
					"rows":[{"faction":"Synthetic","reputation":-41.0,"standing":"unfriendly"}]
				}
			})
		}
		"/v1/commander/engineers" => {
			ensure!(url.query().is_none());
			json!({
				"schema_version":1,
				"engineers":[{"name":"Synthetic","progress":"Invited","grade":null}],
				"last_listed":null
			})
		}
		"/v1/commander/ranks" => {
			ensure!(url.query().is_none());
			json!({
				"schema_version":1,
				"ranks":[{"kind":"Combat","rank":4,"name":"Expert","progress_percent":null}],
				"reputation":[{"superpower":"Empire","reputation":-35.25}]
			})
		}
		"/v1/dashboard/galaxy/query-performance" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			let detail = params.get("query_id").map(String::as_str) == Some("-9007199254740993");
			ensure!(detail || params.get("rule").map(String::as_str) == Some("slow_statement"));
			json!({"status":"available","report":{"findings":[],"statements":[
				{
					"query_id":"-9007199254740993",
					"text":"SELECT ? ".repeat(100),
					"plan":{"node":"Seq Scan"}
				}
			]}})
		}
		"/v1/dashboard/galaxy/write-timing" => json!({"status":"available","phases":[
			{
				"source_kind":"eddn",
				"phase":"commit",
				"latest":null,
				"trend":[{"window_end":1,"p99_micros":7}]
			}
		]}),
		"/v1/commander/routes/current" => json!({"status":"active","route":{
			"file_timestamp":"2026-01-01T00:00:00Z",
			"waypoint_count":1,
			"waypoints":[
				{
					"system_address":u64::MAX.to_string(),
					"star_system":"Synthetic destination",
					"star_class":"N"
				}
			]
		}}),
		"/v1/commander/market-snapshots" => {
			json!({
				"snapshots":[
					{
						"snapshot_id":"a".repeat(64),
						"market_id":"18446744073709551615",
						"station_name":"Synthetic Station"
					}
				],
				"total":1
			})
		}
		"/v1/commander/market-snapshots/diff" => {
			let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
			ensure!(
				params.get("market_id").map(String::as_str) == Some("18446744073709551615")
					&& params.get("commodities").map(String::as_str) == Some("platinum")
			);
			json!({
				"status":"compared",
				"market_id":"18446744073709551615",
				"commodities":[
					{
						"name":"platinum",
						"status":"changed",
						"sell_price":{"before":100,"after":123,"change":23}
					}
				],
				"total":1
			})
		}
		path if path.starts_with("/v1/commander/market-snapshots/") => {
			json!({
				"snapshot":{
					"name":"Market.json",
					"content":"{\"MarketID\":18446744073709551615,\"Items\":[{\"Name\":\"platinum\",\"SellPrice\":100}]}"
				},
				"retention":"immutable_market_snapshot"
			})
		}
		"/v1/commander/files/Market.json" => {
			json!({
				"snapshot":{
					"name":"Market.json",
					"content":"{\"MarketID\":18446744073709551615,\"Items\":[{\"Name\":\"platinum\",\"SellPrice\":123},{\"Name\":\"painite\",\"SellPrice\":456}]}"
				},
				"received_at_unix":10
			})
		}
		"/v1/commander/context" => {
			json!({
				"confirmed_location":{
					"system_name":"Synthetic Last Location",
					"system_address":"18446744073709551615",
					"star_pos_ly":[1,-2,3],
					"observed_at":"2001-01-01T00:00:00Z",
					"received_at_unix":100,
					"sequence":40,
					"private_chat":PRIVATE
				},
				"processed_through":40,
				"transport_gap":false,
				"private_chat":PRIVATE
			})
		}
		"/v1/commander/inventory" => {
			json!({"schema_version":2,"materials":{"Raw":{"polonium":12}},"category_complete":{"Raw":true},"observed_at":"2026-10-25T00:00:00Z","observed_at_scope":"latest_inventory_event_across_categories_legacy_field","transport_gap":false,"stale":null,"freshness_policy":null,
                "processed_through":"18446744073709551615","received_through":"18446744073709551615",
                "category_status":{
                	"Raw":{
                		"complete":true,
                		"confidence":"complete_applied_prefix",
                		"evidence":{
                			"version":1,
                			"source":"private_journal",
                			"event_kind":"Materials",
                			"sequence":"18446744073709551615",
                			"observed_at":"2000-01-01T00:00:00Z",
                			"received_at_unix":100,
                			"raw_line":PRIVATE
                		},
                		"source_age_seconds":86400,
                		"source_age_status":"known",
                		"receipt_age_seconds":1,
                		"receipt_age_status":"known",
                		"stale":null,
                		"private_chat":PRIVATE
                	},
                	"UnknownCategory":{"private_chat":PRIVATE}
                },"private_chat":PRIVATE})
		}
		"/v1/commander/body-context" => {
			let evidence = json!({
				"source":"private_journal",
				"event_kind":"SAASignalsFound",
				"sequence":40,
				"observed_at":"2001-01-01T00:00:00Z"
			});
			json!({
				"schema_version":1,
				"system":{"system_address":"42","system_name":"Synthetic","evidence":evidence},
				"current_body":{
					"body_id":7,
					"body_name":"Synthetic 7",
					"basis":"landed",
					"evidence":evidence,
					"dossier":{
						"body_id":7,
						"body_name":"Synthetic 7",
						"scan":{
							"planet_class":"Rocky body",
							"landable":null,
							"evidence":evidence,
							"private_chat":PRIVATE
						},
						"signal_reports":[
							{
								"evidence":evidence,
								"signals":[
									{
										"canonical_type":"$PlanetaryMiningLocation_Name;",
										"display_name":"Planetary mining locations",
										"category":"planetary_mining",
										"count":3,
										"individual_site":PRIVATE
									}
								],
								"truncated":false
							}
						],
						"individual_locations":[PRIVATE]
					}
				},
				"last_scanned_body":null,
				"selected_target":{"status":"unsupported"},
				"journal_coverage":{
					"scope":"current_confirmed_system",
					"bodies_retained":1,
					"max_bodies":128,
					"truncated":false,
					"complete":false
				},
				"public_catalog":{"status":"unavailable"},
				"processed_through":40,
				"transport_gap":false,
				"private_chat":PRIVATE
			})
		}
		"/v1/commander/opportunities" => {
			json!({
				"system_address":"42",
				"opportunities":[
					{
						"id":"body:7",
						"body_id":7,
						"body_name":"Synthetic 7",
						"biological_signals":2,
						"footfall_status":"unknown",
						"private_chat":PRIVATE
					}
				],
				"transport_gap":false,
				"rule_version":1,
				"caveat":"Candidates only",
				"private_chat":PRIVATE
			})
		}
		_ => {
			json_response(
				&mut socket,
				"404 Not Found",
				json!({"private_error":PRIVATE}),
			)
			.await?;
			return Ok(());
		}
	};
	if matches!(mode, Mode::MalformedTimes) {
		value["freshness_policy"] = json!({
			"version":1,
			"basis":"source_observation_age",
			"max_age_seconds":60,
			"private_chat":PRIVATE
		});
		value["stale"] = json!(false);
		if url.path() == "/v1/commander/inventory" {
			value["category_status"]["Raw"]["stale"] = json!(true);
		}
		if url.path() == "/v1/commander/context" {
			value["confirmed_location"]["observed_at"] = json!("invalid-source-time");
			value["confirmed_location"]["observation"] = json!({"version":1,"source":"private_journal","sequence":"40",
                "observed_at":"invalid-source-time","source_age_seconds":0,"source_age_status":"known",
                "received_at_unix":100,"receipt_age_seconds":1,"receipt_age_status":"known","stale":false,"private_chat":PRIVATE});
		}
		if url.path() == "/v1/commander/body-context" {
			value["current_body"]["body_id"] = json!(9_007_199_254_740_993u64);
			value["current_body"]["dossier"]["body_id"] = json!(9_007_199_254_740_993u64);
			value["current_body"]["identity"] = json!({
				"version":1,
				"system_address":"wrong-private-system",
				"body_id":"wrong-private-body",
				"private_chat":PRIVATE
			});
			value["current_body"]["evidence"]["observed_at"] = json!("invalid-source-time");
			value["current_body"]["evidence"]["observation"] = json!({"version":1,"source":"private_journal",
                "sequence":"40","observed_at":"invalid-source-time","source_age_seconds":0,
                "source_age_status":"known","received_at_unix":100,"receipt_age_seconds":1,
                "receipt_age_status":"known","stale":false,"private_chat":PRIVATE});
			value["current_body"]["dossier"]["scan"]["evidence"]["observed_at"] =
				json!("invalid-source-time");
		}
	}
	json_response(&mut socket, "200 OK", value).await
}
fn mcp() -> tokio::process::Command {
	support::eddington::command("mcp").into()
}
async fn call(client: &mut Client, name: &str, args: Value) -> Result<Value> {
	let value = client.call(name, args, DEADLINE).await?;
	ensure!(
		!value.to_string().contains(PRIVATE),
		"private fixture escaped MCP projection"
	);
	Ok(value)
}
fn rejected(value: &Value) -> bool {
	value.get("error").is_some() || value["result"]["isError"] == true
}

#[tokio::test]
async fn malformed_private_source_times_and_large_body_ids_are_normalized_by_the_actual_bridge()
-> Result<()> {
	let server = Server::start(Mode::MalformedTimes).await?;
	let token = support::TemporaryToken::new(SECRET)?;
	let mut client = Client::start(mcp(), &server.url, &token.0, true).await?;
	let context = call(&mut client, "get_commander_context", json!({})).await?;
	ensure!(
		context["confirmed_location"]["observed_at"].is_null()
			&& context["confirmed_location"]["source_time_status"] == "invalid"
			&& context["confirmed_location"]["observation"]["source_age_seconds"].is_null()
			&& context["confirmed_location"]["observation"]["source_age_status"] == "unknown"
			&& context["confirmed_location"]["observation"]["receipt_age_seconds"] == 1
			&& context["confirmed_location"]["observation"]["stale"].is_null()
			&& context["freshness_policy"]
				== json!({"version":1,"basis":"source_observation_age","max_age_seconds":60})
	);
	let body = call(&mut client, "get_body_context", json!({})).await?;
	ensure!(context["stale"].is_null() && body["stale"].is_null());
	ensure!(
		body["current_body"]["evidence"]["observed_at"].is_null()
			&& body["current_body"]["evidence"]["source_time_status"] == "invalid"
			&& body["current_body"]["evidence"]["observation"]["source_age_status"] == "unknown"
			&& body["current_body"]["evidence"]["observation"]["received_at_unix"] == 100
			&& body["current_body"]["evidence"]["observation"]["receipt_age_seconds"] == 1
			&& body["current_body"]["evidence"]["observation"]["stale"].is_null()
			&& body["freshness_policy"] == context["freshness_policy"]
			&& body["current_body"]["dossier"]["scan"]["evidence"]["observed_at"].is_null()
			&& body["current_body"]["dossier"]["scan"]["landable"].is_null()
			&& body["current_body"]["identity"]
				== json!({"version":1,"system_address":"42","body_id":"9007199254740993"})
			&& body["current_body"]["dossier"]["identity"] == body["current_body"]["identity"]
	);
	let inventory = call(&mut client, "get_material_inventory", json!({})).await?;
	ensure!(inventory["freshness_policy"] == context["freshness_policy"]);
	ensure!(inventory["category_status"]["Raw"]["stale"] == true);
	ensure!(inventory["stale"].is_null());
	client.close().await?;
	Ok(())
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture owns the complete protocol trace and its routes"
)]
async fn actual_stdio_handshake_tool_inventory_views_events_and_failures() -> Result<()> {
	let server = Server::start(Mode::Normal).await?;
	let token = support::TemporaryToken::new(SECRET)?;
	let mut client = Client::start(mcp(), &server.url, &token.0, true).await?;
	let discovery = client.result("tools/list", json!({}), DEADLINE).await?;
	bridge_check::validate_discovery(&discovery)?;
	let depot = call(
		&mut client,
		"get_construction_depot",
		json!({
			"market_id":"4397861635",
			"commodity":"structuralregulators",
			"at_time":"2026-10-31T22:46:30Z"
		}),
	)
	.await?;
	ensure!(
		depot["snapshot"]["resources"][0]["remaining"] == 535
			&& depot["snapshot"]["evidence"]["sequence"] == "33713"
	);
	let haul = call(
		&mut client,
		"suggest_construction_haul",
		json!({
			"market_id":"4397861635",
			"cargo_capacity":64,
			"public_supply":true,
			"min_pad":"large",
			"radius_ly":40
		}),
	)
	.await?;
	ensure!(
		haul["market"]["source"] == "public_market"
			&& haul["requirements"][0]["status"] == "supplied"
	);
	let unsold = call(
		&mut client,
		"get_unsold_data",
		json!({"view":"lost_systems","offset":20}),
	)
	.await?;
	ensure!(unsold["page"]["rows"][0]["system_address"] == u64::MAX.to_string());
	ensure!(unsold.get("realized_earnings").is_none());
	let windowed = call(
		&mut client,
		"get_unsold_data",
		json!({"view":"lost_systems","offset":20,
			"earnings_from":"2026-12-01T11:00:00+01:00","earnings_to":"2026-12-01T12:00:00Z"}),
	)
	.await?;
	ensure!(windowed["realized_earnings"]["credits_per_hour"] == 400_000);
	let fitted = call(
		&mut client,
		"get_owned_ships",
		json!({"view":"modules","ship_id":"7"}),
	)
	.await?;
	ensure!(fitted["ship"]["ship_id"] == "7");
	let ended = call(
		&mut client,
		"get_missions",
		json!({"view":"ended","limit":5}),
	)
	.await?;
	ensure!(ended["page"]["rows"][0]["mission_id"] == u64::MAX.to_string());
	let vouchers = call(
		&mut client,
		"get_vouchers",
		json!({"view":"lost","limit":5}),
	)
	.await?;
	ensure!(
		vouchers["page"]["rows"][0]["loss_is_certain"] == false
			&& vouchers["bounties"]["credits"].is_null()
	);
	let debts = call(
		&mut client,
		"get_crime_debts",
		json!({"view":"crimes","limit":5}),
	)
	.await?;
	ensure!(
		debts["standing"] == "may_owe"
			&& debts["fines"]["credits"].is_null()
			&& debts["page"]["rows"][0]["may_be_paid"] == true
	);
	let trades = call(
		&mut client,
		"get_trades",
		json!({"from":"2026-01-01T00:00:00+01:00","limit":5}),
	)
	.await?;
	ensure!(
		trades["trades"]["sales"]["profit"] == -20
			&& trades["cargo"]["cost"].is_null()
			&& trades["page"]["rows"][0]["stolen"] == false
	);
	let survey = call(&mut client, "get_system_survey", json!({})).await?;
	ensure!(
		survey["current_system"]["system_address"] == "18446744073709551615"
			&& survey["current_system"]["survey"]["body_count"].is_null()
	);
	let profile = call(&mut client, "get_commander_profile", json!({})).await?;
	ensure!(
		profile["credits"] == 1500
			&& profile["loan"].is_null()
			&& profile["totals"]["time"]["played_seconds"] == 3600
			&& profile["totals"]["combat"]["bounties_claimed"].is_null()
	);
	let wealth = call(
		&mut client,
		"get_wealth_history",
		json!({"offset":2,"limit":1}),
	)
	.await?;
	ensure!(
		wealth["page"]["rows"][0]["credits"].is_null()
			&& wealth["page"]["rows"][0]["current_wealth"] == 900
	);
	let factions = call(&mut client, "get_faction_reputation", json!({"limit":1})).await?;
	ensure!(factions["page"]["rows"][0]["standing"] == "unfriendly");
	let engineers = call(&mut client, "get_engineers", json!({})).await?;
	ensure!(
		engineers["engineers"][0]["progress"] == "Invited"
			&& engineers["engineers"][0]["grade"].is_null()
			&& engineers["last_listed"].is_null()
	);
	let ranks = call(&mut client, "get_ranks", json!({})).await?;
	ensure!(
		ranks["ranks"][0]["rank"] == 4
			&& ranks["ranks"][0]["name"] == "Expert"
			&& ranks["ranks"][0]["progress_percent"].is_null()
			&& ranks["reputation"][0]["reputation"] == -35.25
	);
	let goals = call(&mut client, "get_community_goals", json!({})).await?;
	ensure!(
		goals["joined"][0]["cgid"] == "726"
			&& goals["joined"][0]["player_contribution"].is_null()
			&& goals["ended"][0]["status"] == "rewarded"
			&& goals["ended"][0]["reward"] == 5_000_000
			&& goals["ended"][1]["end_may_be_missed"] == true
			&& goals["ended"][1]["reward"].is_null()
	);
	let powerplay = call(&mut client, "get_powerplay", json!({})).await?;
	ensure!(
		powerplay["status"] == "pledged"
			&& powerplay["pledge"]["rank"]["value"] == 4
			&& powerplay["pledge"]["merits"].is_null()
			&& powerplay["gains"][0]["difference"] == -10
			&& powerplay["gains"][0]["system"]["system_address"] == "18446744073709551615"
	);
	let listed = call(
		&mut client,
		"get_query_performance",
		json!({"rule":"slow_statement"}),
	)
	.await?;
	let statement = &listed["report"]["statements"][0];
	ensure!(statement["has_plan"] == true && statement.get("plan").is_none());
	let detail = call(
		&mut client,
		"get_query_performance",
		json!({"query_id":"-9007199254740993"}),
	)
	.await?;
	ensure!(detail["report"]["statements"][0]["plan"]["node"] == "Seq Scan");
	let timing = call(&mut client, "get_write_timing", json!({})).await?;
	ensure!(timing["phases"][0]["slowest_24h"]["p99_micros"] == 7);
	ensure!(timing["phases"][0].get("trend").is_none());
	let history = call(
		&mut client,
		"list_market_snapshots",
		json!({"market_id":"18446744073709551615"}),
	)
	.await?;
	ensure!(history["total"] == 1);
	let diff = call(
		&mut client,
		"diff_market_snapshots",
		json!({"market_id":"18446744073709551615","commodities":["platinum"]}),
	)
	.await?;
	ensure!(diff["commodities"][0]["sell_price"]["change"] == 23);
	let old = call(
		&mut client,
		"get_game_file",
		json!({"name":"Market.json","snapshot_id":"a".repeat(64)}),
	)
	.await?;
	ensure!(
		old["retention"] == "immutable_market_snapshot"
			&& old["data"]["Items"][0]["SellPrice"] == 100
	);
	let market = call(
		&mut client,
		"get_game_file",
		json!({"name":"Market.json","limit":1}),
	)
	.await?;
	ensure!(market["data"]["MarketID"].as_u64() == Some(u64::MAX));
	ensure!(
		market["data"]["Items"][0]["Name"] == "platinum"
			&& market["pages"]["Items"]["has_more"] == true
	);
	let current = call(&mut client, "get_current_route", json!({"limit":1})).await?;
	ensure!(current["route"]["waypoints"][0]["system_address"] == "18446744073709551615");
	let neutron = call(&mut client, "find_route_neutron_stars", json!({"limit":1})).await?;
	ensure!(
		neutron["route"]["status"] == "active"
			&& neutron["systems"][0]["system_address"] == "18446744073709551615"
	);
	let unavailable = client
		.request(
			"tools/call",
			json!({"name":"search_bodies","arguments":{"material":"polonium"}}),
			DEADLINE,
		)
		.await?;
	ensure!(rejected(&unavailable) && unavailable.to_string().contains("catalog_unavailable"));
	let context = call(&mut client, "get_commander_context", json!({})).await?;
	ensure!(
		context["confirmed_location"]["system_address"] == "18446744073709551615"
			&& context["confirmed_location"]["observed_at"] == "2001-01-01T00:00:00Z"
			&& context["confirmed_location"]["received_at_unix"] == 100
	);
	let inventory = call(&mut client, "get_material_inventory", json!({})).await?;
	ensure!(inventory["materials"]["Raw"]["polonium"] == 12 && inventory["schema_version"] == 2);
	ensure!(
		inventory["category_status"]["Raw"]["evidence"]["observed_at"] == "2000-01-01T00:00:00Z"
			&& inventory["category_status"]["Raw"]["evidence"]["sequence"]
				== "18446744073709551615"
			&& inventory["category_status"]["Raw"]["source_age_seconds"] == 86400
			&& inventory["category_status"]["Raw"]["receipt_age_seconds"] == 1
			&& inventory["category_status"]["Raw"]["stale"].is_null()
			&& inventory["processed_through"] == "18446744073709551615"
			&& inventory["category_status"]
				.get("UnknownCategory")
				.is_none()
	);
	let body = call(&mut client, "get_body_context", json!({})).await?;
	ensure!(
		body["current_body"]["basis"] == "landed"
			&& body["current_body"]["dossier"]["scan"]["landable"].is_null()
	);
	let signal = &body["current_body"]["dossier"]["signal_reports"][0];
	ensure!(
		signal["signals"][0]["count"] == 3
			&& signal["evidence"]["source"] == "private_journal"
			&& signal["evidence"]["observed_at"] == "2001-01-01T00:00:00Z"
	);
	ensure!(
		body["selected_target"]["status"] == "unsupported"
			&& body["journal_coverage"]["complete"] == false
			&& body["public_catalog"]["status"] == "unavailable"
			&& !body.to_string().contains("individual_locations")
	);
	ensure!(
		call(&mut client, "get_exploration_opportunities", json!({})).await?["opportunities"][0]["footfall_status"]
			== "unknown"
	);
	let events = call(
		&mut client,
		"wait_for_events",
		json!({"types":["Bounty","ReceiveText"],"max_events":2,"timeout_seconds":2}),
	)
	.await?;
	ensure!(
		events["after_sequence"] == 40
			&& events["events"].as_array().unwrap().len() == 2
			&& events["events"][0]["summary"] == "Bounty voucher awarded: 42 credits."
			&& events["events"][1]["summary"] == "Journal event ReceiveText received."
	);
	let started = Instant::now();
	let empty = call(
		&mut client,
		"wait_for_events",
		json!({"types":["TimeoutTest"],"timeout_seconds":1}),
	)
	.await?;
	ensure!(
		empty["events"] == json!([])
			&& empty["stop_reason"] == "deadline"
			&& started.elapsed() < Duration::from_secs(3)
	);
	let lagged = call(
		&mut client,
		"wait_for_events",
		json!({"types":["LagTest"],"timeout_seconds":1}),
	)
	.await?;
	ensure!(lagged["stop_reason"] == "lagged" && lagged["dropped"] == 3);
	let before = server.requests().len();
	for arguments in [
		json!({"types":["Bad kind"],"timeout_seconds":21}),
		json!({"types":[]}),
		json!({"types":["Scan"],"max_events":0}),
		json!({"types":["Scan"],"timeout_seconds":0}),
		json!({"types":["Scan"],"unknown":true}),
	] {
		ensure!(rejected(
			&client
				.request(
					"tools/call",
					json!({"name":"wait_for_events","arguments":arguments}),
					DEADLINE
				)
				.await?
		));
	}
	ensure!(
		server.requests().len() == before,
		"invalid wait reached private HTTP service"
	);
	ensure!(rejected(
		&client
			.request(
				"tools/call",
				json!({"name":"find_farming_sites","arguments":{}}),
				DEADLINE
			)
			.await?
	));
	client.close().await?;
	let wrong = support::TemporaryToken::new("wrong-synthetic-reader-token")?;
	let mut client = Client::start(mcp(), &server.url, &wrong.0, true).await?;
	let failure = client
		.request(
			"tools/call",
			json!({"name":"get_commander_context","arguments":{}}),
			DEADLINE,
		)
		.await?;
	ensure!(
		rejected(&failure)
			&& failure.to_string().contains("401")
			&& !failure.to_string().contains(PRIVATE)
			&& !failure.to_string().contains(SECRET)
	);
	client.close().await?;
	ensure!(
		server
			.requests()
			.iter()
			.all(|line| line.starts_with("GET "))
	);
	Ok(())
}

#[tokio::test]
async fn explicit_read_wait_workflow_is_one_bounded_sanitized_operation() -> Result<()> {
	let server = Server::start(Mode::Normal).await?;
	let token = support::TemporaryToken::new(SECRET)?;
	let report = bridge_check::read_once(mcp(), &server.url, &token.0, true, 1).await?;
	ensure!(
		report["status"] == "passed"
			&& report["tools"] == bridge_check::TOOLS.len()
			&& report["context"]["system_address"] == "18446744073709551615"
			&& report["context"]["location_observed_at"] == "2001-01-01T00:00:00Z"
	);
	ensure!(
		report["wait"]["events"].as_array().unwrap().len() == 1
			&& report["wait"]["events"][0]["kind"] == "Touchdown"
	);
	ensure!(
		!report.to_string().contains(PRIVATE)
			&& !report.to_string().contains(SECRET)
			&& !report.to_string().contains("star_pos_ly")
	);
	let requests = server.requests();
	ensure!(
		requests.len() == 2
			&& requests[0] == "GET /v1/commander/context"
			&& requests[1].starts_with("GET /v1/commander/events?types=")
	);
	ensure!(requests[1].contains(&bridge_check::LIVE_TYPES.join("%2C")));
	// Output is a whitelist with strict text/address/time/event bounds.
	let dirty = json!({
		"confirmed_location":{
			"system_name":format!("\u{1b}{}","a".repeat(5000)),
			"system_address":"not-an-address",
			"observed_at":PRIVATE,
			"raw":PRIVATE
		},
		"processed_through":{},
		"private":PRIVATE
	});
	let output = bridge_check::summary(
		&dirty,
		&json!({
			"events":[
				{
					"kind":"k".repeat(5000),
					"summary":"s".repeat(5000),
					"observed_at":PRIVATE,
					"payload":PRIVATE
				}
			],
			"stop_reason":"deadline",
			"dropped":0
		}),
	)?;
	ensure!(
		output["context"]["system_name"].as_str().unwrap().len() == 128
			&& output["context"]["system_address"].is_null()
			&& output["context"]["location_observed_at"].is_null()
			&& output["wait"]["events"][0]["summary"]
				.as_str()
				.unwrap()
				.len()
				== 512
			&& !output.to_string().contains(PRIVATE)
	);
	ensure!(
		bridge_check::summary(
			&json!({}),
			&json!({"events":vec![json!({});6],"stop_reason":"deadline"})
		)
		.is_err()
	);
	Ok(())
}

#[tokio::test]
async fn redirects_and_body_frame_contract_limits_fail_without_forwarding_secrets() -> Result<()> {
	let target = Server::start(Mode::Normal).await?;
	let token = support::TemporaryToken::new(SECRET)?;
	for (mode, reason) in [
		(Mode::Redirect(format!("{}/leak", target.url)), "307"),
		(Mode::OversizedJson, "limit"),
		(Mode::OversizedUnframedJson, "limit"),
		(Mode::OversizedCompactResult, "limit"),
	] {
		let server = Server::start(mode).await?;
		let mut client = Client::start(mcp(), &server.url, &token.0, true).await?;
		let failure = client
			.request(
				"tools/call",
				json!({"name":"get_commander_context","arguments":{}}),
				DEADLINE,
			)
			.await?;
		ensure!(
			rejected(&failure)
				&& failure.to_string().contains(reason)
				&& !failure.to_string().contains(SECRET)
				&& !failure.to_string().contains(PRIVATE)
		);
		client.close().await?;
	}
	ensure!(
		target.requests().is_empty(),
		"redirect forwarded the private-reader credential"
	);
	let server = Server::start(Mode::Normal).await?;
	let mut client = Client::start(mcp(), &server.url, &token.0, true).await?;
	for (kind, reason) in [
		("BadReadyTest", "contract mismatch"),
		("NoReadyTest", "omitted ready"),
		("OversizedFrameTest", "limit"),
	] {
		let failure = client
			.request(
				"tools/call",
				json!({"name":"wait_for_events","arguments":{"types":[kind],"timeout_seconds":2}}),
				DEADLINE,
			)
			.await?;
		ensure!(rejected(&failure) && failure.to_string().contains(reason));
	}
	client.close().await?;
	Ok(())
}

#[test]
fn live_configuration_rejects_implicit_http_bad_urls_tokens_and_waits() -> Result<()> {
	let token = support::TemporaryToken::new(SECRET)?;
	ensure!(bridge_check::validate_config("https://example.invalid", &token.0, false, 10).is_ok());
	ensure!(bridge_check::validate_config("http://127.0.0.1:8733", &token.0, true, 1).is_ok());
	for url in [
		"http://127.0.0.1:8733",
		"https://user:secret@example.invalid",
		"https://example.invalid?token=secret",
		"https://example.invalid#secret",
		"file:///tmp/secret",
	] {
		ensure!(bridge_check::validate_config(url, &token.0, false, 1).is_err());
	}
	for seconds in [0, 11, u64::MAX] {
		ensure!(
			bridge_check::validate_config("https://example.invalid", &token.0, false, seconds)
				.is_err()
		);
	}
	for value in [
		String::new(),
		"x".repeat(4097),
		"reader\nsecret".into(),
		"reader secret".into(),
	] {
		let bad = support::TemporaryToken::new(&value)?;
		ensure!(
			bridge_check::validate_config("https://example.invalid", &bad.0, false, 1).is_err()
		);
	}
	Ok(())
}
