use super::*;
use std::time::Duration;

fn fixture() -> Result<Vec<CanonicalInput>> {
	let systems: Vec<Value> = serde_json::from_str(include_str!(
		"../../../fixtures/galaxy-residency-spansh.json"
	))?;
	systems
		.iter()
		.map(|raw| spansh_record(raw, World::Live, None))
		.collect()
}

#[test]
fn single_system_codec_region_and_report() -> Result<()> {
	let systems = fixture()?;
	let a = &systems[0];
	let b = &systems[1];
	assert_eq!(region(a.directory.position_ly), Some(18));
	assert_eq!(region_bucket(region(a.directory.position_ly)), 18);
	assert_eq!(
		region_bucket(region(PositionLy {
			x: 100_000.,
			y: 0.,
			z: 0.
		})),
		0
	);
	assert_eq!(
		Cell::root_for(a.directory.position_ly)?,
		Cell::root_for(b.directory.position_ly)?
	);
	assert_eq!(
		region(a.directory.position_ly),
		region(b.directory.position_ly)
	);
	let (metadata, tree) = a.details.clone().into_parts();
	assert_eq!((tree.bodies.len(), tree.stations.len()), (2, 1));
	let (payload, bytes) = encode_single(&tree)?;
	assert_eq!(payload["contract"], VERSION);
	assert_eq!(payload["systems"].as_array().unwrap().len(), 1);
	assert!(payload["systems"][0].get("metadata").is_none());
	assert!(decode_single(payload.clone(), b.directory.key).is_err());
	let mut bad = payload.clone();
	bad["systems"]
		.as_array_mut()
		.unwrap()
		.push(payload["systems"][0].clone());
	assert!(decode_single(bad, tree.key).is_err());
	let mut bad = payload.clone();
	bad["contract"] = json!("future");
	assert!(decode_single(bad, tree.key).is_err());
	assert_eq!(
		SystemDetails::from_parts(metadata, decode_single(payload.clone(), tree.key)?)?,
		a.details
	);
	assert_eq!(bytes, serde_json::to_vec(&payload)?.len());
	let report = serde_json::to_value(ResidencyReport {
		key: tree.key,
		region: Some(18),
		from: Residency::Unpacked,
		to: Residency::SystemPacked,
		body_count: 2,
		station_count: 1,
		encoded_bytes: bytes,
		committed: false,
		equivalent: true,
	})?;
	assert_eq!(
		report,
		json!({
			"key": {"world":"live","address":"18446744073709550001"},
			"region":18, "from":"unpacked", "to":"system-packed",
			"body_count":2, "station_count":1, "encoded_bytes":bytes,
			"committed":false, "equivalent":true
		})
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL single-system residency proof"]
async fn single_system_residency_preserves_neighbors_and_authority() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120), proof()).await?
}

async fn versions(db: &mut PgConnection, k: SystemKey) -> Result<Vec<(String, String, String)>> {
	Ok(sqlx::query_as(
		"SELECT t.kind,t.row_xmin,t.row_ctid FROM (
			SELECT 'directory' AS kind,xmin::text AS row_xmin,ctid::text AS row_ctid FROM edda_galaxy_v1.system_index WHERE world=$1 AND address=$2
			UNION ALL SELECT 'evidence',xmin::text,ctid::text FROM edda_galaxy_v1.directory_evidence WHERE world=$1 AND address=$2
			UNION ALL SELECT 'metadata',xmin::text,ctid::text FROM edda_galaxy_v1.system_metadata WHERE world=$1 AND address=$2
			UNION ALL SELECT 'member',xmin::text,ctid::text FROM edda_galaxy_v1.membership WHERE world=$1 AND address=$2
			UNION ALL SELECT 'chunk',c.xmin::text,c.ctid::text FROM edda_galaxy_v1.chunk c JOIN edda_galaxy_v1.membership m ON m.world=c.world AND m.cell=c.cell WHERE m.world=$1 AND m.address=$2
			UNION ALL SELECT 'system-packed',xmin::text,ctid::text FROM edda_galaxy_v1.system_packed WHERE world=$1 AND address=$2
			UNION ALL SELECT 'header',xmin::text,ctid::text FROM edda_galaxy_v1.system_detail WHERE world=$1 AND address=$2
			UNION ALL SELECT 'body:'||identity_id,xmin::text,ctid::text FROM edda_galaxy_v1.body_detail WHERE world=$1 AND system_address=$2
			UNION ALL SELECT 'station:'||market_id,xmin::text,ctid::text FROM edda_galaxy_v1.station_detail WHERE world=$1 AND system_address=$2
		) t ORDER BY t.kind",
	)
	.bind(world(k.world))
	.bind(k.address.to_string())
	.fetch_all(db)
	.await?)
}

