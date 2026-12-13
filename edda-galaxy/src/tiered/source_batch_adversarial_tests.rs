//! Synthetic combined-boundary acceptance, not an importer or capacity forecast.
use super::*;
use crate::tiered::{markets, read as facade};
use chrono::{DateTime, SecondsFormat, TimeDelta};
use edda_test_support::IsolatedPostgres;
use sha2::{Digest, Sha256};
use std::time::Duration;

fn adapted(raw: &Value) -> Result<CanonicalInput> {
	let bytes = serde_json::to_vec(raw)?;
	spansh_record_with_raw_digest(
		raw,
		World::Live,
		None,
		&format!("{:x}", Sha256::digest(bytes)),
	)
}
fn generated(id: u64, y: f64) -> Result<CanonicalInput> {
	adapted(
		&json!({"id64":id,"name":format!("Synthetic S4 {id}"),"date":"2026-11-01 00:00:00","coords":{"x":0,"y":y,"z":0},"bodies":[]}),
	)
}
fn witness(id: u64, y: f64, slot: u64, now: &str) -> Result<CanonicalInput> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/semantic-roundtrip.json"
	))?;
	let mut raw = fixture["inputs"][0].clone();
	raw["id64"] = json!(id);
	raw["name"] = json!(format!("Synthetic S4 witness {id}"));
	raw["date"] = json!("2026-11-01 00:00:00");
	raw["coords"] = json!({"x":0,"y":y,"z":0});
	raw["bodies"][0]["futureNumbers"] =
		serde_json::from_str("{\"exponent\":1e-30,\"precise\":1.2345678901234567890123456789}")?;
	let station = &mut raw["bodies"][1]["stations"][0];
	station["id"] = json!(7_000_000 + slot);
	station["name"] = json!(format!("Synthetic S4 port {slot}"));
	station["futureStationObject"] = json!({"keep":slot});
	station["market"]["updateTime"] = json!(now);
	adapted(&raw)
}

