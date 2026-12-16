use super::*;
use edda_galaxy_contract::{CommodityQuery, semantic_hash};
use serde_json::json;
use sqlx::Connection;

fn location() -> SystemKey {
	SystemKey {
		world: World::Live,
		address: SystemAddress::new(903_847_364_995),
	}
}
fn companion(at: &str, stock: &Value) -> Value {
	json!({"event":"Market","timestamp":at,"MarketID":4_374_738_435_u64,"StarSystem":"Synthetic Original","StationName":"Synthetic Port","StationType":"Coriolis","Items":[{"Name":"$Gold_name;","Stock":stock,"Demand":2,"BuyPrice":100,"SellPrice":90}]})
}
fn eddn(at: &str, stock: &Value) -> Value {
	json!({"$schemaRef":COMMODITY_SCHEMA,"header":{"gameversion":"4.0.0","uploaderID":"PRIVATE UPLOADER","softwareName":"PRIVATE SOFTWARE","gatewayTimestamp":"9999-01-01T00:00:00Z","Authorization":"PRIVATE HEADER"},"message":{"marketId":4_374_738_435_u64,"systemName":"Synthetic Original","stationName":"Synthetic Port","stationType":"Coriolis","timestamp":at,"commodities":[{"name":"Gold","stock":stock,"demand":2,"buyPrice":100,"sellPrice":90}]}})
}
fn inventory(observations: &[CommerceObservation]) -> &MarketObservation {
	observations
		.iter()
		.find_map(|o| match o {
			CommerceObservation::Commodity(o) => Some(o),
			_ => None,
		})
		.unwrap()
}
const RAW_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
fn source_shapes_nulls_empty_aliases_unsigned_symbols_and_clocks() -> Result<()> {
	for is_eddn in [false, true] {
		let adapt = |raw: &Value| {
			if is_eddn {
				eddn_market(raw, location(), RAW_DIGEST)
			} else {
				companion_market(raw, location(), RAW_DIGEST)
			}
		};
		let mut raw = if is_eddn {
			eddn("2026-11-01T19:13:24+00:00", &json!(0))
		} else {
			companion("2026-11-01T19:13:24+00:00", &json!(0))
		};
		let root = if is_eddn { "message" } else { "" };
		let (list, name, stock, market) = if is_eddn {
			("commodities", "name", "stock", "marketId")
		} else {
			("Items", "Name", "Stock", "MarketID")
		};
		let observations = adapt(&raw)?;
		let o = inventory(&observations);
		assert_eq!(o.snapshot.value.commodities["gold"].stock, Some(0));
		assert_eq!(
			o.snapshot.observed_at.as_deref(),
			Some("2026-11-01T19:13:24.000000000Z")
		);
		let witness = o.snapshot.support.iter().next().unwrap();
		assert_eq!(
			witness.original_timestamp.as_deref(),
			Some("2026-11-01T19:13:24+00:00")
		);
		assert_eq!(witness.record_sha256, RAW_DIGEST);
		assert_eq!(
			witness.record_digest_scope,
			RecordDigestScope::RawRecordBytes
		);
		assert_eq!(
			witness.source_path,
			if is_eddn {
				"/message/commodities"
			} else {
				"/Items"
			}
		);
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object[list][0][stock] = json!(u64::MAX);
		object[market] = json!(u64::MAX.to_string());
		let observations = adapt(&raw)?;
		assert_eq!(inventory(&observations).key.market_id.get(), u64::MAX);
		assert_eq!(
			inventory(&observations).snapshot.value.commodities["gold"].stock,
			Some(u64::MAX)
		);
		for invalid in [
			json!(-1),
			json!(1.5),
			json!("9"),
			json!("18446744073709551616"),
		] {
			let object = if is_eddn { &mut raw[root] } else { &mut raw };
			object[list][0][stock] = invalid;
			assert!(adapt(&raw).is_err());
		}
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object[list][0][stock] = json!(3);
		object[list][0]["supply"] = json!(4);
		assert!(adapt(&raw).is_err());
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object[list][0]["supply"] = json!(3);
		assert_eq!(
			inventory(&adapt(&raw)?).snapshot.value.commodities["gold"].stock,
			Some(3)
		);
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object[list]
			.as_array_mut()
			.unwrap()
			.push(json!({(name):"g-o-l-d"}));
		assert!(adapt(&raw).is_err());
		for absent in [Value::Null, json!([])] {
			let object = if is_eddn { &mut raw[root] } else { &mut raw };
			object[list] = absent.clone();
			let observations = adapt(&raw)?;
			if absent.is_null() {
				assert!(
					observations
						.iter()
						.all(|o| matches!(o, CommerceObservation::Context(_)))
				);
			} else {
				assert!(
					inventory(&observations)
						.snapshot
						.value
						.commodities
						.is_empty()
				);
			}
		}
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object.as_object_mut().unwrap().remove(list);
		assert_eq!(adapt(&raw)?.len(), 1);
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object["timestamp"] = Value::Null;
		let ctx = adapt(&raw)?;
		assert!(
			matches!(&ctx[0],CommerceObservation::Context(c) if c.location.as_ref().unwrap().observed_at.is_none())
		);
		let object = if is_eddn { &mut raw[root] } else { &mut raw };
		object["timestamp"] = json!("invalid");
		assert!(adapt(&raw).is_err());
	}
	Ok(())
}

