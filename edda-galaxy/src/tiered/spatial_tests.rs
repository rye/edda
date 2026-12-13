use super::*;
use edda_test_support::IsolatedPostgres;
use std::time::Duration;

fn input(id: u64, x: f64) -> Result<CanonicalInput> {
	spansh_record(
		&json!({"id64":id,"name":format!("Synthetic {id}"),"coords":{"x":x,"y":0,"z":0},"date":"2026-11-01 00:00:00","bodies":[]}),
		World::Live,
		None,
	)
}

#[test]
fn spatial_child_boundaries_and_world_lock_keys() -> Result<()> {
	for x in [
		-10_000_000.,
		-1024.,
		-0.0001,
		0.,
		511.9999,
		512.,
		10_000_000.,
	] {
		let position = PositionLy { x, y: x, z: x };
		let mut cell = Cell::root_for(position)?;
		for _ in 0..MAX_DEPTH {
			cell = child_for(cell, position)?;
			assert!(cell.contains(position)?);
		}
		let (lo, hi) = cell.bounds_ticks();
		assert_eq!(lo.map(|v| v + 1), hi);
		assert!(child_for(cell, position).is_err());
		assert_ne!(cell.root_lock(World::Live)?, cell.root_lock(World::Legacy)?);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "explicit synthetic owned PostgreSQL spatial proof; 256 MiB/300 seconds"]
async fn atomic_spatial_storage() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(300), proof()).await??;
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
	let first = input(u64::MAX, 0.)?;
	let root = Cell::root_for(first.directory.position_ly)?;
	// New directory-only entries never acquire an invented empty retained tree.
	ingest_index(&mut db, &first.directory, &first.directory_evidence).await?;
	assert!(
		read(&mut reader, first.directory.key)
			.await?
			.unwrap()
			.details
			.is_none()
	);
	ingest_details(&mut db, &first).await?;
	// Seed a legal full leaf through the same guarded publisher, synthetic only.
	let mut write = Write::begin(&mut db).await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(DIRECTORY_ADVISORY_LOCK)
		.execute(&mut *write.tx)
		.await?;
	write.root(World::Live, root).await?;
	write.lock_chunks(World::Live, [root]).await?;
	let mut trees = vec![first.details.clone().into_parts().1];
	for id in 1..SPLIT_SYSTEMS as u64 {
		let i = input(id, 0.)?;
		put_directory(&mut write.tx, &i.directory, &i.directory_evidence).await?;
		put_metadata(&mut write.tx, &i.details).await?;
		trees.push(i.details.into_parts().1);
		if id % 64 == 0 {
			pg.assert_storage_bound()?;
		}
	}
	write
		.publish(World::Live, root, trees, false, &BTreeSet::new())
		.await?;
	write.commit().await?;
	set_system_packed(&mut db, first.directory.key, true, false).await?;
	let extra = input(2000, 1. / 1024.)?;
	// Fault after parent authority is removed must restore the old leaf.
	sqlx::raw_sql("CREATE FUNCTION public.s_fault() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.state='internal' THEN RAISE EXCEPTION 'synthetic split fault'; END IF; RETURN NEW; END $$; CREATE TRIGGER s_fault BEFORE INSERT ON edda_galaxy_v1.chunk FOR EACH ROW EXECUTE FUNCTION public.s_fault()")
		.execute(&mut db).await?;
	assert!(ingest_details(&mut db, &extra).await.is_err());
	assert_eq!(
		membership(&mut reader, first.directory.key).await?,
		Some(root)
	);
	assert!(directory(&mut reader, extra.directory.key).await?.is_none());
	sqlx::raw_sql("DROP TRIGGER s_fault ON edda_galaxy_v1.chunk; DROP FUNCTION public.s_fault()")
		.execute(&mut db)
		.await?;
	// Cancellation at the internal-node INSERT, after old authority removal.
	let mut locker = database.connect().await?;
	sqlx::query("SELECT pg_advisory_lock(6731899998)")
		.execute(&mut locker)
		.await?;
	sqlx::raw_sql("CREATE FUNCTION public.s_wait() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.state='internal' THEN PERFORM pg_advisory_xact_lock(6731899998); END IF; RETURN NEW; END $$; CREATE TRIGGER s_wait BEFORE INSERT ON edda_galaxy_v1.chunk FOR EACH ROW EXECUTE FUNCTION public.s_wait()")
		.execute(&mut db).await?;
	let mut cancelled = database.connect().await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut cancelled)
		.await?;
	let mut task = Box::pin(ingest_details(&mut cancelled, &extra));
	// The fixture timeout bounds both the split and the lock observation.
	tokio::select! {
		result = &mut task => anyhow::bail!("split completed unexpectedly: {result:?}"),
		waiting = async {
			loop {
				let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_locks WHERE pid=$1 AND locktype='advisory' AND objsubid=1 AND ((classid::bigint<<32)|objid::bigint)=6731899998 AND NOT granted)").bind(pid).fetch_one(&mut reader).await?;
				if waiting { return Ok::<_,sqlx::Error>(()); }
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		} => waiting?,
	};
	let excluded: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
		.bind(root.root_lock(World::Live)?)
		.fetch_one(&mut reader)
		.await?;
	assert!(!excluded);
	drop(task);
	drop(cancelled);
	sqlx::query("SELECT pg_advisory_unlock(6731899998)")
		.execute(&mut locker)
		.await?;
	// Acquiring the same root waits for cancelled work to release ownership.
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(root.root_lock(World::Live)?)
		.execute(&mut db)
		.await?;
	assert_eq!(
		membership(&mut reader, first.directory.key).await?,
		Some(root)
	);
	sqlx::raw_sql("DROP TRIGGER s_wait ON edda_galaxy_v1.chunk; DROP FUNCTION public.s_wait()")
		.execute(&mut db)
		.await?;
	// Real concurrent connection commits while the read is paused after lookup.
	let before = read::read_boundary(&mut reader, first.directory.key, async {
		ingest_details(&mut db, &extra).await?;
		Ok(())
	})
	.await?
	.unwrap();
	assert_eq!(
		semantic_hash(before.details.as_ref().unwrap())?,
		semantic_hash(&first.details)?
	);
	let leaf = membership(&mut db, first.directory.key).await?.unwrap();
	assert_eq!(leaf.depth(), MAX_DEPTH);
	assert_eq!(
		system_residency(&mut reader, first.directory.key)
			.await?
			.residency,
		Residency::SystemPacked
	);
	assert_eq!(
		system_residency(&mut reader, input(1, 0.)?.directory.key)
			.await?
			.residency,
		Residency::Unpacked
	);
	assert_ne!(
		leaf,
		membership(&mut db, extra.directory.key).await?.unwrap()
	);
	pg.assert_storage_bound()?;
	// Root topology survives index-only movement of all members out of a leaf.
	let mut moved = input(u64::MAX, -2048.)?;
	moved.directory_evidence.position.observed_at = normalized_time(Some("2026-11-02T00:00:00Z"))?;
	ingest_index(&mut db, &moved.directory, &moved.directory_evidence).await?;
	let retained = read(&mut reader, moved.directory.key).await?.unwrap();
	assert_eq!(
		semantic_hash(retained.details.as_ref().unwrap())?,
		semantic_hash(&first.details)?
	);
	let moved_cell = membership(&mut db, moved.directory.key).await?.unwrap();
	set_packed(&mut db, World::Live, moved_cell, false).await?;
	set_packed(&mut db, World::Live, moved_cell, true).await?;
	assert_eq!(
		semantic_hash(
			read(&mut reader, moved.directory.key)
				.await?
				.unwrap()
				.details
				.as_ref()
				.unwrap()
		)?,
		semantic_hash(&first.details)?
	);
	// Put it back; no merge occurs, and missing children resolve under internals.
	moved.directory.position_ly.x = 0.;
	moved.directory_evidence.position.observed_at = normalized_time(Some("2026-11-03T00:00:00Z"))?;
	ingest_index(&mut db, &moved.directory, &moved.directory_evidence).await?;
	assert_eq!(membership(&mut db, moved.directory.key).await?, Some(leaf));
	let overflow = input(2001, 0.)?;
	assert!(ingest_details(&mut db, &overflow).await.is_err());
	assert!(directory(&mut db, overflow.directory.key).await?.is_none());
	let rows = sqlx::query("SELECT cell,address,depth,public.cube_ll_coord(bounds,1) AS low,public.cube_ur_coord(bounds,1) AS high FROM edda_galaxy_v1.chunk WHERE world='live'").fetch_all(&mut db).await?;
	for row in rows {
		let bytes: Vec<u8> = row.try_get("cell")?;
		sqlx::query("SELECT edda_galaxy_v1.assert_chunk('live',$1)")
			.bind(bytes)
			.execute(&mut db)
			.await?;
		let lo: f64 = row.try_get("low")?;
		let hi: f64 = row.try_get("high")?;
		assert_eq!(
			hi - lo,
			1024.
				/ f64::from(
					u32::try_from(1u64 << row.try_get::<i16, _>("depth")?)
						.expect("bounded fixture value")
				)
		);
	}
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.membership")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(count, 1025);
	assert!(set_packed(&mut db, World::Live, root, false).await.is_err());
	// Shared adapter fixture, including source-number codec and parent FKs,
	// split by bytes rather than member count. A single exceptional system may
	// exceed the soft target, but remains subject to both hard ceilings.
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/semantic-roundtrip.json"
	))?;
	let mut raw = fixture["inputs"][0].clone();
	raw["id64"] = json!(3000);
	raw["coords"] = json!({"x":0,"y":4096,"z":0});
	raw["bodies"][0]["syntheticLarge"] = json!("a".repeat(5 * 1024 * 1024));
	let large = spansh_record(&raw, World::Live, None)?;
	ingest_details(&mut db, &large).await?;
	let large_root = membership(&mut db, large.directory.key).await?.unwrap();
	assert_eq!(large_root.depth(), 0);
	raw["id64"] = json!(3001);
	raw["coords"]["y"] = json!(4608);
	raw["bodies"][0]["syntheticLarge"] = json!("b".repeat(1024));
	let small = spansh_record(&raw, World::Live, None)?;
	ingest_details(&mut db, &small).await?;
	let large_leaf = membership(&mut db, large.directory.key).await?.unwrap();
	assert_eq!(large_leaf.depth(), 1);
	set_packed(&mut db, World::Live, large_leaf, false).await?;
	assert_eq!(
		semantic_hash(
			read(&mut reader, large.directory.key)
				.await?
				.unwrap()
				.details
				.as_ref()
				.unwrap()
		)?,
		semantic_hash(&large.details)?
	);
	set_packed(&mut db, World::Live, large_leaf, true).await?;
	assert_eq!(
		semantic_hash(
			read(&mut reader, large.directory.key)
				.await?
				.unwrap()
				.details
				.as_ref()
				.unwrap()
		)?,
		semantic_hash(&large.details)?
	);
	// The private commit guard rejects a member without its external directory.
	let mut invalid = Write::begin(&mut db).await?;
	invalid.root(World::Legacy, root).await?;
	let mut bad = first.details.clone().into_parts().1;
	bad.key.world = World::Legacy;
	invalid
		.publish(World::Legacy, root, vec![bad], true, &BTreeSet::new())
		.await?;
	assert!(invalid.commit().await.is_err());
	assert!(
		membership(
			&mut reader,
			SystemKey {
				world: World::Legacy,
				..first.directory.key
			}
		)
		.await?
		.is_none()
	);
	pg.assert_storage_bound()?;
	println!(
		"synthetic spatial proof: 1025 members, depth 20, split rollback/cancellation, root exclusion, snapshot split, index move, pack/unpack; allocated={}",
		pg.allocated_footprint_bytes()?
	);
	reader.close().await?;
	locker.close().await?;
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[test]
fn logical_and_encoded_caps_include_escape_and_envelope_overhead() -> Result<()> {
	let f: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/semantic-roundtrip.json"
	))?;
	let mut raw = f["inputs"][0].clone();
	// Logical JSON uses two bytes per quote. Physical source-json-v1 uses four.
	raw["bodies"][0]["syntheticLarge"] = json!("\"".repeat(16 * 1024 * 1024));
	let input = spansh_record(&raw, World::Live, None)?;
	assert!(encoded_bytes(&input.details, MAX_SYSTEM_BYTES).is_ok());
	assert!(codec::system_bytes(&input.details).is_err());
	let envelope = PackedDetails {
		contract: VERSION.into(),
		systems: vec![input.details.into_parts().1],
	};
	assert!(encoded_bytes(&envelope, MAX_CHUNK_BYTES).is_ok());
	assert!(codec::packed(&envelope).is_err());
	// Exact logical counter boundary, including the complete envelope.
	let n = encoded_bytes(&envelope, MAX_CHUNK_BYTES)?;
	assert_eq!(encoded_bytes(&envelope, n)?, n);
	assert!(encoded_bytes(&envelope, n - 1).is_err());
	drop(envelope);
	raw["bodies"][0]["syntheticLarge"] = json!("a".repeat(MAX_SYSTEM_BYTES));
	assert!(spansh_record(&raw, World::Live, None).is_err());
	Ok(())
}
