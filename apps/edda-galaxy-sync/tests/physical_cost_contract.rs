//! Lead proof of the diagnostic accounting boundary, not a layout experiment.
use anyhow::{Context, Result, ensure};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, BTreeSet},
	time::Duration,
};
#[path = "tiered_measurement/footprint.rs"]
pub mod footprint;

#[test]
fn physical_cost_vectors_preserve_clocks_raw_witnesses_and_full_unsigned_ids() -> Result<()> {
	use edda_galaxy_contract::{DirectoryEntry, DirectoryEvidence, Fact, SystemAddress, World};
	use sha2::{Digest, Sha256};
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../crates/edda-galaxy-contract/tests/fixtures/directory-physical-cost.json"
	))?;
	ensure!(fixture["world_codes"] == json!({"live":0,"legacy":1,"unknown":2}));
	let mut pairs = BTreeMap::<String, (DirectoryEntry, DirectoryEvidence)>::new();
	for world in [World::Live, World::Legacy, World::Unknown] {
		for vector in fixture["vectors"].as_array().context("vectors")? {
			let raw = vector["raw"].as_str().context("raw")?;
			ensure!(format!("{:x}", Sha256::digest(raw.as_bytes())) == vector["raw_sha256"]);
			let value: Value = serde_json::from_str(raw)?;
			let (entry, evidence) = edda_galaxy::tiered::spansh_directory_with_raw_digest(
				&value,
				world,
				None,
				vector["raw_sha256"].as_str().unwrap(),
			)?;
			ensure!(
				entry.key.world == world
					&& entry.key.address.to_string() == vector["expected"]["address"]
			);
			ensure!(
				json!(evidence.name.observed_at) == vector["expected"]["name_observed_at"]
					&& json!(evidence.position.observed_at)
						== vector["expected"]["position_observed_at"]
			);
			ensure!(
				json!(evidence.source_coordinates.is_some())
					== vector["expected"]["source_coordinates_present"]
			);
			for (field, stamp) in [("name", &evidence.name), ("coords", &evidence.position)] {
				let original = value
					.get("timestamps")
					.and_then(|t| t.get(field))
					.unwrap_or(&value["date"]);
				ensure!(stamp.support.len() == 1);
				let support = stamp.support.first().unwrap();
				ensure!(
					json!(support.original_timestamp) == *original
						&& support.record_sha256 == vector["raw_sha256"]
						&& support.source_path == format!("/{field}")
				);
			}
			if let Some(source) = &evidence.source_coordinates {
				ensure!(source.value == value["coords"]);
			}
			if world == World::Live {
				pairs.insert(vector["id"].as_str().unwrap().into(), (entry, evidence));
			}
		}
	}
	for text in fixture["unsigned_addresses"].as_array().unwrap() {
		let key: SystemAddress = text.as_str().unwrap().parse()?;
		ensure!(key.to_string() == text.as_str().unwrap());
	}
	let (a, ae) = &pairs["regular"];
	let (b, be) = &pairs["equivalent"];
	let mut name = Fact {
		value: a.name.clone(),
		observed_at: ae.name.observed_at.clone(),
		support: ae.name.support.clone(),
	};
	name.reconcile(&Fact {
		value: b.name.clone(),
		observed_at: be.name.observed_at.clone(),
		support: be.name.support.clone(),
	})?;
	ensure!(name.support.len() == 2);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL scoped/per-index allocation helper proof"]
async fn scoped_snapshot_reports_individual_indexes_without_changing_default() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	let monitor = footprint::Monitor::start(root.clone(), pg.data_dir().join("pg_wal"));
	let result = tokio::time::timeout(Duration::from_secs(120), async {
		tokio::select! {
			r = async {
				let database = pg.create_database().await?;
				let mut db = database.connect().await?;
				edda_galaxy::tiered::migrate_tiered(&mut db).await?;
				sqlx::raw_sql("CREATE SCHEMA edda_cost; REVOKE ALL ON SCHEMA edda_cost FROM PUBLIC; CREATE TABLE edda_cost.cost_rows(id bigint PRIMARY KEY, value text NOT NULL); CREATE INDEX cost_rows_value ON edda_cost.cost_rows(value); INSERT INTO edda_cost.cost_rows SELECT i,repeat(md5(i::text),5) FROM generate_series(1,1000) i").execute(&mut db).await?;
				let bytes: i64 = sqlx::query_scalar("SELECT sum(octet_length(value))::bigint FROM edda_cost.cost_rows").fetch_one(&mut db).await?;
				ensure!(bytes <= 2*1024*1024);
				let scoped = footprint::snapshot_scoped(&mut db,&pg,&["edda_cost"]).await?;
				let groups = scoped["relation_allocated_blocks_bytes"].as_object().context("groups")?;
				ensure!(groups.len()==1 && groups.contains_key("edda_cost.cost_rows"));
				let objects = scoped["relation_file_allocated_blocks_bytes"].as_object().context("objects")?;
				for index in ["edda_cost.cost_rows_pkey","edda_cost.cost_rows_value"] {
					ensure!(objects[index]["component"]=="indexes" && objects[index]["allocated_blocks_bytes"].as_u64().context("index bytes")?>0);
				}
				let total = groups.values().map(|v|v.as_object().unwrap().values().map(|v|v.as_u64().unwrap()).sum::<u64>()).sum::<u64>();
				let objects_total = objects.values().map(|v|v["allocated_blocks_bytes"].as_u64().unwrap()).sum::<u64>();
				ensure!(total==objects_total);
				for value in objects.values() {
					ensure!(value["fork_allocated_blocks_bytes"].as_object().unwrap().values().map(|v|v.as_u64().unwrap()).sum::<u64>()==value["allocated_blocks_bytes"].as_u64().unwrap());
				}
				let default=footprint::snapshot(&mut db,&pg).await?;
				ensure!(default.get("relation_file_allocated_blocks_bytes").is_none() && default.get("fixture_schema_scope").is_none());
				ensure!(!default["relation_allocated_blocks_bytes"].as_object().unwrap().contains_key("edda_cost.cost_rows"));
				let equivalent=footprint::snapshot_scoped(&mut db,&pg,&["edda_galaxy_v1","edda_market"]).await?;
				ensure!(equivalent["relation_allocated_blocks_bytes"]==default["relation_allocated_blocks_bytes"] && equivalent["pg_total_relation_fork_lengths"]==default["pg_total_relation_fork_lengths"]);
				ensure!(footprint::snapshot_scoped(&mut db,&pg,&["public"]).await.is_err());
				Ok::<_,anyhow::Error>(json!({"scoped_relation_allocation":groups,"individual_file_allocation":objects,"generated_rows":1000,"generated_value_bytes":bytes,"logical_sizes_not_added":true}))
			} => r,
			_ = monitor.violation() => Err(anyhow::anyhow!("owned helper fixture bound")),
		}
	}).await.context("owned helper fixture timeout")?;
	monitor.check()?;
	let samples = monitor.summary();
	drop(monitor);
	pg.stop().await?;
	drop(pg);
	ensure!(!root.exists(), "owned helper cluster cleanup incomplete");
	let value = json!({"proof":result?,"sampled":samples,"owned_cleanup_confirmed":true,"limits":"sampling is not an absolute transient peak/quota; startup not continuously sampled"});
	ensure!(serde_json::to_vec(&value)?.len() <= 8192);
	println!("{value}");
	Ok(())
}
