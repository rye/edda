use super::*;
use edda_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection};
use std::time::Duration;

// Exact S13 diagnostic query at immutable7013771. No application identifiers.
const OLD_STAMP: &str = r#"SELECT name::pg_catalog.text,setting::pg_catalog.text FROM pg_catalog.pg_settings WHERE name IN ('transaction_isolation','transaction_read_only','search_path','session_replication_role','row_security','statement_timeout','lock_timeout','client_encoding','server_encoding','server_version_num','work_mem','hash_mem_multiplier','temp_file_limit','max_parallel_workers_per_gather','jit','log_min_messages','log_min_error_statement','log_error_verbosity') ORDER BY name COLLATE "C" LIMIT 19"#;
// The two scalar subqueries of the unchanged R50 query, without any sort.
const OLD_TIMEOUTS: &str = "SELECT (SELECT s.setting::pg_catalog.int8 FROM pg_catalog.pg_settings s WHERE s.name OPERATOR(pg_catalog.=) 'statement_timeout'::pg_catalog.text),(SELECT s.setting::pg_catalog.int8 FROM pg_catalog.pg_settings s WHERE s.name OPERATOR(pg_catalog.=) 'lock_timeout'::pg_catalog.text)";
async fn begin(db: &mut PgConnection) -> anyhow::Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL search_path=pg_catalog,public;SET LOCAL row_security=off").execute(&mut *tx).await?;
	Ok(tx)
}
fn value<'a>(v: &'a [(String, String)], name: &str) -> &'a str {
	v.iter().find(|(n, _)| n == name).unwrap().1.as_str()
}
async fn probe(db: &mut PgConnection, id: &str, query: &str) -> anyhow::Result<()> {
	let mut tx = begin(db).await?;
	let error = sqlx::query(sqlx::AssertSqlSafe(query))
		.fetch_all(&mut *tx)
		.await
		.err()
		.ok_or_else(|| anyhow::anyhow!("expected owned metadata resource refusal absent"))?;
	let d = error
		.as_database_error()
		.ok_or_else(|| anyhow::anyhow!("owned metadata non-backend error"))?;
	let code = d.code().unwrap_or_default();
	// Explicitly authorized diagnostic for ONLY these fixed metadata queries in
	// this empty owned DB. Never detail/hint/context/statement or application errors.
	let message = d.message();
	anyhow::ensure!(
		code == "53400"
			&& message.len() <= 256
			&& !message.contains(['\n', '\r'])
			&& message.contains("temp_file_limit"),
		"owned metadata refusal class changed"
	);
	println!(
		"{}",
		serde_json::json!({"metadata_probe":id,"sqlstate":code,"message":message})
	);
	tx.rollback().await?;
	Ok(())
}
#[tokio::test]
#[ignore = "lead metadata-only resource diagnosis;0 application rows,256MiB/120s"]
async fn fixed_settings_read_without_catalog_spill_at_unchanged_limits() -> anyhow::Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();let(mut allocated,mut logical,mut samples)=(0u64,0u64,0u64);
		let proof=async {
			let database=pg.create_database().await?;let mut db=database.connect().await?;
			sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse';SET work_mem='64kB';SET temp_file_limit=0;SET hash_mem_multiplier=1;SET max_parallel_workers_per_gather=0;SET jit=off;SET statement_timeout='5s';SET lock_timeout='500ms'").execute(&mut db).await?;
			probe(&mut db,"S13 bulk sorted settings",OLD_STAMP).await?;
			probe(&mut db,"R50 scalar settings without sort",OLD_TIMEOUTS).await?;
			let mut tx=begin(&mut db).await?;let settings=read_direct_settings(&mut tx).await.map_err(anyhow::Error::msg)?;
			assert_eq!(settings.iter().map(|(n,_)|n.as_str()).collect::<Vec<_>>(),NAMES);assert_eq!(value(&settings,"work_mem"),"64");assert_eq!(value(&settings,"temp_file_limit"),"0");assert_eq!(value(&settings,"statement_timeout"),"5000");assert_eq!(value(&settings,"lock_timeout"),"500");tx.rollback().await?;
			// Timeout units change only lock waiting behavior: no memory/temp increase.
			for (input,expected) in [("0","0"),("1ms","1"),("500ms","500"),("2s","2000"),("1min","60000"),("1h","3600000"),("1d","86400000")] {
				sqlx::query("SELECT pg_catalog.set_config('lock_timeout',$1,false)").bind(input).execute(&mut db).await?;let mut tx=begin(&mut db).await?;let s=read_direct_settings(&mut tx).await.map_err(anyhow::Error::msg)?;assert_eq!(value(&s,"lock_timeout"),expected);assert_eq!(value(&s,"work_mem"),"64");assert_eq!(value(&s,"temp_file_limit"),"0");tx.rollback().await?;
			}
			println!("{}",serde_json::json!({"direct_settings":true,"setting_count":18,"work_mem_kib":64,"temp_file_limit_kib":0,"application_rows":0,"unit_cases":7,"original_S13_cause":"historical message absent; matching metadata-only reproduction establishes this configuration/query failure only"}));db.close().await?;Ok::<(),anyhow::Error>(())
		};
		let result={let watch=async {loop {let a=pg.allocated_footprint_bytes()?;let l=pg.footprint_bytes()?;allocated=allocated.max(a);logical=logical.max(l);samples+=1;anyhow::ensure!(a<=268_435_456 && l<=268_435_456,"owned metadata diagnosis resource bound");tokio::time::sleep(Duration::from_millis(20)).await;}};tokio::select!{r=proof=>r,r=watch=>r}};
		let stopped=pg.stop().await;drop(pg);let cleanup=!root.exists();println!("{}",serde_json::json!({"proof":"fixed_settings_metadata_only","allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"cleanup_confirmed":cleanup,"limits":"0 app rows;startup/synchronous pauses unsampled;not absolute peak/RSS/quota;no S13 retry"}));stopped?;anyhow::ensure!(cleanup&&samples>0,"owned diagnosis cleanup/sampling");result
	}).await??;
	Ok(())
}