#[test]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
fn world_location_privacy_and_numeric_extensions() -> Result<()> {
	let mut e = eddn("2026-11-01T00:00:00Z", &json!(1));
	for (version, world) in [
		("CAPI-Live-4", World::Live),
		("3.8", World::Legacy),
		("CAPI-Legacy-3", World::Legacy),
		("unclassified", World::Unknown),
	] {
		e["header"]["gameversion"] = json!(version);
		let key = SystemKey {
			world,
			..location()
		};
		assert_eq!(
			inventory(&eddn_market(&e, key, RAW_DIGEST)?).key.world,
			world
		);
		assert!(
			eddn_market(
				&e,
				SystemKey {
					world: if world == World::Live {
						World::Unknown
					} else {
						World::Live
					},
					..location()
				},
				RAW_DIGEST
			)
			.is_err()
		);
	}
	e["header"]["gameversion"] = Value::Null;
	assert!(eddn_market(&e, location(), RAW_DIGEST).is_err());
	assert_eq!(
		inventory(&eddn_market(
			&e,
			SystemKey {
				world: World::Unknown,
				..location()
			},
			RAW_DIGEST
		)?)
		.key
		.world,
		World::Unknown
	);
	for schema in [
		"https://eddn.edcd.io/schemas/commodity/3/test",
		"https://eddn.edcd.io/schemas/journal/1",
		"",
	] {
		e["$schemaRef"] = json!(schema);
		assert_eq!(
			eddn_market(&e, location(), RAW_DIGEST)?,
			[] as [edda_galaxy_contract::CommerceObservation; 0]
		);
	}
	e = eddn("2026-11-01T00:00:00Z", &json!(1));
	e["$schemaRef"] = json!(format!("{COMMODITY_SCHEMA}#"));
	assert!(eddn_market(&e, location(), RAW_DIGEST).is_ok());
	e["message"] = Value::Null;
	assert!(eddn_market(&e, location(), RAW_DIGEST).is_err());
	let numeric: Value = serde_json::from_str(
		r#"{"exponent":1.234567890123456789e+45,"precision":0.12345678901234567890123456789}"#,
	)?;
	for is_eddn in [false, true] {
		let mut raw = if is_eddn {
			eddn("2026-11-01T00:00:00Z", &json!(1))
		} else {
			companion("2026-11-01T00:00:00Z", &json!(1))
		};
		let object = if is_eddn {
			&mut raw["message"]
		} else {
			&mut raw
		};
		let list = if is_eddn { "commodities" } else { "Items" };
		object["unknownNumeric"] = numeric.clone();
		object[list][0]["unknownNumeric"] = numeric.clone();
		object["CommanderID"] = json!("PRIVATE COMMANDER");
		object["collector_id"] = json!("PRIVATE COLLECTOR");
		object["api_key"] = json!("PRIVATE KEY");
		object[list][0]["nested"] = json!({"token":"PRIVATE TOKEN","preserved":5});
		let parse = |raw: &Value| {
			if is_eddn {
				eddn_market(raw, location(), RAW_DIGEST)
			} else {
				companion_market(raw, location(), RAW_DIGEST)
			}
		};
		let observations = parse(&raw)?;
		assert!(!serde_json::to_string(&observations)?.contains("PRIVATE"));
		let o = inventory(&observations);
		let namespace = if is_eddn {
			"eddn"
		} else {
			"companion-market-json"
		};
		assert_eq!(
			o.snapshot.value.extensions[namespace]["unknownNumeric"],
			numeric
		);
		assert_eq!(
			o.snapshot.value.commodities["gold"].extensions[namespace]["unknownNumeric"],
			numeric
		);
		let encoded = serde_json::to_string(&o.snapshot.value)?;
		assert!(!encoded.contains("Synthetic Port"));
		assert!(!encoded.contains("Synthetic Original"));
		let object = if is_eddn {
			&mut raw["message"]
		} else {
			&mut raw
		};
		object["SystemAddress"] = json!(location().address.to_string());
		assert!(parse(&raw).is_ok());
		let object = if is_eddn {
			&mut raw["message"]
		} else {
			&mut raw
		};
		object["SystemAddress"] = json!(99);
		assert!(parse(&raw).is_err());
		let object = if is_eddn {
			&mut raw["message"]
		} else {
			&mut raw
		};
		object["SystemAddress"] = json!("0903847364995");
		assert!(parse(&raw).is_err());
		assert!(
			if is_eddn {
				eddn_market(&raw, location(), "bad")
			} else {
				companion_market(&raw, location(), "bad")
			}
			.is_err()
		);
	}
	Ok(())
}

