use super::*;
fn fixture() -> Result<Value> {
	Ok(serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/legacy-atomic-market.json"
	))?)
}
#[test]
fn retained_atomic_stamp_is_field_specific_and_not_original_raw_proof() -> Result<()> {
	let f = fixture()?;
	let key: MarketKey = serde_json::from_value(f["key"].clone())?;
	let market = decode(key, &f["data"], &f["provenance"])?.unwrap();
	assert_eq!(market.key(), key);
	assert_eq!(market.value(), &f["data"]["market"]);
	assert_eq!(market.observed_at(), f["expected"]["observed_at"].as_str());
	assert_eq!(
		market.stamp().observation_hash,
		f["expected"]["observation_hash"]
	);
	assert_eq!(market.stamp().source, f["expected"]["source"]);
	assert_eq!(
		market.field_seal(),
		f["expected"]["field_seal"].as_str().unwrap()
	);
	assert_eq!(
		market.value()["commodities"]["gold"]["stock"],
		f["expected"]["stock"]
	);
	let mut changed = f["data"].clone();
	changed["name"] = json!("Another current name");
	changed["position"] = json!({"system":"Other now","systemAddress":"2"});
	let other = decode(key, &changed, &f["provenance"])?.unwrap();
	assert_eq!(market.field_seal(), other.field_seal());
	let mut legacy = key;
	legacy.world = World::Legacy;
	assert_ne!(
		market.field_seal(),
		decode(legacy, &f["data"], &f["provenance"])?
			.unwrap()
			.field_seal()
	);
	Ok(())
}
#[test]
fn atomic_unknown_empty_null_and_malformed_provenance_preserve_uncertainty() -> Result<()> {
	let f = fixture()?;
	let key: MarketKey = serde_json::from_value(f["key"].clone())?;
	let mut data = f["data"].clone();
	data["market"]["commodities"] = json!({});
	assert_eq!(
		decode(key, &data, &f["provenance"])?.unwrap().value()["commodities"],
		json!({})
	);
	let mut p = f["provenance"].clone();
	p["v"][1][0] = json!(UNKNOWN_CLOCK);
	let unknown = decode(key, &data, &p)?.unwrap();
	assert!(unknown.observed_at().is_none());
	assert_eq!(unknown.stamp().clock, UNKNOWN_CLOCK);
	data["market"] = Value::Null;
	assert!(decode(key, &data, &f["provenance"])?.is_none());
	let mut p = f["provenance"].clone();
	p["x"]["market"] = json!(99);
	assert!(decode(key, &f["data"], &p).is_err());
	let mut p = f["provenance"].clone();
	p["v"]
		.as_array_mut()
		.unwrap()
		.push(json!(["unused", "unused", "unused"]));
	assert!(decode(key, &f["data"], &p).is_err());
	let mut p = f["provenance"].clone();
	p["v"][1][1] = json!("not-a-legacy-hash");
	assert!(decode(key, &f["data"], &p).is_err());
	Ok(())
}
use crate::test_footprint as footprint;
use std::time::Duration;
async fn request(db: &mut PgConnection, key: MarketKey) -> Result<Option<AtomicMarket>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut *tx)
		.await?;
	let result = read_atomic(&mut tx, key).await;
	tx.rollback().await?;
	result
}
#[tokio::test]
#[ignore = "exact owned atomic-market snapshot proof; <=8 synthetic records/2MiB, 256MiB/120s"]
async fn retained_atomic_market_snapshot_clock_and_world_separation() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=edda_test_support::IsolatedPostgres::start().await?;
		let monitor=footprint::Monitor::start(pg.root().into(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=proof(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
		println!("{}",json!({"proof":"legacy_atomic_market_read","cluster":monitor.summary(),"passed":result.is_ok()}));
		drop(monitor);pg.stop().await?;result
	}).await??;
	Ok(())
}
async fn proof(pg: &edda_test_support::IsolatedPostgres) -> Result<()> {
	let database = pg.create_database().await?;
	let mut writer = database.connect().await?;
	let mut reader = database.connect().await?;
	migrate_tiered(&mut writer).await?;
	let key = MarketKey {
		world: World::Live,
		market_id: SystemAddress::new(u64::MAX),
	};
	assert!(request(&mut reader, key).await?.is_none());
	let system = json!({"id64":1,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01T00:00:00Z","stations":[{"id":u64::MAX,"name":"Synthetïc Port","updateTime":"2026-11-01T00:00:00Z","market":{"updateTime":"2026-10-18T00:00:00Z","commodities":[{"name":"Gold","supply":7}]}}]});
	encoded_bytes(&system, 2 * 1024 * 1024)?;
	crate::ingest_spansh_chunk(&mut writer, &[system], "atomic-old").await?;
	let (row_bytes, provenance_bytes):(i32,i32)=sqlx::query_as("SELECT octet_length(convert_to(data::text,'UTF8')),octet_length(convert_to(provenance::text,'UTF8')) FROM edda_galaxy.entity WHERE world='live' AND kind='station'").fetch_one(&mut writer).await?;
	for (r, p, valid) in [
		(row_bytes, provenance_bytes, true),
		(row_bytes - 1, provenance_bytes, false),
		(row_bytes, provenance_bytes - 1, false),
	] {
		let mut tx = reader.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.execute(&mut *tx)
			.await?;
		let result = read_limited(&mut tx, key, r, p).await;
		assert_eq!(result.is_ok(), valid);
		tx.rollback().await?;
	}
	let mut old = reader.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut *old)
		.await?;
	let retained = read_atomic(&mut old, key).await?.unwrap();
	assert_eq!(
		retained.observed_at(),
		Some("2026-10-18T00:00:00.000000000Z")
	);
	assert_eq!(retained.value()["commodities"]["gold"]["stock"], 7);
	let evidence:String=sqlx::query_scalar("SELECT to_char(observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS') FROM edda_galaxy.evidence WHERE hash=$1").bind(&retained.stamp().observation_hash).fetch_one(&mut writer).await?;
	assert_eq!(evidence, "2026-11-01T00:00:00");
	let changed = json!({"id64":1,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":"2026-11-02T00:00:00Z","stations":[{"id":u64::MAX,"name":"New label","updateTime":"2026-11-02T00:00:00Z"}]});
	crate::ingest_spansh_chunk(&mut writer, &[changed], "unrelated-new").await?;
	let unchanged = request(&mut writer, key).await?.unwrap();
	assert_eq!(unchanged.field_seal(), retained.field_seal());
	let mut event = json!({"$schemaRef":"https://eddn.edcd.io/schemas/commodity/3","header":{"gameversion":"4.0.0.1"},"message":{"timestamp":"2026-11-03T00:00:00Z","systemName":"Synthetic","stationName":"Synthetic Port","marketId":u64::MAX,"commodities":[]}});
	crate::ingest_eddn(&mut writer, &event, "atomic-empty").await?;
	let empty = request(&mut writer, key).await?.unwrap();
	assert_eq!(empty.value()["commodities"], json!({}));
	assert_eq!(empty.observed_at(), Some("2026-11-03T00:00:00.000000000Z"));
	assert_eq!(
		read_atomic(&mut old, key).await?.unwrap().field_seal(),
		retained.field_seal()
	);
	event["message"]["commodities"] = Value::Null;
	event["message"]["timestamp"] = json!("2026-11-04T00:00:00Z");
	crate::ingest_eddn(&mut writer, &event, "atomic-null").await?;
	assert_eq!(
		request(&mut writer, key).await?.unwrap().field_seal(),
		empty.field_seal()
	);
	event["header"]["gameversion"] = json!("3.8.0.1");
	event["message"]["commodities"] = json!([{"name":"Gold","stock":1}]);
	crate::ingest_eddn(&mut writer, &event, "atomic-legacy").await?;
	let legacy = request(
		&mut writer,
		MarketKey {
			world: World::Legacy,
			..key
		},
	)
	.await?
	.unwrap();
	assert_eq!(legacy.value()["commodities"]["gold"]["stock"], 1);
	assert_eq!(
		request(&mut writer, key).await?.unwrap().field_seal(),
		empty.field_seal()
	);
	old.rollback().await?;
	let mut tx = reader.begin().await?;
	assert!(read_atomic(&mut tx, key).await.is_err());
	tx.rollback().await?;
	sqlx::query("UPDATE edda_galaxy.entity SET provenance=jsonb_set(provenance,'{x,market}','999') WHERE world='live' AND kind='station'").execute(&mut writer).await?;
	assert!(request(&mut reader, key).await.is_err());
	let promoted: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.observation")
		.fetch_one(&mut writer)
		.await?;
	assert_eq!(promoted, 0);
	writer.close().await?;
	reader.close().await?;
	Ok(())
}