#[expect(
	clippy::too_many_lines,
	reason = "the fixture verifies one continuous residency history"
)]
async fn proof() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut reader = database.connect().await?;
	migrate_tiered(&mut db).await?;
	audit_tiered(&mut db).await?;
	let mut inputs = fixture()?;
	let a = inputs.remove(0);
	let b = inputs.remove(0);
	ingest_details(&mut db, &a).await?;
	let mut first_rows = versions(&mut reader, a.directory.key).await?;
	first_rows.retain(|row| row.0 != "chunk");
	ingest_details(&mut db, &b).await?;
	let mut after_insert = versions(&mut reader, a.directory.key).await?;
	after_insert.retain(|row| row.0 != "chunk");
	assert_eq!(after_insert, first_rows);
	let target = a.directory.key;
	let neighbor = b.directory.key;
	let cell = membership(&mut db, target).await?.unwrap();
	assert_eq!(membership(&mut db, neighbor).await?, Some(cell));
	assert_eq!(
		system_residency(&mut db, target).await?.residency,
		Residency::SystemPacked
	);
	set_packed(&mut db, target.world, cell, true).await?;
	assert_eq!(
		system_residency(&mut db, target).await?.residency,
		Residency::ChunkPacked
	);
	assert!(
		set_system_packed(&mut db, target, false, false)
			.await
			.is_err()
	);
	let original = serde_json::to_value(read(&mut reader, target).await?)?;
	let project = system_projection(&read(&mut reader, target).await?.unwrap())?;
	set_packed(&mut db, target.world, cell, false).await?;
	let neighbor_rows = versions(&mut reader, neighbor).await?;
	assert!(neighbor_rows.iter().any(|row| row.0.starts_with("body:")));

	for (packed, dry_run, from, actual) in [
		(true, true, Residency::Unpacked, Residency::Unpacked),
		(true, false, Residency::Unpacked, Residency::SystemPacked),
		(
			true,
			false,
			Residency::SystemPacked,
			Residency::SystemPacked,
		),
		(
			false,
			true,
			Residency::SystemPacked,
			Residency::SystemPacked,
		),
		(false, false, Residency::SystemPacked, Residency::Unpacked),
		(true, false, Residency::Unpacked, Residency::SystemPacked),
	] {
		let old_rows = versions(&mut reader, target).await?;
		let report = set_system_packed(&mut db, target, packed, dry_run).await?;
		assert_eq!(report.from, from);
		assert_eq!(report.committed, from != actual && !dry_run);
		assert!(report.equivalent);
		assert_eq!(report.region, Some(18));
		assert_eq!((report.body_count, report.station_count), (2, 1));
		assert_eq!(
			system_residency(&mut reader, target).await?.residency,
			actual
		);
		assert_eq!(versions(&mut reader, neighbor).await?, neighbor_rows);
		if !report.committed {
			assert_eq!(versions(&mut reader, target).await?, old_rows);
		}
		let now = read(&mut reader, target).await?.unwrap();
		assert_eq!(system_projection(&now)?, project);
		assert_eq!(serde_json::to_value(now)?, original);
		for key in [target, neighbor] {
			assert!(system_residency(&mut reader, key).await?.directory_present);
			assert!(directory(&mut reader, key).await?.is_some());
		}
	}

	// The deletion must happen after the unpacked header is in place. Inject
	// a fault there and verify the other connection still sees the old row.
	sqlx::raw_sql(r"
		CREATE FUNCTION public.residency_fault() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN
			IF EXISTS(SELECT 1 FROM edda_galaxy_v1.system_detail WHERE world=OLD.world AND address=OLD.address) THEN
				RAISE EXCEPTION 'fixture failure after replacement';
			END IF;
			RETURN OLD;
		END $$;
		CREATE TRIGGER residency_fault BEFORE DELETE ON edda_galaxy_v1.system_packed
		FOR EACH ROW EXECUTE FUNCTION public.residency_fault();
	").execute(&mut db).await?;
	let old_rows = versions(&mut reader, target).await?;
	let error = set_system_packed(&mut db, target, false, false)
		.await
		.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("fixture failure after replacement")
	);
	assert_eq!(versions(&mut reader, target).await?, old_rows);
	assert_eq!(
		serde_json::to_value(read(&mut reader, target).await?)?,
		original
	);
	sqlx::raw_sql("DROP TRIGGER residency_fault ON edda_galaxy_v1.system_packed; DROP FUNCTION public.residency_fault()").execute(&mut db).await?;

	for invalid in [
		"INSERT INTO edda_galaxy_v1.system_detail VALUES($1,$2,0,0)",
		"DELETE FROM edda_galaxy_v1.system_packed WHERE world=$1 AND address=$2",
		"UPDATE edda_galaxy_v1.system_packed SET payload=jsonb_set(payload,'{systems,0,key,address}','\"1\"') WHERE world=$1 AND address=$2",
	] {
		let mut tx = db.begin().await?;
		sqlx::query(invalid)
			.bind(world(target.world))
			.bind(target.address.to_string())
			.execute(&mut *tx)
			.await?;
		assert!(
			sqlx::query("SELECT edda_galaxy_v1.assert_chunk($1,$2)")
				.bind(world(target.world))
				.bind(cell.compact().to_vec())
				.execute(&mut *tx)
				.await
				.is_err()
		);
		tx.rollback().await?;
	}

	ingest_details(&mut db, &a).await?;
	let without_chunk = |mut rows: Vec<(String, String, String)>| {
		rows.retain(|row| row.0 != "chunk");
		rows
	};
	assert_eq!(
		without_chunk(versions(&mut reader, neighbor).await?),
		without_chunk(neighbor_rows)
	);
	let relations = versions(&mut reader, target).await?;
	assert!(relations.iter().any(|row| row.0 == "system-packed"));
	assert!(!relations.iter().any(|row| row.0 == "header"));
	assert_eq!(
		serde_json::to_value(read(&mut reader, target).await?)?,
		original
	);

	set_system_packed(&mut db, neighbor, true, false).await?;
	let neighbor_packed = versions(&mut reader, neighbor).await?;
	assert!(!neighbor_packed.iter().any(|row| row.0 == "header"));
	set_system_packed(&mut db, target, false, false).await?;
	set_system_packed(&mut db, target, true, false).await?;
	assert_eq!(versions(&mut reader, neighbor).await?, neighbor_packed);
	for key in [target, neighbor] {
		assert!(directory(&mut reader, key).await?.is_some());
		assert_eq!(
			system_residency(&mut reader, key).await?.residency,
			Residency::SystemPacked
		);
	}
	assert_eq!(
		serde_json::to_value(read(&mut reader, target).await?)?,
		original
	);

	// A winning coordinate correction moves the authority and updates its
	// region bucket even if the new position no longer classifies.
	let mut moved = a.directory.clone();
	moved.position_ly.x = 100_000.;
	let mut evidence = a.directory_evidence.clone();
	evidence.position.observed_at = normalized_time(Some("2026-11-02T00:00:00Z"))?;
	ingest_index(&mut db, &moved, &evidence).await?;
	assert_ne!(membership(&mut reader, target).await?, Some(cell));
	let state = system_residency(&mut reader, target).await?;
	assert_eq!(
		(state.region, state.residency),
		(None, Residency::SystemPacked)
	);
	let bucket: i16 = sqlx::query_scalar(
		"SELECT region FROM edda_galaxy_v1.system_packed WHERE world=$1 AND address=$2",
	)
	.bind(world(target.world))
	.bind(target.address.to_string())
	.fetch_one(&mut reader)
	.await?;
	assert_eq!(bucket, 0);
	assert_eq!(
		read(&mut reader, target).await?.unwrap().details.unwrap(),
		a.details
	);
	pg.assert_storage_bound()?;
	db.close().await?;
	reader.close().await?;
	pg.stop().await
}
