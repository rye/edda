use super::*;
use serde_json::json;

fn time(now: &str, seconds: i64) -> String {
	(DateTime::parse_from_rfc3339(now).unwrap() + TimeDelta::seconds(seconds))
		.to_rfc3339_opts(SecondsFormat::Nanos, true)
}
async fn overlay(db: &mut PgConnection, address: u64, x: f64, at: &str) -> Result<()> {
	let data = json!({"name":format!("Overlay {address}"),"coords":[x,0.,0.]});
	let digest = semantic_hash(&data)?;
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES('live','system',$1,$2,$3) ON CONFLICT(world,kind,key) DO UPDATE SET data=excluded.data,provenance=excluded.provenance")
		.bind(address.to_string()).bind(data).bind(json!({"v":[[at,digest,"eddn"]],"x":{}})).execute(db).await?;
	Ok(())
}
#[tokio::test]
#[ignore = "explicit owned PostgreSQL commodity facade/overlay/snapshot proof; 256 MiB/120 seconds"]
async fn existing_commodity_facade_reconciles_geometry_and_current_head() -> Result<()> {
	tokio::time::timeout(std::time::Duration::from_secs(120), proof()).await??;
	Ok(())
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
	let charges = VerifiedCharges {
		measured_at: now.clone(),
		valid_until: time(&now, 60),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	let mut observations = Vec::new();
	for (address, x) in [(1, 0.), (2, 5000.)] {
		let raw = json!({"id64":address,"name":format!("Base {address}"),"date":time(&now,-3600),"coords":{"x":x,"y":0,"z":0},"stations":[{"id":address+100,"name":"Port","updateTime":time(&now,-10),"market":{"updateTime":time(&now,-10),"commodities":[{"name":"Gold","symbol":"gold","supply":10,"buyPrice":100,"sellPrice":90}]}}]});
		let input = crate::tiered::spansh_record(&raw, World::Live, None)?;
		crate::tiered::ingest_index(&mut db, &input.directory, &input.directory_evidence).await?;
		observations.extend(input.commerce);
	}
	ingest(&mut db, &observations, &now, &charges).await?;
	overlay(&mut db, 1, 1000., &time(&now, -20)).await?;
	overlay(&mut db, 2, 1., &time(&now, -20)).await?;
	let q = CommodityQuery {
		commodity: "$Gold_name;".into(),
		center_ly: [0.; 3],
		radius_ly: 10.,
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
	sqlx::query("SELECT set_config('edda.galaxy_layout','tiered-v1',false),set_config('edda.market_ledger',$1,false)")
		.bind(serde_json::to_string(&charges)?).execute(&mut db).await?;
	let response = crate::tiered::find_commodity(&mut db, &q).await?;
	assert_eq!(response["results"][0]["system_address"], "2");
	assert_eq!(response["results"][0]["coords"], json!([1., 0., 0.]));
	assert_eq!(response["results"][0]["commodity"]["buyPrice"], 100);
	assert_eq!(response["results"][0]["system_name"], "Overlay 2");
	assert_eq!(response["results"][0]["provenance"][0]["source"], "spansh");
	let read = crate::tiered::read(
		&mut db,
		SystemKey {
			world: World::Live,
			address: SystemAddress::new(2),
		},
	)
	.await?
	.unwrap();
	assert_eq!(read.position_ly.unwrap().value.x, 1.);
	// Neither this read nor the unchanged EDDN projection moves the baseline cell.
	let retained_x: f64 = sqlx::query_scalar(
		"SELECT x FROM edda_galaxy_v1.system_index WHERE world='live' AND address='2'",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(retained_x, 5000.);
	let mut other = database.connect().await?;
	let boundary = async { overlay(&mut other, 2, 2000., &time(&now, -1)).await };
	let paused = query_boundary(&mut db, World::Live, &q, &charges, boundary).await?;
	assert_eq!(paused.len(), 1);
	assert_eq!(paused[0].position_ly.value.x, 1.);
	assert_eq!(
		crate::tiered::find_commodity(&mut db, &q).await?["results"]
			.as_array()
			.unwrap()
			.as_slice(),
		[] as [Value; 0]
	);
	// Restore a nearer, newer coordinate and supersede stock with observed zero.
	overlay(&mut db, 2, 1., &now).await?;
	let old = observations
		.iter()
		.find_map(|o| match o {
			CommerceObservation::Commodity(o) if o.location.address.get() == 2 => Some(o.clone()),
			_ => None,
		})
		.unwrap();
	let mut newer = old.clone();
	newer.snapshot.observed_at = Some(time(&now, -5));
	newer
		.snapshot
		.value
		.commodities
		.get_mut("gold")
		.unwrap()
		.stock = Some(0);
	ingest(
		&mut db,
		&[
			CommerceObservation::Commodity(newer),
			CommerceObservation::Commodity(old),
		],
		&now,
		&charges,
	)
	.await?;
	assert_eq!(
		crate::tiered::find_commodity(&mut db, &q).await?["results"]
			.as_array()
			.unwrap()
			.as_slice(),
		[] as [Value; 0]
	);
	let mut q_unknown = q.clone();
	q_unknown.commodity = "polonium".into();
	assert_eq!(
		crate::tiered::find_commodity(&mut db, &q_unknown).await?["results"]
			.as_array()
			.unwrap()
			.as_slice(),
		[] as [Value; 0]
	);
	sqlx::query("BEGIN").execute(&mut db).await?;
	assert!(crate::tiered::find_commodity(&mut db, &q).await.is_err());
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"existing_commodity_facade","overlay_into_and_out_of_radius":true,"single_snapshot":true,"newer_zero_no_fallback":true,"commander_query_signature_preserved":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	other.close().await?;
	pg.stop().await?;
	Ok(())
}