#[test]
fn complete_raw_witness_is_not_replaced_by_semantic_serialization() -> Result<()> {
	use sha2::{Digest, Sha256};
	let bytes =
		br#" { "MarketID": 4374738435, "timestamp":"2026-11-01T00:00:00Z", "Items": [] }  "#;
	let raw: Value = serde_json::from_slice(bytes)?;
	let digest = format!("{:x}", Sha256::digest(bytes));
	assert_ne!(digest, semantic_hash(&raw)?);
	let observations = companion_market(&raw, location(), &digest)?;
	for witness in &inventory(&observations).snapshot.support {
		assert_eq!(witness.record_sha256, digest);
		assert_eq!(
			witness.record_digest_scope,
			RecordDigestScope::RawRecordBytes
		);
		assert!(witness.artifact_sha256.is_none());
	}
	Ok(())
}

#[test]
fn malformed_supported_inputs_and_alias_uncertainty_fail_closed() -> Result<()> {
	let mut item = serde_json::from_value::<Map<String, Value>>(json!({"stock":null,"supply":1}))?;
	assert!(quantity(&item, &["stock", "supply"]).is_err());
	item.insert("supply".into(), Value::Null);
	assert_eq!(quantity(&item, &["stock", "supply"])?, None);
	for raw in [
		Value::Null,
		json!([]),
		json!({}),
		json!({"MarketID":"04374738435","Items":[]}),
		json!({"event":"Cargo","MarketID":1,"Items":[]}),
	] {
		assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	}
	let valid = companion("2026-11-01T00:00:00Z", &json!(1));
	assert!(
		companion_market(&valid, location(), "bad")
			.unwrap_err()
			.to_string()
			.contains("invalid source digest")
	);
	let mut raw = valid.clone();
	raw["Items"] = json!({});
	assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	raw = valid.clone();
	raw["Items"] = json!([null]);
	assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	raw = valid.clone();
	raw["StationName"] = json!(5);
	assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	raw = valid.clone();
	raw["Items"][0]["Name"] = json!("$;!!!");
	assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	raw = valid.clone();
	raw["Items"][0]["Demand"] = json!(0);
	raw["Items"][0]["BuyPrice"] = json!(u64::MAX);
	raw["Items"][0]["SellPrice"] = Value::Null;
	let parsed = companion_market(&raw, location(), RAW_DIGEST)?;
	let values = &inventory(&parsed).snapshot.value.commodities["gold"];
	assert_eq!(values.demand, Some(0));
	assert_eq!(values.buy_price, Some(u64::MAX));
	assert_eq!(values.sell_price, None);
	for encoded in ["{bad", r#"{"commanderID":"PRIVATE"}"#] {
		raw = valid.clone();
		raw["unknown"] = json!(encoded);
		assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	}
	raw = valid;
	raw["Items"][0]["unknown"] = json!("x".repeat(MARKET_MAX_SNAPSHOT_BYTES));
	assert!(companion_market(&raw, location(), RAW_DIGEST).is_err());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL three-source adapter/existing facade proof; 256 MiB / 180 seconds"]
async fn adapters_through_existing_commodity_facade() -> Result<()> {
	tokio::time::timeout(std::time::Duration::from_secs(180), proof()).await??;
	Ok(())
}
fn shifted(now: &str, delta: i64) -> String {
	(chrono::DateTime::parse_from_rfc3339(now).unwrap() + chrono::TimeDelta::seconds(delta))
		.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	crate::tiered::migrate_tiered(&mut db).await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut db)
		.await?;
	let relation_bytes = crate::tiered::markets::allocated_bytes(&mut db).await?;
	let cluster_bytes = pg.allocated_footprint_bytes()?;
	let other_bytes = cluster_bytes
		.checked_sub(relation_bytes)
		.context("market relation charge exceeds owned cluster allocation")?;
	let df = std::process::Command::new("df")
		.arg("-Pk")
		.arg(pg.root())
		.output()?;
	ensure!(df.status.success(), "measure owned fixture free space");
	let df = String::from_utf8(df.stdout)?;
	let free_bytes = df
		.lines()
		.nth(1)
		.and_then(|line| line.split_whitespace().nth(3))
		.context("missing df available-block measurement")?
		.parse::<u64>()?
		.checked_mul(1024)
		.context("free space overflow")?;
	// This fixture creates no source/history/staging/backup files. Charge every
	// allocated cluster inode (including WAL/catalogues), subtracting the market
	// relations measured separately. In-flight growth is reserved by the backend.
	let charges = crate::tiered::markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: shifted(&now, 60),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024 + other_bytes),
		free_bytes: Some(free_bytes),
	};
	sqlx::query("SELECT set_config('edda.galaxy_layout','tiered-v1',false),set_config('edda.market_ledger',$1,false)").bind(serde_json::to_string(&charges)?).execute(&mut db).await?;
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/market-reconciliation.json"
	))?;
	let offset = chrono::DateTime::parse_from_rfc3339(&now)?
		- chrono::DateTime::parse_from_rfc3339(fixture["clock"].as_str().unwrap())?;
	let shift = |at: &str| -> Result<String> {
		Ok((chrono::DateTime::parse_from_rfc3339(at)? + offset)
			.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true))
	};
	let q = CommodityQuery {
		commodity: "$Gold_name;".into(),
		center_ly: [0.0; 3],
		radius_ly: 10.0,
		limit: 1,
		min_stock: 1,
		side: edda_domain::query::CommoditySide::Buy,
		min_demand: 1,
		quantity: None,
		max_age_seconds: None,
		include_carriers: true,
		min_pad: None,
		allow_inferred_pads: false,
		max_arrival_ls: None,
	};
	let numeric: Value = serde_json::from_str(
		r#"{"precision":0.12345678901234567890123456789,"exponent":1.234567890123456789e+40}"#,
	)?;
	for case in fixture["cases"].as_array().unwrap() {
		let old_time = shift(case["older"]["at"].as_str().unwrap())?;
		let new_time = shift(case["newer"]["at"].as_str().unwrap())?;
		let spansh = json!({"id64":location().address.to_string(),"name":"Synthetic Original","coords":{"x":0,"y":0,"z":0},"date":old_time,"stations":[{"id":4_374_738_435_u64,"name":"Dump Port","updateTime":old_time,"market":{"updateTime":old_time,"commodities":[{"name":"Gold","supply":5,"demand":2,"buyPrice":100,"sellPrice":90}]}}]});
		let dump = crate::tiered::spansh_record(&spansh, World::Live, None)?;
		crate::tiered::ingest_index(&mut db, &dump.directory, &dump.directory_evidence).await?;
		for newest_source in ["companion", "eddn", "spansh"] {
			sqlx::raw_sql(
				"TRUNCATE edda_market.identity CASCADE; UPDATE edda_market.control SET head_count=0",
			)
			.execute(&mut db)
			.await?;
			let mut c = companion(&new_time, &case["newer"]["stock"]);
			let mut e = eddn(&new_time, &case["newer"]["stock"]);
			c["unknownNumeric"] = numeric.clone();
			c["Items"][0]["unknownNumeric"] = numeric.clone();
			e["message"]["unknownNumeric"] = numeric.clone();
			e["message"]["commodities"][0]["unknownNumeric"] = numeric.clone();
			if case["newer"]["empty"] == true {
				c["Items"] = json!([]);
				e["message"]["commodities"] = json!([]);
			}
			let mut newer_dump = spansh.clone();
			newer_dump["stations"][0]["updateTime"] = json!(new_time);
			newer_dump["stations"][0]["market"]["updateTime"] = json!(new_time);
			newer_dump["stations"][0]["market"]["unknownNumeric"] = numeric.clone();
			newer_dump["stations"][0]["market"]["commodities"][0]["supply"] =
				case["newer"]["stock"].clone();
			if case["newer"]["empty"] == true {
				newer_dump["stations"][0]["market"]["commodities"] = json!([]);
			}
			let newer = match newest_source {
				"companion" => companion_market(&c, location(), RAW_DIGEST)?,
				"eddn" => eddn_market(&e, location(), RAW_DIGEST)?,
				_ => crate::tiered::spansh_record(&newer_dump, World::Live, None)?.commerce,
			};
			let old_c = companion(&old_time, &json!(5));
			let old_e = eddn(&old_time, &json!(5));
			let mut old = dump.commerce.clone();
			old.extend(companion_market(&old_c, location(), &"b".repeat(64))?);
			old.extend(eddn_market(&old_e, location(), &"c".repeat(64))?);
			crate::tiered::markets::ingest(&mut db, &old, &now, &charges).await?;
			let key = MarketKey {
				world: World::Live,
				market_id: SystemAddress::new(4_374_738_435),
			};
			let deduped = crate::tiered::markets::history(&mut db, key, 256).await?;
			assert_eq!(deduped.observations.len(), 1);
			assert_eq!(deduped.observations[0].snapshot.support.len(), 3);
			crate::tiered::markets::ingest(&mut db, &newer, &now, &charges).await?;
			// Check input-to-first-read numeric fidelity before any replay.
			let first = crate::tiered::markets::history(&mut db, key, 256).await?;
			let namespace = match newest_source {
				"companion" => "companion-market-json",
				s => s,
			};
			assert_eq!(
				serde_json::to_string(
					&first.observations[0].snapshot.value.extensions[namespace]["unknownNumeric"]
				)?,
				serde_json::to_string(&numeric)?
			);
			if newest_source != "spansh" && case["newer"]["empty"] != true {
				assert_eq!(
					serde_json::to_string(
						&first.observations[0].snapshot.value.commodities["gold"].extensions
							[namespace]["unknownNumeric"]
					)?,
					serde_json::to_string(&numeric)?
				);
			}
			// Delayed old snapshots and exact new replay cannot reselect old stock.
			crate::tiered::markets::ingest(&mut db, &old, &now, &charges).await?;
			crate::tiered::markets::ingest(&mut db, &newer, &now, &charges).await?;
			let response = crate::tiered::find_commodity(&mut db, &q).await?;
			let hits = response["results"].as_array().unwrap();
			assert_eq!(
				!hits.is_empty(),
				case["expected_positive_result"].as_bool().unwrap(),
				"{} {newest_source}",
				case["name"]
			);
			if !hits.is_empty() {
				assert_eq!(hits[0]["market_id"], "4374738435");
				assert_eq!(hits[0]["stock"], case["expected_stock"]);
				assert_eq!(hits[0]["commodity"]["buyPrice"], 100);
				assert_eq!(hits[0]["timestamp"], new_time);
				let expected_source = match newest_source {
					"companion" => "companion-market-json",
					s => s,
				};
				assert_eq!(hits[0]["provenance"][0]["source"], expected_source);
			}
			let history = crate::tiered::markets::history(
				&mut db,
				MarketKey {
					world: World::Live,
					market_id: SystemAddress::new(4_374_738_435),
				},
				256,
			)
			.await?;
			let winner = history
				.observations
				.iter()
				.find(|o| o.snapshot.observed_at.as_deref() == Some(new_time.as_str()))
				.unwrap();
			let namespace = match newest_source {
				"companion" => "companion-market-json",
				s => s,
			};
			assert_eq!(
				serde_json::to_string(
					&winner.snapshot.value.extensions[namespace]["unknownNumeric"]
				)?,
				serde_json::to_string(&numeric)?
			);
			assert!(!serde_json::to_string(&history.observations)?.contains("PRIVATE"));
			let eviction = crate::tiered::markets::maintain(&mut db, &now, &charges, 0).await?;
			assert_eq!(eviction.evicted_markets, 1);
			crate::tiered::markets::ingest(&mut db, &newer, &now, &charges).await?;
			crate::tiered::markets::ingest(&mut db, &old, &now, &charges).await?;
			assert_eq!(
				crate::tiered::find_commodity(&mut db, &q).await?["results"]
					.as_array()
					.unwrap()
					.as_slice(),
				[] as [Value; 0]
			);
			pg.assert_storage_bound()?;
		}
	}
	println!(
		"M3 existing_facade_three_sources=12 cases initial_relation_bytes={relation_bytes} initial_cluster_bytes={cluster_bytes} measured_free_bytes={free_bytes} final_cluster_allocated_bytes={} final_relation_bytes={}",
		pg.allocated_footprint_bytes()?,
		crate::tiered::markets::allocated_bytes(&mut db).await?
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