#[tokio::test]
#[ignore = "lead generated schema metadata only;<=64rows/2MiB,256MiB/120s"]
async fn direct_timeout_audit_low_resource_metadata_diagnosis() -> anyhow::Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();let(mut allocated,mut logical,mut samples)=(0u64,0u64,0u64);
		let proof=async {
			let database=pg.create_database().await?;let mut db=database.connect().await?;
			sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
			edda_galaxy::tiered::migrate_tiered_through(&mut db,edda_galaxy::tiered::SNAPSHOT_TIERED_SCHEMA_VERSION).await?;
			let (rows,bytes):(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy.migration)+(SELECT count(*) FROM edda_galaxy_v1.migration)+(SELECT count(*) FROM edda_market.control),(SELECT sum(octet_length(shape::text)) FROM edda_galaxy_v1.migration)::int8").fetch_one(&mut db).await?;anyhow::ensure!(rows<=64&&bytes<=2_097_152,"owned generated metadata bound");
			sqlx::raw_sql("SET work_mem='64kB';SET temp_file_limit=0;SET hash_mem_multiplier=1;SET max_parallel_workers_per_gather=0;SET jit=off;SET statement_timeout='5s';SET lock_timeout='500ms'").execute(&mut db).await?;
			let mut tx=begin(&mut db).await?;
			let before=read_direct_settings(&mut tx).await.map_err(anyhow::Error::msg)?;
			match edda_galaxy::tiered::audit_tiered_snapshot_tx(&mut tx).await {
				Ok(())=>{assert_eq!(before,read_direct_settings(&mut tx).await.map_err(anyhow::Error::msg)?);println!("{}",serde_json::json!({"metadata_audit_low_profile":"PASS","work_mem_kib":64,"temp_file_limit_kib":0,"generated_rows":rows}));},
				Err(e)=>{
					let d=e.downcast_ref::<sqlx::Error>().and_then(sqlx::Error::as_database_error).ok_or_else(||anyhow::anyhow!("owned metadata audit non-backend refusal"))?;let code=d.code().unwrap_or_default();let message=d.message();anyhow::ensure!(code=="53400"&&message.len()<=256&&!message.contains(['\n','\r'])&&message.contains("temp_file_limit"),"owned metadata audit refusal class changed");println!("{}",serde_json::json!({"metadata_audit_low_profile":"RESOURCE_REFUSAL_NOT_ACCEPTED","sqlstate":code,"message":message,"work_mem_kib":64,"temp_file_limit_kib":0}));
				}
			}
			tx.rollback().await?;db.close().await?;Ok::<(),anyhow::Error>(())
		};
		let result={let watch=async {loop {let a=pg.allocated_footprint_bytes()?;let l=pg.footprint_bytes()?;allocated=allocated.max(a);logical=logical.max(l);samples+=1;anyhow::ensure!(a<=268_435_456&&l<=268_435_456,"owned metadata audit resource bound");tokio::time::sleep(Duration::from_millis(20)).await;}};tokio::select!{r=proof=>r,r=watch=>r}};
		let stopped=pg.stop().await;drop(pg);let cleanup=!root.exists();println!("{}",serde_json::json!({"proof":"direct_timeout_audit_metadata_only","allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"cleanup_confirmed":cleanup,"limits":"metadata only; startup/synchronous pauses unsampled; no S13 retry or physical quota"}));stopped?;anyhow::ensure!(cleanup&&samples>0,"owned metadata audit cleanup/sampling");result
	}).await??;
	Ok(())
}
