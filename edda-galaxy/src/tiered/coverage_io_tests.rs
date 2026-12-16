use super::*;
use edda_test_support::IsolatedPostgres;
use std::time::Duration;

fn binding(world: World, artifact: u8) -> Result<SourceRunBinding> {
	Ok(SourceRunBinding {
		source: ImportBinding {
			artifact_sha256: format!("{artifact:02x}").repeat(32),
			contract: VERSION.into(),
			contract_fingerprint: contract_fingerprint()?,
			parser: "strict-array-object-bytes-v2".into(),
			classifier: CLASSIFIER.into(),
			transformation: SPANSH_TRANSFORMATION.into(),
			world,
			index_scope: Scope::DumpWide,
			detail_scope: Scope::Region18,
		},
		stage_contract: import_protocol::VERSION.into(),
		stage_fingerprint: import_protocol::fingerprint()?,
		parser_sha256: parser_sha256(),
		adapter_sha256: import_protocol::adapter_fingerprint()?,
		artifact_bytes: 100,
	})
}
fn cases() -> Value {
	serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/query-coverage.json"
	))
	.unwrap()
}
async fn put(db: &mut PgConnection, b: &SourceRunBinding, a: &Accounting) -> Result<String> {
	let hash = semantic_hash(b)?;
	let progress = RunProgress {
		accounting: a.clone(),
		..Default::default()
	};
	sqlx::query("INSERT INTO edda_galaxy_v1.import_run VALUES(decode($1,'hex'),$2,$3,$4,$5,$6,$7) ON CONFLICT(binding_hash) DO UPDATE SET binding=excluded.binding,progress=excluded.progress,last_ordinal=excluded.last_ordinal,parser_eof=excluded.parser_eof,decompressor_eof=excluded.decompressor_eof,complete=excluded.complete")
		.bind(&hash).bind(serde_json::to_value(b)?).bind(serde_json::to_value(progress)?).bind(i64::try_from(a.scanned_records).expect("bounded fixture value")).bind(a.parser_eof).bind(a.decompressor_eof).bind(a.completed()?).execute(db).await?;
	Ok(hash)
}
async fn witness(
	db: &mut PgConnection,
	hash: &str,
	ordinal: i64,
	index: bool,
	detail: bool,
) -> Result<()> {
	sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode($1,'hex'),$2,$3,decode(repeat('ab',32),'hex'),$4,$5)")
		.bind(hash).bind(ordinal).bind(detail.then_some("2")).bind(index.then_some("directory_rejected")).bind(if detail {Some(if index {"index_dependency"} else {"detail_rejected"})} else {None}).execute(db).await?;
	Ok(())
}
async fn reset(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(
		"DELETE FROM edda_galaxy_v1.import_deferred; DELETE FROM edda_galaxy_v1.import_run",
	)
	.execute(db)
	.await?;
	Ok(())
}
async fn request(
	db: &mut PgConnection,
	world: World,
	pinned: Option<&str>,
) -> Result<(IndexCoverage, DetailCoverage)> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT set_config($1,$2,true)")
		.bind(BINDING_SETTING)
		.bind(pinned.unwrap_or(""))
		.execute(&mut *tx)
		.await?;
	let modes:(String,String,Option<String>)=sqlx::query_as("SELECT current_setting('transaction_isolation'),current_setting('transaction_read_only'),current_setting('edda.galaxy_coverage_binding',true)").fetch_one(&mut *tx).await?;
	// Exercise the exact lead reexport too, not a test-only alternative entry.
	let result = crate::tiered::coverage::load(&mut tx, world).await;
	let after:(String,String,Option<String>)=sqlx::query_as("SELECT current_setting('transaction_isolation'),current_setting('transaction_read_only'),current_setting('edda.galaxy_coverage_binding',true)").fetch_one(&mut *tx).await?;
	assert_eq!(after, modes, "loader changed caller GUCs");
	tx.rollback().await?;
	result
}
fn unknown_result(pair: &(IndexCoverage, DetailCoverage), legacy: bool) {
	assert_eq!(pair.0.status, CoverageStatus::Unknown);
	assert_eq!(pair.1.status, CoverageStatus::Unknown);
	assert!(pair.0.unique_systems.is_none() && pair.1.unique_systems.is_none());
	assert_eq!(pair.1.includes_retained_legacy_islands, legacy);
}