async fn admission(
	pg: &IsolatedPostgres,
	db: &mut PgConnection,
) -> Result<(String, markets::VerifiedCharges)> {
	pg.assert_storage_bound()?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(db)
		.await?;
	// Only this owned synthetic cluster exists in the fixture's cost domain.
	// There are no external market/history/staging/backup files. Charge the
	// entire cluster conservatively as other bytes plus the fixed margin.
	// Measure free space on its actual temporary volume; the fixture's 256 MiB
	// lower bound alone would not satisfy the market's separate 20 GiB margin.
	let disk = std::process::Command::new("df")
		.args(["-Pk", "/private/tmp"])
		.env("LC_ALL", "C")
		.output()?;
	ensure!(
		disk.status.success(),
		"fixture volume free-space measurement failed"
	);
	let output = std::str::from_utf8(&disk.stdout)?;
	let free_bytes = output
		.lines()
		.nth(1)
		.and_then(|line| line.split_whitespace().nth(3))
		.context("fixture volume free bytes missing")?
		.parse::<u64>()?
		.checked_mul(1024)
		.context("free bytes overflow")?;
	let charges = markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: (DateTime::parse_from_rfc3339(&now)? + TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(
			20 * 1024 * 1024 * 1024 + pg.allocated_footprint_bytes()?.max(pg.footprint_bytes()?),
		),
		free_bytes: Some(free_bytes),
	};
	Ok((now, charges))
}
async fn bounded_source(
	pg: &IsolatedPostgres,
	tx: &mut Transaction<'_, Postgres>,
	inputs: &[SourceWrite<'_>],
) -> Result<Vec<SourceWriteReport>> {
	assert!((1..=1024).contains(&inputs.len()));
	assert!(encoded_bytes(&inputs, 8 * 1024 * 1024)? <= 8 * 1024 * 1024);
	let mut call = Box::pin(ingest_source_batch_tx(tx, inputs));
	loop {
		tokio::select! {
			result=&mut call => return result,
			()=tokio::time::sleep(Duration::from_millis(200)) => pg.assert_storage_bound()?,
		}
	}
}
async fn stage(
	pg: &IsolatedPostgres,
	tx: &mut Transaction<'_, Postgres>,
	inputs: &[SourceWrite<'_>],
	ordinal: i32,
) -> Result<()> {
	let (now, charges) = admission(pg, tx).await?;
	assert_eq!(
		markets::ingest_tx(tx, &[], &now, &charges, None)
			.await?
			.dispositions,
		[] as [edda_galaxy_contract::MarketDisposition; 0]
	);
	let reports = bounded_source(pg, tx, inputs).await?;
	assert_eq!(reports.len(), inputs.len());
	let commerce: Vec<_> = reports
		.iter()
		.flat_map(|r| r.pending_commerce.clone())
		.collect();
	for (input, report) in inputs.iter().zip(&reports) {
		assert_eq!(
			report.detail_written,
			matches!(input, SourceWrite::Details(_))
		);
		assert_eq!(
			serde_json::to_value(&report.pending_commerce)?,
			serde_json::to_value(input.details().map_or_default(|v| v.commerce.as_slice()))?
		);
	}
	if !commerce.is_empty() {
		let (now, charges) = admission(pg, tx).await?;
		let report = markets::ingest_tx(tx, &commerce, &now, &charges, None).await?;
		assert_eq!(
			report.dispositions.len(),
			commerce
				.iter()
				.filter(|v| !matches!(v, CommerceObservation::Context(_)))
				.count()
		);
	}
	sqlx::query("UPDATE public.s4_checkpoint SET ordinal=$1")
		.bind(ordinal)
		.execute(&mut **tx)
		.await?;
	Ok(())
}
async fn commit(
	pg: &IsolatedPostgres,
	db: &mut PgConnection,
	inputs: &[SourceWrite<'_>],
	ordinal: i32,
) -> Result<()> {
	let mut tx = db.begin().await?;
	stage(pg, &mut tx, inputs, ordinal).await?;
	tx.commit().await?;
	pg.assert_storage_bound()?;
	Ok(())
}
async fn checkpoint(db: &mut PgConnection) -> Result<i32> {
	Ok(
		sqlx::query_scalar("SELECT ordinal FROM public.s4_checkpoint")
			.fetch_one(db)
			.await?,
	)
}
async fn exact_read(
	db: &mut PgConnection,
	key: SystemKey,
	expected: &SystemDetails,
) -> Result<Value> {
	let read = facade(db, key).await?.context("missing source read")?;
	assert_eq!(
		semantic_hash(read.details.as_ref().context("missing source details")?)?,
		semantic_hash(expected)?
	);
	Ok(serde_json::to_value(read)?)
}

/// Validate every member, complete tree, external metadata/bounds and SQL guard.
async fn all_authority(
	db: &mut PgConnection,
	expected: &BTreeMap<SystemKey, SystemDetails>,
) -> Result<()> {
	let rows=sqlx::query("SELECT cell,state,address,depth,canonical_bytes,ARRAY[public.cube_ll_coord(bounds,1),public.cube_ll_coord(bounds,2),public.cube_ll_coord(bounds,3)] AS low,ARRAY[public.cube_ur_coord(bounds,1),public.cube_ur_coord(bounds,2),public.cube_ur_coord(bounds,3)] AS high FROM edda_galaxy_v1.chunk WHERE world='live' ORDER BY cell").fetch_all(&mut *db).await?;
	let mut actual = BTreeSet::new();
	for row in rows {
		let bytes: Vec<u8> = row.try_get("cell")?;
		sqlx::query("SELECT edda_galaxy_v1.assert_chunk('live',$1)")
			.bind(&bytes)
			.execute(&mut *db)
			.await?;
		let state: String = row.try_get("state")?;
		if state == "internal" {
			continue;
		}
		let first: String = sqlx::query_scalar(
			"SELECT address FROM edda_galaxy_v1.membership WHERE world='live' AND cell=$1 LIMIT 1",
		)
		.bind(&bytes)
		.fetch_one(&mut *db)
		.await?;
		let cell = membership(db, key("live", &first)?).await?.unwrap();
		assert_eq!(cell.compact().as_slice(), bytes);
		assert_eq!(cell.readable(), row.try_get::<String, _>("address")?);
		assert_eq!(i16::from(cell.depth()), row.try_get::<i16, _>("depth")?);
		let (low, high) = cell.bounds_ticks();
		assert_eq!(
			low.map(|v| f64::from(i32::try_from(v).expect("bounded fixture value")) / 1024.)
				.to_vec(),
			row.try_get::<Vec<f64>, _>("low")?
		);
		assert_eq!(
			high.map(|v| f64::from(i32::try_from(v).expect("bounded fixture value")) / 1024.)
				.to_vec(),
			row.try_get::<Vec<f64>, _>("high")?
		);
		let trees = trees(db, World::Live, cell).await?;
		assert!(trees.len() <= SPLIT_SYSTEMS);
		let envelope = PackedDetails {
			contract: VERSION.into(),
			systems: trees.clone(),
		};
		let members = trees.iter().map(|t| t.key).collect();
		assert!(envelope.validate(World::Live, &members)? <= SPLIT_BYTES);
		let encoded = codec::packed(&envelope)?;
		let physical = encoded_bytes(&encoded, MAX_CHUNK_BYTES)?;
		assert!(physical <= SPLIT_BYTES);
		assert_eq!(
			row.try_get::<i32, _>("canonical_bytes")?,
			if state == "packed" {
				i32::try_from(physical).expect("bounded fixture value")
			} else {
				0
			}
		);
		for tree in trees {
			assert!(actual.insert(tree.key), "duplicate tree authority");
			let (entry, _) = directory(db, tree.key).await?.unwrap();
			assert!(cell.contains(entry.position_ly)?);
			let assembled = SystemDetails::from_parts(metadata(db, tree.key).await?, tree)?;
			assert_eq!(
				semantic_hash(&assembled)?,
				semantic_hash(
					expected
						.get(&assembled.key)
						.context("unexpected retained key")?
				)?
			);
		}
	}
	assert_eq!(actual, expected.keys().copied().collect());
	let members: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.membership")
		.fetch_one(&mut *db)
		.await?;
	assert_eq!(
		members,
		i64::try_from(expected.len()).expect("bounded fixture value")
	);
	// Parent body FK must point at a complete unpacked body, never an orphan.
	let orphan:i64=sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.station_detail s LEFT JOIN edda_galaxy_v1.body_detail b ON (s.world,s.system_address,s.parent_kind,s.parent_id)=(b.world,b.system_address,b.identity_kind,b.identity_id) WHERE s.parent_kind IS NOT NULL AND b.identity_id IS NULL").fetch_one(&mut *db).await?;
	assert_eq!(orphan, 0);
	let mut tx = db.begin().await?;
	sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
		.execute(&mut *tx)
		.await?;
	tx.rollback().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit synthetic combined source/split/snapshot proof; one owned PostgreSQL cluster, 256 MiB/240 seconds"]
async fn source_batches_split_reconcile_and_publish_atomically() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut writer_connection = database.connect().await?;
	let mut observer = database.connect().await?;
	let mut reader = database.connect().await?;
	let mut locker = database.connect().await?;
	migrate_tiered(&mut writer_connection).await?;
	sqlx::raw_sql("CREATE TABLE public.s4_checkpoint(ordinal integer NOT NULL); INSERT INTO public.s4_checkpoint VALUES(0)").execute(&mut writer_connection).await?;
	let (now, _) = admission(&pg, &mut writer_connection).await?;
	let mut inputs = Vec::new();
	for index in 0..1024 {
		let id = if index == 1023 { u64::MAX } else { index + 1 };
		let y = if index % 2 == 0 {
			f64::from(u32::try_from(index).expect("bounded fixture value")) / 4096.
		} else {
			512. + f64::from(u32::try_from(index).expect("bounded fixture value")) / 4096.
		};
		inputs.push(if index < 2 || index == 1023 {
			witness(id, y, index, &now)?
		} else {
			generated(id, y)?
		});
	}
	let mut expected: BTreeMap<_, _> = inputs
		.iter()
		.map(|i| (i.directory.key, i.details.clone()))
		.collect();
	let index_only = generated(9000, 32.)?;
	for (batch, records) in inputs.chunks(128).enumerate() {
		let mut writes: Vec<_> = records.iter().map(SourceWrite::Details).collect();
		if batch == 0 {
			writes.push(SourceWrite::Index(
				&index_only.directory,
				&index_only.directory_evidence,
			));
		}
		let started = std::time::Instant::now();
		commit(
			&pg,
			&mut writer_connection,
			&writes,
			i32::try_from(batch + 1).expect("bounded fixture value"),
		)
		.await?;
		assert_eq!(
			checkpoint(&mut observer).await?,
			i32::try_from(batch + 1).expect("bounded fixture value")
		);
		println!(
			"{}",
			json!({"phase":"seed_source_batches","committed_details":(batch+1)*128,"batch_elapsed_seconds":started.elapsed().as_secs_f64(),"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
		);
	}
	let first = &inputs[0];
	let root = Cell::root_for(first.directory.position_ly)?;
	assert!(
		facade(&mut observer, index_only.directory.key)
			.await?
			.unwrap()
			.details
			.is_none()
	);
	assert_eq!(
		membership(&mut observer, first.directory.key).await?,
		Some(root)
	);
	all_authority(&mut observer, &expected).await?;
	let original = exact_read(&mut reader, first.directory.key, &first.details).await?;
	// A real RR request spans a packed -> complete domain-row transition.
	let old = read::read_boundary(&mut reader, first.directory.key, async {
		set_packed(&mut writer_connection, World::Live, root, false).await?;
		Ok(())
	})
	.await?
	.unwrap();
	assert_eq!(serde_json::to_value(old)?, original);
	assert_eq!(
		exact_read(&mut observer, first.directory.key, &first.details).await?,
		original
	);
	let domain:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.body_detail),(SELECT count(*) FROM edda_galaxy_v1.station_detail)").fetch_one(&mut writer_connection).await?;
	assert_eq!(domain, (6, 3));

	// Cancel after old unpacked parent authority has actually been removed, at
	// the INSERT of its internal replacement. Another connection gates it.
	let extra = witness(2000, 768., 2000, &now)?;
	sqlx::raw_sql("CREATE FUNCTION public.s4_wait() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.state='internal' THEN PERFORM pg_advisory_xact_lock(6731899996); END IF; RETURN NEW; END $$; CREATE TRIGGER s4_wait BEFORE INSERT ON edda_galaxy_v1.chunk FOR EACH ROW EXECUTE FUNCTION public.s4_wait()")
		.execute(&mut writer_connection).await?;
	sqlx::query("SELECT pg_advisory_lock(6731899996)")
		.execute(&mut locker)
		.await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut writer_connection)
		.await?;
	let locker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut locker)
		.await?;
	let mut tx = writer_connection.begin().await?;
	let (clock, charges) = admission(&pg, &mut tx).await?;
	markets::ingest_tx(&mut tx, &[], &clock, &charges, None).await?;
	let writes = [SourceWrite::Details(&extra)];
	let mut waiting = Box::pin(bounded_source(&pg, &mut tx, &writes));
	let blocked = tokio::select! {
		result=&mut waiting => anyhow::bail!("split unexpectedly bypassed replacement barrier: {}",result.is_ok()),
		blocked=async {
			for _ in 0..300 {
				let blocked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event='advisory' AND $2=ANY(pg_blocking_pids($1)))").bind(pid).bind(locker_pid).fetch_one(&mut observer).await?;
				if blocked {return Ok::<_,anyhow::Error>(true);}
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
			Ok(false)
		} => blocked?,
	};
	assert!(blocked);
	assert_eq!(checkpoint(&mut observer).await?, 8);
	assert_eq!(
		exact_read(&mut reader, first.directory.key, &first.details).await?,
		original
	);
	let root_free: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
		.bind(root.root_lock(World::Live)?)
		.fetch_one(&mut observer)
		.await?;
	assert!(
		!root_free,
		"competing writer bypassed root exclusion during split"
	);
	drop(waiting);
	sqlx::query("SELECT pg_advisory_unlock(6731899996)")
		.execute(&mut locker)
		.await?;
	assert!(directory(&mut tx, extra.directory.key).await?.is_none());
	tx.rollback().await?;
	assert_eq!(checkpoint(&mut observer).await?, 8);
	assert_eq!(
		membership(&mut observer, first.directory.key).await?,
		Some(root)
	);
	all_authority(&mut observer, &expected).await?;
	sqlx::raw_sql("DROP TRIGGER s4_wait ON edda_galaxy_v1.chunk; DROP FUNCTION public.s4_wait()")
		.execute(&mut writer_connection)
		.await?;
	pg.assert_storage_bound()?;

	// Complete that count split under a reader paused after membership lookup.
	let old = read::read_boundary(&mut reader, first.directory.key, async {
		commit(
			&pg,
			&mut writer_connection,
			&[SourceWrite::Details(&extra)],
			9,
		)
		.await
	})
	.await?
	.unwrap();
	assert_eq!(serde_json::to_value(old)?, original);
	expected.insert(extra.directory.key, extra.details.clone());
	let state: String =
		sqlx::query_scalar("SELECT state FROM edda_galaxy_v1.chunk WHERE world='live' AND cell=$1")
			.bind(root.compact().to_vec())
			.fetch_one(&mut writer_connection)
			.await?;
	assert_eq!(state, "internal");
	assert_eq!(
		membership(&mut observer, first.directory.key)
			.await?
			.unwrap()
			.depth(),
		1
	);
	for input in [&inputs[0], &inputs[1], &inputs[1023], &extra] {
		exact_read(&mut observer, input.directory.key, &input.details).await?;
	}
	all_authority(&mut observer, &expected).await?;

	// Stale detail coordinates lose across source batches. Partial bodies do
	// not delete station/parent or unsupported facts; old temperature wins.
	let older_observation = adapted(
		&json!({"id64":first.directory.key.address.get(),"name":"Stale name","coords":{"x":0,"y":-4096,"z":0},"date":"2026-10-01 00:00:00","bodies":[{"bodyId":1,"id64":18_446_744_073_709_551_614_u64,"updateTime":"2026-10-01 00:00:00","surfaceTemperature":120.5,"futureBodyObject":{"fromStale":true}}]}),
	)?;
	let updated = reconcile_details(&first.details, &older_observation.details)?;
	assert_eq!(updated.bodies.len(), 2);
	assert_eq!(updated.stations.len(), 1);
	assert_eq!(
		updated
			.bodies
			.iter()
			.find(|b| b.identity == BodyIdentity::GameBodyId(SystemAddress::new(1)))
			.unwrap()
			.temperature_k
			.as_ref()
			.unwrap()
			.value
			.get(),
		150.5
	);
	let planet = updated
		.bodies
		.iter()
		.find(|b| b.identity == BodyIdentity::GameBodyId(SystemAddress::new(1)))
		.unwrap();
	assert_eq!(
		planet.extensions["spansh"]["futureBodyObject"].reported_value()?,
		json!({"kept":1,"fromStale":true})
	);
	assert_eq!(
		updated.stations[0].parent_body.as_ref().unwrap().value,
		first.details.stations[0]
			.parent_body
			.as_ref()
			.unwrap()
			.value
	);
	assert_eq!(
		updated.stations[0].extensions["spansh"]["futureStationObject"].reported_value()?,
		json!({"keep":0})
	);
	let coordinate_input = |y, date| {
		adapted(
			&json!({"id64":first.directory.key.address.get(),"name":first.directory.name,"coords":{"x":0,"y":y,"z":0},"date":date,"bodies":[]}),
		)
	};
	let intermediate = coordinate_input(-2048., "2026-11-03 00:00:00")?;
	let final_input = coordinate_input(4096., "2026-11-04 00:00:00")?;
	let (intermediate_entry, intermediate_stamp) =
		(intermediate.directory, intermediate.directory_evidence);
	let (final_entry, final_stamp) = (final_input.directory, final_input.directory_evidence);
	// A fully staged source/commerce/checkpoint update also rolls back together.
	let update_batch = [
		SourceWrite::Index(&intermediate_entry, &intermediate_stamp),
		SourceWrite::Details(&older_observation),
		SourceWrite::Index(&final_entry, &final_stamp),
		SourceWrite::Index(
			&older_observation.directory,
			&older_observation.directory_evidence,
		),
	];
	let rolled_back = witness(3000, 800., 3000, &now)?;
	let rollback_changes = [
		SourceWrite::Index(&intermediate_entry, &intermediate_stamp),
		SourceWrite::Details(&older_observation),
		SourceWrite::Index(&final_entry, &final_stamp),
		SourceWrite::Index(
			&older_observation.directory,
			&older_observation.directory_evidence,
		),
		SourceWrite::Details(&rolled_back),
	];
	let mut tx = writer_connection.begin().await?;
	stage(&pg, &mut tx, &rollback_changes, 10).await?;
	let pending_heads: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.head")
		.fetch_one(&mut *tx)
		.await?;
	assert_eq!(pending_heads, 5);
	let visible_heads: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.head")
		.fetch_one(&mut observer)
		.await?;
	assert_eq!(visible_heads, 4);
	assert_eq!(checkpoint(&mut observer).await?, 9);
	assert_eq!(
		exact_read(&mut reader, first.directory.key, &first.details).await?,
		original
	);
	tx.rollback().await?;
	assert!(
		directory(&mut observer, rolled_back.directory.key)
			.await?
			.is_none()
	);
	let visible_heads: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.head")
		.fetch_one(&mut observer)
		.await?;
	assert_eq!(visible_heads, 4);
	assert_eq!(checkpoint(&mut observer).await?, 9);
	assert_eq!(
		exact_read(&mut reader, first.directory.key, &first.details).await?,
		original
	);
	let old = read::read_boundary(&mut reader, first.directory.key, async {
		commit(&pg, &mut writer_connection, &update_batch, 10).await?;
		let cell = membership(&mut writer_connection, first.directory.key)
			.await?
			.unwrap();
		set_packed(&mut writer_connection, World::Live, cell, false).await?;
		Ok(())
	})
	.await?
	.unwrap();
	assert_eq!(serde_json::to_value(old)?, original);
	expected.insert(first.directory.key, updated.clone());
	assert_eq!(
		facade(&mut observer, first.directory.key)
			.await?
			.unwrap()
			.position_ly
			.unwrap()
			.value
			.y,
		4096.
	);
	let moved = exact_read(&mut observer, first.directory.key, &updated).await?;
	let cell = membership(&mut writer_connection, first.directory.key)
		.await?
		.unwrap();
	assert!(cell.contains(final_entry.position_ly)?);
	let old = read::read_boundary(&mut reader, first.directory.key, async {
		set_packed(&mut writer_connection, World::Live, cell, true).await
	})
	.await?
	.unwrap();
	assert_eq!(serde_json::to_value(old)?, moved);
	assert_eq!(
		exact_read(&mut observer, first.directory.key, &updated).await?,
		moved
	);
	// Replay stale input in a new outer batch leaves winning geometry unchanged.
	commit(
		&pg,
		&mut writer_connection,
		&[SourceWrite::Details(&older_observation)],
		11,
	)
	.await?;
	assert_eq!(
		exact_read(&mut observer, first.directory.key, &updated).await?,
		moved
	);
	all_authority(&mut observer, &expected).await?;
	assert_eq!(checkpoint(&mut observer).await?, 11);
	let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.system_index),(SELECT count(*) FROM edda_market.head),(SELECT count(*) FROM edda_galaxy.entity WHERE kind='system')").fetch_one(&mut writer_connection).await?;
	assert_eq!(counts, (1026, 4, 0));
	for input in [&inputs[0], &inputs[1], &inputs[1023], &extra] {
		let market_observation = input
			.commerce
			.iter()
			.find_map(|o| {
				if let CommerceObservation::Commodity(o) = o {
					Some(o)
				} else {
					None
				}
			})
			.unwrap();
		assert_eq!(
			market_observation.snapshot.value.commodities["gold"].stock,
			Some(5)
		);
		let history = markets::history(&mut observer, market_observation.key, 8).await?;
		assert_eq!(history.observations.len(), 1);
		assert_eq!(
			semantic_hash(&history.observations[0])?,
			semantic_hash(market_observation)?
		);
	}

	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"source_batches_split_reconcile_and_publish_atomically","retained_systems":expected.len(),"source_call_max_records":129,"source_call_logical_byte_limit":8*1024*1024,"witness_systems":4,"real_count_split":true,"split_from_unpacked":true,"first_read_exact":true,"reader_barriers":["unpack","split","cross_root_move_and_unpack","pack"],"split_cancellation":true,"stale_and_repeated_coordinates":true,"market_then_storage_then_commerce_then_checkpoint":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?,"not_a_capacity_forecast":true})
	);
	writer_connection.close().await?;
	reader.close().await?;
	observer.close().await?;
	locker.close().await?;
	pg.stop().await?;
	Ok(())
}
