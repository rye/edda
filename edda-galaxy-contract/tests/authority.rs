//! Executable contract proof. Only owned disposable PostgreSQL, no migration
//! registration or application activation. Runtime storage will reuse this SQL.
use anyhow::Result;
use edda_galaxy_contract::{Cell, PositionLy, VERSION, World};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Connection;
use std::time::Duration;

#[tokio::test]
#[ignore = "explicit owned PostgreSQL authority/snapshot contract proof; 256 MiB/90 seconds"]
async fn authority_snapshot_and_rollback() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(90), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut reader = database.connect().await?;
	sqlx::raw_sql("CREATE EXTENSION cube WITH SCHEMA public")
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(include_str!("common/legacy-projection.sql"))
		.execute(&mut db)
		.await?;
	sqlx::raw_sql(include_str!("../sql/details.sql"))
		.execute(&mut db)
		.await?;
	let cell = Cell::root_for(PositionLy {
		x: 0.,
		y: 0.,
		z: 0.,
	})?;
	let id = cell.compact().to_vec();
	let root_lock = cell.root_lock(World::Live)?;
	let payload = json!({"contract":VERSION,"systems":[{"key":{"world":"live","address":"18446744073709551615"},"bodies":[],"stations":[]}]});
	let mut tx = db.begin().await?;
	sqlx::raw_sql("INSERT INTO edda_galaxy_v1.system_index VALUES('live','18446744073709551615','Synthetic',0,0,0); INSERT INTO edda_galaxy_v1.system_metadata VALUES('live','18446744073709551615',NULL,false,NULL,NULL,NULL,'{}'); INSERT INTO edda_galaxy_v1.source_descriptor(descriptor_hash,source,source_schema,transformation,record_digest_scope) VALUES(decode(repeat('00',32),'hex'),'synthetic','fixture-v1','contract-fixture','canonical_source_json'); INSERT INTO edda_galaxy_v1.directory_evidence VALUES('live','18446744073709551615',1,decode(repeat('11',32),'hex'),NULL,NULL,NULL,'{}',NULL)").execute(&mut *tx).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.chunk VALUES('live',$1,$2,0,public.cube(ARRAY[0.,0.,0.],ARRAY[1024.,1024.,1024.]),'packed',1,$3,$4)")
		.bind(&id).bind(cell.readable()).bind(&payload).bind(i32::try_from(serde_json::to_vec(&payload)?.len()).expect("bounded fixture value")).execute(&mut *tx).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.membership VALUES('live','18446744073709551615',$1)")
		.bind(&id)
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT edda_galaxy_v1.assert_chunk('live',$1)")
		.bind(&id)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	let compression: (String,String) = sqlx::query_as("SELECT attcompression::text,attstorage::text FROM pg_attribute WHERE attrelid='edda_galaxy_v1.chunk'::regclass AND attname='payload'").fetch_one(&mut db).await?;
	assert_eq!(compression, ("l".into(), "x".into()));
	let mut snapshot = reader.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *snapshot)
		.await?;
	let observed: (String,Vec<u8>) = sqlx::query_as("SELECT c.state,m.cell FROM edda_galaxy_v1.system_index s JOIN edda_galaxy_v1.membership m USING(world,address) JOIN edda_galaxy_v1.chunk c USING(world,cell) WHERE s.world='live' AND s.address='18446744073709551615'").fetch_one(&mut *snapshot).await?;
	assert_eq!(observed.0, "packed");
	// Another writer commits an unpack after membership lookup but before detail
	// retrieval. Reader's transaction must continue seeing its packed authority.
	let mut transition = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(root_lock)
		.execute(&mut *transition)
		.await?;
	sqlx::query("UPDATE edda_galaxy_v1.chunk SET state='unpacked',payload=NULL,canonical_bytes=0 WHERE world='live' AND cell=$1").bind(&id).execute(&mut *transition).await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy_v1.system_detail VALUES('live','18446744073709551615',0,0)",
	)
	.execute(&mut *transition)
	.await?;
	sqlx::query("SELECT edda_galaxy_v1.assert_chunk('live',$1)")
		.bind(&id)
		.execute(&mut *transition)
		.await?;
	transition.commit().await?;
	let old: Value = sqlx::query_scalar(
		"SELECT payload FROM edda_galaxy_v1.chunk WHERE world='live' AND cell=$1",
	)
	.bind(&observed.1)
	.fetch_one(&mut *snapshot)
	.await?;
	assert_eq!(old, payload);
	snapshot.commit().await?;
	let state: String =
		sqlx::query_scalar("SELECT state FROM edda_galaxy_v1.chunk WHERE world='live' AND cell=$1")
			.bind(&id)
			.fetch_one(&mut reader)
			.await?;
	assert_eq!(state, "unpacked");
	// A second writer cannot take the same root lock during a transition.
	let mut transition = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(root_lock)
		.execute(&mut *transition)
		.await?;
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
		.bind(root_lock)
		.fetch_one(&mut reader)
		.await?;
	assert!(!locked);
	sqlx::query("UPDATE edda_galaxy_v1.chunk SET state='packed',payload=$2,canonical_bytes=$3 WHERE world='live' AND cell=$1")
		.bind(&id).bind(&payload).bind(i32::try_from(serde_json::to_vec(&payload)?.len()).expect("bounded fixture value")).execute(&mut *transition).await?;
	// Keeping the unpacked rows would create two authorities: commit guard fails.
	assert!(
		sqlx::query("SELECT edda_galaxy_v1.assert_chunk('live',$1)")
			.bind(&id)
			.execute(&mut *transition)
			.await
			.is_err()
	);
	transition.rollback().await?;
	// Cancellation (drop) also preserves the committed unpacked representation.
	let mut cancelled = db.begin().await?;
	sqlx::raw_sql("DELETE FROM edda_galaxy_v1.system_detail")
		.execute(&mut *cancelled)
		.await?;
	drop(cancelled);
	let headers: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.system_detail")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(headers, 1);
	sqlx::query("SELECT edda_galaxy_v1.assert_chunk('live',$1)")
		.bind(&id)
		.execute(&mut db)
		.await?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"contract_proof":"authority_snapshot_and_rollback","snapshot_lookup_transition":true,"rollback_preserved":true,"cancel_preserved":true,"two_authorities_rejected_by_commit_guard":true,"root_lock_exclusion":true,"cluster_logical_file_bytes":pg.footprint_bytes()?,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	reader.close().await?;
	pg.stop().await?;
	Ok(())
}