#[tokio::test]
#[ignore = "explicit named owned coverage SQL/snapshot/corruption proof; <=64 systems/2 MiB source, 256 MiB/180 seconds"]
async fn coverage_sql_snapshot_integrity_and_roles() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), proof()).await??;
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
	migrate_tiered(&mut db).await?;
	let mut tx = reader.begin().await?;
	assert!(load(&mut tx, World::Live).await.is_err());
	let iso: String = sqlx::query_scalar("SELECT current_setting('transaction_isolation')")
		.fetch_one(&mut *tx)
		.await?;
	assert_eq!(iso, "read committed");
	tx.rollback().await?;
	unknown_result(&request(&mut reader, World::Live, None).await?, false);
	// Old schema registration cannot establish current coverage.
	let mut tx = db.begin().await?;
	sqlx::query("DELETE FROM edda_galaxy_v1.migration WHERE version=40")
		.execute(&mut *tx)
		.await?;
	// The loader itself refuses READ COMMITTED even before registration checks.
	assert!(load(&mut tx, World::Live).await.is_err());
	tx.rollback().await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
		.execute(&mut *tx)
		.await?;
	sqlx::query("DELETE FROM edda_galaxy_v1.migration WHERE version=40")
		.execute(&mut *tx)
		.await?;
	unknown_result(&load(&mut tx, World::Live).await?, false);
	tx.rollback().await?;

	// Real synthetic canonical writes and receipt publish in one outer commit.
	let first = spansh_record(
		&json!({"id64":1,"name":"Old synthetic","coords":{"x":0,"y":0,"z":0},"date":"2026-11-01 00:00:00","bodies":[]}),
		World::Live,
		None,
	)?;
	let changed = spansh_record(
		&json!({"id64":1,"name":"New synthetic","coords":{"x":0,"y":0,"z":0},"date":"2026-11-02 00:00:00","bodies":[]}),
		World::Live,
		None,
	)?;
	let outside = spansh_record(
		&json!({"id64":2,"name":"Outside synthetic","coords":{"x":0,"y":0,"z":25900},"date":"2026-11-01 00:00:00","bodies":[]}),
		World::Live,
		None,
	)?;
	assert!(encoded_bytes(&[&first, &changed, &outside], 2 * 1024 * 1024)? < 2 * 1024 * 1024);
	ingest_details(&mut db, &first).await?;
	let fixture = cases();
	let prefix: Accounting = serde_json::from_value(fixture["cases"][0]["accounting"].clone())?;
	let complete: Accounting = serde_json::from_value(fixture["cases"][1]["accounting"].clone())?;
	let b = binding(World::Live, 0xab)?;
	let hash = semantic_hash(&b)?;
	let mut old = reader.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *old)
		.await?;
	let old_name = storage::directory(&mut old, first.directory.key)
		.await?
		.unwrap()
		.0
		.name;
	unknown_result(&load(&mut old, World::Live).await?, false);
	for commit in [false, true] {
		let mut tx = db.begin().await?;
		ingest_details_tx(&mut tx, &changed).await?;
		ingest_index_tx(&mut tx, &outside.directory, &outside.directory_evidence).await?;
		put(&mut tx, &b, &prefix).await?;
		if commit {
			tx.commit().await?;
		} else {
			tx.rollback().await?;
		}
		assert_eq!(
			storage::directory(&mut old, first.directory.key)
				.await?
				.unwrap()
				.0
				.name,
			old_name
		);
		assert!(
			storage::directory(&mut old, outside.directory.key)
				.await?
				.is_none()
		);
		unknown_result(&load(&mut old, World::Live).await?, false);
	}
	old.rollback().await?;
	let mut fresh = reader.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *fresh)
		.await?;
	assert_eq!(
		storage::directory(&mut fresh, first.directory.key)
			.await?
			.unwrap()
			.0
			.name,
		changed.directory.name
	);
	assert!(
		storage::directory(&mut fresh, outside.directory.key)
			.await?
			.is_some()
	);
	let pair = load(&mut fresh, World::Live).await?;
	assert_eq!(pair.0.status, CoverageStatus::Partial);
	assert_eq!(pair.0.committed_records, 2);
	assert_eq!(pair.1.committed_records, 1);
	fresh.rollback().await?;
	// 0041 and 0043 preserve the interpreted source contract; 0040 remains supported.
	// This registration-only transaction does not bless a mismatched live schema:
	// normal connection admission separately performs the complete schema audit.
	let mut supported40 = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
		.execute(&mut *supported40)
		.await?;
	sqlx::query("DELETE FROM edda_galaxy_v1.migration WHERE version IN (41,$1)")
		.bind(TIERED_SCHEMA_VERSION)
		.execute(&mut *supported40)
		.await?;
	assert_eq!(
		serde_json::to_value(load(&mut supported40, World::Live).await?)?,
		serde_json::to_value(&pair)?
	);
	supported40.rollback().await?;
	pg.assert_storage_bound()?;

	// Independent frozen cases, actual stored witnesses and per-stage statuses.
	for case in fixture["cases"].as_array().unwrap() {
		reset(&mut db).await?;
		let a: Accounting = serde_json::from_value(case["accounting"].clone())?;
		put(&mut db, &b, &a).await?;
		if case["witnesses"][0] == 1 {
			witness(
				&mut db,
				&hash,
				2,
				case["witnesses"][1] == 1,
				case["witnesses"][2] == 1,
			)
			.await?;
		}
		let pair = request(&mut reader, World::Live, None).await?;
		assert_eq!(json!(pair.0.status), case["expected_index_status"]);
		assert_eq!(json!(pair.1.status), case["expected_detail_status"]);
		assert_eq!(
			pair.0.committed_records,
			case["expected_index_records"].as_u64().unwrap()
		);
		assert_eq!(
			pair.1.committed_records,
			case["expected_detail_records"].as_u64().unwrap()
		);
		assert_eq!(
			pair.0.artifact_sha256,
			Some(b.source.artifact_sha256.clone())
		);
		assert_eq!(pair.1.region_id, 18);
	}
	reset(&mut db).await?;
	put(&mut db, &b, &complete).await?;
	// Conversion alone without retained membership is not a legacy island.
	sqlx::query("INSERT INTO edda_galaxy_v1.conversion_progress(world,address,legacy_chunk,legacy_ordinal) VALUES('live','2','synthetic',0)")
		.execute(&mut db)
		.await?;
	assert!(
		!request(&mut reader, World::Live, None)
			.await?
			.1
			.includes_retained_legacy_islands
	);
	sqlx::query("INSERT INTO edda_galaxy_v1.conversion_progress(world,address,legacy_chunk,legacy_ordinal) VALUES('live','1','synthetic',0)")
		.execute(&mut db)
		.await?;
	assert!(
		request(&mut reader, World::Live, None)
			.await?
			.1
			.includes_retained_legacy_islands
	);
	let other = binding(World::Live, 0xcd)?;
	put(&mut db, &other, &prefix).await?;
	let legacy = binding(World::Legacy, 0xef)?;
	let legacy_hash = put(&mut db, &legacy, &complete).await?;
	unknown_result(&request(&mut reader, World::Live, None).await?, true);
	assert_eq!(
		request(&mut reader, World::Live, Some(&hash))
			.await?
			.0
			.status,
		CoverageStatus::CompleteForArtifact
	);
	assert!(
		request(&mut reader, World::Live, Some(&legacy_hash))
			.await
			.is_err()
	);
	assert_eq!(
		request(&mut reader, World::Legacy, None).await?.0.status,
		CoverageStatus::CompleteForArtifact
	);
	unknown_result(&request(&mut reader, World::Unknown, None).await?, false);
	for pin in [
		"AB".repeat(32),
		"a".repeat(63),
		"aa".repeat(33),
		"é".repeat(33),
		"11".repeat(32),
	] {
		assert!(request(&mut reader, World::Live, Some(&pin)).await.is_err());
	}
	let mut serial = reader.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ ONLY")
		.execute(&mut *serial)
		.await?;
	unknown_result(&load(&mut serial, World::Unknown).await?, false);
	serial.rollback().await?;

	// Current corruption refuses, including R24's impossible outcome with
	// matching stored witnesses, EOF/ordinal columns and complete=false.
	for mutation in 0..10 {
		reset(&mut db).await?;
		put(&mut db, &b, &complete).await?;
		match mutation {
			0 => {
				sqlx::query(
					"UPDATE edda_galaxy_v1.import_run SET binding_hash=decode(repeat('11',32),'hex')",
				)
				.execute(&mut db)
				.await?;
			}
			1 => {
				sqlx::query("UPDATE edda_galaxy_v1.import_run SET last_ordinal=3")
					.execute(&mut db)
					.await?;
			}
			2 => {
				sqlx::query("UPDATE edda_galaxy_v1.import_run SET parser_eof=false")
					.execute(&mut db)
					.await?;
			}
			3 => {
				sqlx::query("UPDATE edda_galaxy_v1.import_run SET complete=false")
					.execute(&mut db)
					.await?;
			}
			4 => {
				witness(&mut db, &hash, 1, true, false).await?;
			}
			5..=7 => {
				let a: Accounting =
					serde_json::from_value(fixture["cases"][2]["accounting"].clone())?;
				put(&mut db, &b, &a).await?;
				if mutation == 6 {
					witness(&mut db, &hash, 3, false, true).await?;
				}
				if mutation == 7 {
					witness(&mut db, &hash, 2, true, false).await?;
				}
			}
			8 => {
				let mut impossible = complete.clone();
				impossible.failed_deferred_records = 1;
				impossible.index_failed_deferred_records = 1;
				impossible.validate()?;
				assert!(!impossible.completed()?);
				put(&mut db, &b, &impossible).await?;
				witness(&mut db, &hash, 2, true, false).await?;
			}
			_ => {
				sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress='{}'")
					.execute(&mut db)
					.await?;
			}
		}
		let error = request(&mut reader, World::Live, None).await.unwrap_err();
		if mutation == 8 {
			assert!(
				error.to_string().contains("do not conserve"),
				"R24 case bypassed the shared validator: {error:#}"
			);
		}
	}
	reset(&mut db).await?;
	let mut unsupported = b.clone();
	unsupported.stage_contract = "older-staged-protocol".into();
	let unsupported_hash = put(&mut db, &unsupported, &prefix).await?;
	sqlx::query(
		"UPDATE edda_galaxy_v1.import_run SET progress=$1 WHERE binding_hash=decode($2,'hex')",
	)
	.bind(json!({"older_schema":true}))
	.bind(&unsupported_hash)
	.execute(&mut db)
	.await?;
	unknown_result(&request(&mut reader, World::Live, None).await?, true);
	// Restricted role uses exactly the existing query grants, with READ ONLY.
	reset(&mut db).await?;
	put(&mut db, &b, &complete).await?;
	let role = format!("{}_cov", database.name());
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {role} LOGIN")))
		.execute(&mut db)
		.await?;
	grant_query_reader(&mut db, &role).await?;
	let mut restricted = PgConnection::connect_with(&database.options().username(&role)).await?;
	assert_eq!(
		request(&mut restricted, World::Live, None).await?.0.status,
		CoverageStatus::CompleteForArtifact
	);
	for sql in [
		"UPDATE edda_galaxy_v1.import_run SET complete=false",
		"SELECT * FROM edda_market.observation LIMIT 1",
	] {
		let error = sqlx::query(sql).execute(&mut restricted).await.unwrap_err();
		assert_eq!(
			error
				.as_database_error()
				.and_then(sqlx::error::DatabaseError::code)
				.as_deref(),
			Some("42501")
		);
	}
	restricted.close().await?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"coverage_sql_snapshot_integrity_and_roles","actual_systems":2,"atomic_old_new_snapshot":true,"frozen_fixture_cases":4,"corruptions":10,"r24_matching_witness_refused":true,"select_only_read_only_and_restricted_role":true,"world_pin_ambiguity_legacy_islands":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	reader.close().await?;
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned UTF-8 coverage metadata bound proof; one <=128 KiB receipt, 256 MiB/180 seconds"]
async fn coverage_sql_utf8_metadata_limits() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), metadata_proof()).await??;
	Ok(())
}
async fn metadata_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut reader = database.connect().await?;
	migrate_tiered(&mut db).await?;
	let a: Accounting = serde_json::from_value(cases()["cases"][0]["accounting"].clone())?;
	let mut b = binding(World::Live, 0xab)?;
	b.source.parser = String::new();
	let base: i32 = sqlx::query_scalar("SELECT octet_length(convert_to($1::jsonb::text,'UTF8'))")
		.bind(serde_json::to_value(&b)?)
		.fetch_one(&mut db)
		.await?;
	let remaining = METADATA_BYTES - base;
	b.source.parser = "é".repeat(usize::try_from(remaining / 2).expect("bounded fixture value"))
		+ if remaining % 2 == 1 { "a" } else { "" };
	assert!(b.source.parser.chars().count() < METADATA_BYTES as usize);
	put(&mut db, &b, &a).await?;
	let bytes: i32 = sqlx::query_scalar(
		"SELECT octet_length(convert_to(binding::text,'UTF8')) FROM edda_galaxy_v1.import_run",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(bytes, METADATA_BYTES);
	unknown_result(&request(&mut reader, World::Live, None).await?, false);
	reset(&mut db).await?;
	b.source.parser.push('x');
	put(&mut db, &b, &a).await?;
	assert!(
		request(&mut reader, World::Live, None)
			.await
			.unwrap_err()
			.to_string()
			.contains("64 KiB UTF-8")
	);
	reset(&mut db).await?;
	b = binding(World::Live, 0xab)?;
	b.stage_contract = "older-schema".into();
	put(&mut db, &b, &a).await?;
	let progress = json!({"older":""});
	let base: i32 = sqlx::query_scalar("SELECT octet_length(convert_to($1::jsonb::text,'UTF8'))")
		.bind(&progress)
		.fetch_one(&mut db)
		.await?;
	let remaining = METADATA_BYTES - base;
	let mut value = "é".repeat(usize::try_from(remaining / 2).expect("bounded fixture value"))
		+ if remaining % 2 == 1 { "a" } else { "" };
	for oversized in [false, true] {
		if oversized {
			value.push('x');
		}
		sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$1")
			.bind(json!({"older":value}))
			.execute(&mut db)
			.await?;
		let bytes: i32 = sqlx::query_scalar(
			"SELECT octet_length(convert_to(progress::text,'UTF8')) FROM edda_galaxy_v1.import_run",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(bytes, METADATA_BYTES + i32::from(oversized));
		if oversized {
			assert!(
				request(&mut reader, World::Live, None)
					.await
					.unwrap_err()
					.to_string()
					.contains("64 KiB UTF-8")
			);
		} else {
			unknown_result(&request(&mut reader, World::Live, None).await?, false);
		}
	}
	let total:i32=sqlx::query_scalar("SELECT octet_length(convert_to(binding::text,'UTF8'))+octet_length(convert_to(progress::text,'UTF8')) FROM edda_galaxy_v1.import_run").fetch_one(&mut db).await?;
	assert!(total <= 128 * 1024);
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"coverage_sql_utf8_metadata_limits","binding_and_progress_exact_65536_accepted":true,"65537_bytes_refused":true,"multibyte_strings_shorter_than_character_cap":true,"receipt_bytes":total,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	reader.close().await?;
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
