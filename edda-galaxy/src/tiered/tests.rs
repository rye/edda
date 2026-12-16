use super::*;
use edda_test_support::IsolatedPostgres;
use std::time::Duration;

#[path = "pending_tests.rs"]
mod pending_tests;

fn fixture() -> Value {
	serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/semantic-roundtrip.json"
	))
	.unwrap()
}
fn regressions() -> Value {
	serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/adapter-regressions.json"
	))
	.unwrap()
}

const PERMUTATIONS: [[usize; 3]; 6] = [
	[0, 1, 2],
	[0, 2, 1],
	[1, 0, 2],
	[1, 2, 0],
	[2, 0, 1],
	[2, 1, 0],
];

fn assert_late_alias(details: &SystemDetails, expected: &Value) -> Result<()> {
	assert_eq!(
		details.bodies.len(),
		usize::try_from(expected["body_count"].as_u64().unwrap()).expect("bounded fixture value")
	);
	let body = &details.bodies[0];
	assert_eq!(
		serde_json::to_value(&body.identity)?,
		json!({"kind":"game_body_id","id":expected["body_id"]})
	);
	assert_eq!(json!(body.body_address), expected["body_address"]);
	assert_eq!(json!(body.name.as_ref().unwrap().value), expected["name"]);
	assert_eq!(
		json!(body.body_type.as_ref().unwrap().value),
		expected["type"]
	);
	assert_eq!(
		body.temperature_k.as_ref().unwrap().value.get(),
		expected["temperature_k"].as_f64().unwrap()
	);
	assert_eq!(
		body.extensions["spansh"]["radius"].reported_value()?,
		expected["radius"]
	);
	assert_eq!(
		json!(body.landable.as_ref().unwrap().value),
		expected["landable"]
	);
	assert_eq!(
		body.identity_support.len(),
		usize::try_from(expected["identity_support_count"].as_u64().unwrap())
			.expect("bounded fixture value")
	);
	assert_eq!(details.stations.len(), 1);
	let station = &details.stations[0];
	assert_eq!(station.parent_body.as_ref().unwrap().value, body.identity);
	assert_eq!(
		station.parent_body.as_ref().unwrap().support.len(),
		usize::try_from(expected["station_parent_support_count"].as_u64().unwrap())
			.expect("bounded fixture value")
	);
	assert_eq!(
		station.extensions["edda.v1"]["parentBodyEvidence"]
			.observations
			.len(),
		usize::try_from(
			expected["station_parent_original_observations"]
				.as_u64()
				.unwrap()
		)
		.expect("bounded fixture value")
	);
	Ok(())
}
fn inputs(f: &Value) -> Result<Vec<CanonicalInput>> {
	f["inputs"]
		.as_array()
		.unwrap()
		.iter()
		.map(|v| spansh_record(v, World::Live, Some(&"a".repeat(64))))
		.collect()
}

#[test]
fn application_futures_remain_send() {
	fn send(_: impl Send) {}
	fn check(db: &mut PgConnection, input: &CanonicalInput, cell: Cell) {
		send(read(db, input.directory.key));
		send(ingest_details(db, input));
		send(set_packed(db, input.directory.key.world, cell, true));
		send(crate::read_system(db, input.directory.key.address.get()));
		send(crate::read_body(db, input.directory.key.address.get(), 1));
		let q = CommodityQuery {
			commodity: "gold".into(),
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
		send(crate::tiered::find_commodity(db, &q));
	}
	let _ = check;
}

#[test]
fn adapter_preserves_the_shared_semantic_fixture() -> Result<()> {
	let f = fixture();
	let inputs = inputs(&f)?;
	let expected = &f["expected"];
	let details = reconcile_details(&inputs[0].details, &inputs[1].details)?;
	assert_eq!(
		json!(
			details
				.bodies
				.iter()
				.map(|b| match b.identity {
					BodyIdentity::GameBodyId(id) => id.to_string(),
					BodyIdentity::BodyAddress(_) => panic!("expected game ID"),
				})
				.collect::<Vec<_>>()
		),
		expected["body_ids"]
	);
	assert_eq!(details.metadata.population.as_ref().unwrap().value, 0);
	assert_eq!(
		details.metadata.primary_star_class.as_ref().unwrap().value,
		expected["primary_star_class"].as_str().unwrap()
	);
	let body = details
		.bodies
		.iter()
		.find(|b| b.identity == BodyIdentity::GameBodyId(SystemAddress::new(1)))
		.unwrap();
	assert_eq!(
		body.temperature_k.as_ref().unwrap().value.get(),
		expected["retained_temperature_k"].as_f64().unwrap()
	);
	assert_eq!(
		json!(body.temperature_k.as_ref().unwrap().observed_at),
		expected["retained_temperature_time"]
	);
	assert!(!body.landable.as_ref().unwrap().value);
	assert_eq!(
		body.extensions["spansh"]["futureBodyObject"].reported_value()?,
		json!({"kept":1,"added":2})
	);
	assert_eq!(
		inputs
			.iter()
			.flat_map(|i| &i.commerce)
			.filter(|c| matches!(c, CommerceObservation::Commodity(_)))
			.count(),
		1
	);
	assert!(inputs[0].commerce.iter().any(|c|matches!(c,CommerceObservation::Commodity(o) if o.snapshot.value.commodities["gold"].stock==Some(5))));
	assert_eq!(
		semantic_hash(&details)?,
		semantic_hash(&reconcile_details(&details, &inputs[0].details)?)?
	);
	let mut unknown = f["inputs"][0].clone();
	unknown["future"] = json!({"nestedMarket":{"stock":1}});
	assert!(spansh_record(&unknown, World::Live, None).is_err());
	Ok(())
}

#[test]
fn duplicate_extension_observations_coalesce_in_both_orders_and_replay() -> Result<()> {
	let one = spansh_record(&fixture()["inputs"][0], World::Live, None)?.details;
	let field = "futureSystemField";
	let first = &one.metadata.extensions["spansh"][field].observations[0];
	let mut second = first.clone();
	let mut witness = first.support.first().unwrap().clone();
	witness.record_sha256 = "b".repeat(64);
	assert!(!first.support.contains(&witness));
	second.support = [witness.clone()].into();

	let mut two = one.clone();
	two.metadata
		.extensions
		.get_mut("spansh")
		.unwrap()
		.get_mut(field)
		.unwrap()
		.observations
		.push(second);
	let mut absent = one.clone();
	absent
		.metadata
		.extensions
		.get_mut("spansh")
		.unwrap()
		.remove(field);

	let result = assert_overlay_replay(&one, &two)?;
	let history = &result.metadata.extensions["spansh"][field].observations;
	let mut coalesced = first.clone();
	coalesced.support.insert(witness);
	assert_eq!(history, &[coalesced]);
	assert_eq!(result, assert_overlay_replay(&absent, &two)?);
	Ok(())
}

#[test]
fn explicit_body_address_witness_promotes_and_remaps_station_parent() -> Result<()> {
	let f = fixture();
	let mut fallback = f["inputs"][0].clone();
	fallback["bodies"][1]
		.as_object_mut()
		.unwrap()
		.remove("bodyId");
	let fallback = spansh_record(&fallback, World::Live, None)?;
	let promoted = spansh_record(&f["inputs"][1], World::Live, None)?;
	let forward = reconcile_details(&fallback.details, &promoted.details)?;
	let reversed = reconcile_details(&promoted.details, &fallback.details)?;
	assert_eq!(semantic_hash(&forward)?, semantic_hash(&reversed)?);
	assert_eq!(
		forward.stations[0].parent_body.as_ref().unwrap().value,
		BodyIdentity::GameBodyId(SystemAddress::new(1))
	);
	let mut conflicting = f["inputs"][1].clone();
	conflicting["bodies"][0]["bodyId"] = json!(2);
	let conflicting = spansh_record(&conflicting, World::Live, None)?;
	assert!(reconcile_details(&forward, &conflicting.details).is_err());
	Ok(())
}

#[test]
fn late_alias_coalesces_both_retained_records_in_every_order_and_replay() -> Result<()> {
	let f = regressions();
	let inputs: Vec<_> = f["alias_records"]
		.as_array()
		.unwrap()
		.iter()
		.map(|v| spansh_record(v, World::Live, None))
		.collect::<Result<_>>()?;
	let mut expected_hash = None;
	for order in PERMUTATIONS {
		let mut details = inputs[order[0]].details.clone();
		for i in &order[1..] {
			details = reconcile_details(&details, &inputs[*i].details)?;
		}
		assert_late_alias(&details, &f["alias_expected"])?;
		let hash = semantic_hash(&details)?;
		if let Some(expected) = &expected_hash {
			assert_eq!(&hash, expected, "order {order:?}");
		} else {
			expected_hash = Some(hash.clone());
		}
		for i in order {
			details = reconcile_details(&details, &inputs[i].details)?;
		}
		assert_eq!(semantic_hash(&details)?, hash, "replay {order:?}");
	}
	Ok(())
}

#[test]
fn generated_material_evidence_cannot_replace_unknown_source_fields() -> Result<()> {
	let f = regressions();
	let mut raw = fixture()["inputs"][0].clone();
	raw["bodies"][1]["materialSourceNames"] = f["collision_source_value"].clone();
	let input = spansh_record(&raw, World::Live, None)?;
	let body = &input.details.bodies[1];
	assert_eq!(
		body.extensions["spansh"]["materialSourceNames"].reported_value()?,
		f["collision_source_value"]
	);
	assert_eq!(
		body.extensions["edda.spansh-v1"]["materialSourceNames"].reported_value()?,
		f["generated_material_names"]
	);
	Ok(())
}

#[test]
fn commerce_clock_overrides_are_extracted_without_hiding_unknown_content() -> Result<()> {
	let f = regressions();
	let mut raw = fixture()["inputs"][0].clone();
	let station = &mut raw["bodies"][1]["stations"][0];
	station["timestamps"] = f["clock_overrides"].clone();
	station["shipyard"] = json!({"updateTime":"2026-10-18 00:00:00","ships":[]});
	station["outfitting"] = json!({"updateTime":"2026-10-18 00:00:00","modules":[]});
	let input = spansh_record(&raw, World::Live, None)?;
	let mut clocks = BTreeMap::new();
	for observation in &input.commerce {
		let (kind, time, support) = match observation {
			CommerceObservation::Commodity(v) => {
				("market", &v.snapshot.observed_at, &v.snapshot.support)
			}
			CommerceObservation::Auxiliary(v) => (
				match v.kind {
					AuxiliaryMarketKind::Shipyard => "shipyard",
					AuxiliaryMarketKind::Outfitting => "outfitting",
				},
				&v.snapshot.observed_at,
				&v.snapshot.support,
			),
			CommerceObservation::Context(_) => continue,
		};
		assert_eq!(json!(time), f["clock_expected"][kind]);
		assert!(
			support
				.iter()
				.all(|s| json!(s.original_timestamp) == f["clock_overrides"][kind])
		);
		clocks.insert(kind, time.clone());
	}
	assert_eq!(clocks.len(), 3);
	assert_eq!(
		input.details.stations[0].extensions["spansh"]["timestamps"].reported_value()?,
		json!({"name":f["clock_overrides"]["name"]})
	);
	for field in ["market", "shipyard", "outfitting"] {
		let mut invalid = raw.clone();
		invalid["bodies"][1]["stations"][0]["timestamps"][field] = json!("invalid-time");
		assert!(spansh_record(&invalid, World::Live, None).is_err());
	}
	let mut unknown = raw.clone();
	unknown["bodies"][1]["stations"][0]["timestamps"]["future"] = json!({"stock":1});
	assert!(spansh_record(&unknown, World::Live, None).is_err());
	let mut orphan = raw;
	orphan["bodies"][1]["stations"][0]["market"] = Value::Null;
	assert!(
		spansh_record(&orphan, World::Live, None).is_err(),
		"orphan commerce clock must defer rather than disappear"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL E2E slice; 256 MiB/120 seconds; no live services"]
async fn adapter_index_pack_unpack_existing_query() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120), Box::pin(proof())).await??;
	Ok(())
}

#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut writer = database.connect().await?;
	let mut reader = database.connect().await?;
	migrate_tiered(&mut writer).await?;
	let f = fixture();
	let inputs = inputs(&f)?;
	let k = inputs[0].directory.key;
	let mut extracted = 0;
	for input in &inputs {
		let report = ingest_details(&mut writer, input).await?;
		assert!(report.details_retained);
		extracted += report
			.pending_commerce
			.iter()
			.filter(|c| matches!(c, CommerceObservation::Commodity(_)))
			.count();
	}
	assert_eq!(extracted, 1);
	let canonical = read(&mut reader, k).await?.unwrap();
	let expected = reconcile_details(&inputs[0].details, &inputs[1].details)?;
	assert_eq!(
		semantic_hash(canonical.details.as_ref().unwrap())?,
		semantic_hash(&expected)?
	);
	assert_eq!(canonical.index_coverage.status, CoverageStatus::Unknown);
	assert_eq!(canonical.detail_coverage.status, CoverageStatus::Unknown);
	let entity_systems: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.entity WHERE kind='system'")
			.fetch_one(&mut writer)
			.await?;
	assert_eq!(
		entity_systems, 0,
		"dump-wide index must not widen EDDN's old name-resolution projection"
	);
	let mut outside = f["inputs"][0].clone();
	outside["id64"] = json!(43);
	outside["coords"] = json!({"x":0,"y":0,"z":25900});
	let outside = spansh_record(&outside, World::Live, None)?;
	assert!(
		!ingest_details(&mut writer, &outside)
			.await?
			.details_retained
	);
	assert!(
		read(&mut reader, outside.directory.key)
			.await?
			.unwrap()
			.details
			.is_none()
	);
	let legacy = spansh_record(&f["inputs"][0], World::Legacy, None)?;
	ingest_details(&mut writer, &legacy).await?;
	assert_eq!(
		read(&mut reader, legacy.directory.key)
			.await?
			.unwrap()
			.details
			.unwrap()
			.key
			.world,
		World::Legacy
	);
	let overlay = &f["legacy_overlay"];
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES($1,$2,$3,$4,$5)",
	)
	.bind(overlay["world"].as_str().unwrap())
	.bind(overlay["kind"].as_str().unwrap())
	.bind(overlay["key"].as_str().unwrap())
	.bind(&overlay["data"])
	.bind(&overlay["provenance"])
	.execute(&mut writer)
	.await?;
	sqlx::query("SELECT set_config('edda.galaxy_layout','tiered-v1',false)")
		.execute(&mut reader)
		.await?;
	let packed = crate::read_system(&mut reader, k.address.get())
		.await?
		.unwrap();
	let body = crate::read_body(&mut reader, k.address.get(), 1)
		.await?
		.unwrap();
	assert_eq!(
		body["surfaceTemperature"].as_f64(),
		f["expected"]["query_temperature_k"].as_f64()
	);
	assert_eq!(
		body["materials"]["polonium"],
		f["expected"]["material_polonium_percent"]
	);
	let observed = read(&mut reader, k)
		.await?
		.unwrap()
		.details
		.unwrap()
		.bodies
		.into_iter()
		.find(|b| b.identity == BodyIdentity::GameBodyId(SystemAddress::new(1)))
		.unwrap()
		.temperature_k
		.unwrap();
	assert_eq!(
		json!(observed.observed_at),
		f["expected"]["query_temperature_time"]
	);
	assert!(
		crate::tiered::find_commodity(
			&mut reader,
			&CommodityQuery {
				commodity: "gold".into(),
				center_ly: [0.; 3],
				radius_ly: 100.,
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
			}
		)
		.await
		.is_err(),
		"an unfinished tiered market path must not fall back to old stock"
	);
	let cell = Cell::root_for(inputs[0].directory.position_ly)?;
	set_packed(&mut writer, World::Live, cell, false).await?;
	assert_eq!(
		packed,
		crate::read_system(&mut reader, k.address.get())
			.await?
			.unwrap()
	);
	assert_eq!(
		body,
		crate::read_body(&mut reader, k.address.get(), 1)
			.await?
			.unwrap()
	);
	let rows:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.body_detail),(SELECT count(*) FROM edda_galaxy_v1.station_detail)").fetch_one(&mut writer).await?;
	assert_eq!(rows, (2, 1));
	set_packed(&mut writer, World::Live, cell, true).await?;
	assert_eq!(
		packed,
		crate::read_system(&mut reader, k.address.get())
			.await?
			.unwrap()
	);
	let payload: Value =
		sqlx::query_scalar("SELECT payload FROM edda_galaxy_v1.chunk WHERE world='live'")
			.fetch_one(&mut writer)
			.await?;
	assert!(!serde_json::to_string(&payload)?.contains("commodities"));
	// Fail after header/body replacement has begun, rather than before validation.
	sqlx::raw_sql("CREATE FUNCTION public.fixture_replacement_fault() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'owned fixture replacement fault'; END $$; CREATE TRIGGER fixture_replacement_fault BEFORE INSERT ON edda_galaxy_v1.station_detail FOR EACH ROW EXECUTE FUNCTION public.fixture_replacement_fault()")
		.execute(&mut writer).await?;
	assert!(
		set_packed(&mut writer, World::Live, cell, false)
			.await
			.is_err()
	);
	assert_eq!(
		packed,
		crate::read_system(&mut reader, k.address.get())
			.await?
			.unwrap()
	);
	sqlx::raw_sql("DROP TRIGGER fixture_replacement_fault ON edda_galaxy_v1.station_detail; DROP FUNCTION public.fixture_replacement_fault()")
		.execute(&mut writer).await?;
	// Cancellation while an INSERT is in flight must also preserve prior state.
	let mut locker = database.connect().await?;
	sqlx::raw_sql("SELECT pg_advisory_lock(6731899999)")
		.execute(&mut locker)
		.await?;
	sqlx::raw_sql("CREATE FUNCTION public.fixture_replacement_wait() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(6731899999); RETURN NEW; END $$; CREATE TRIGGER fixture_replacement_wait BEFORE INSERT ON edda_galaxy_v1.station_detail FOR EACH ROW EXECUTE FUNCTION public.fixture_replacement_wait()")
		.execute(&mut writer).await?;
	let mut cancelled = database.connect().await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut cancelled)
		.await?;
	let mut task = Box::pin(set_packed(&mut cancelled, World::Live, cell, false));
	let waiting = tokio::select! {
		result = &mut task => anyhow::bail!("replacement unexpectedly completed before cancellation: {result:?}"),
		waiting = async {
			for _ in 0..100 {
				let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event='advisory')").bind(pid).fetch_one(&mut writer).await?;
				if waiting { return Ok::<_,anyhow::Error>(true); }
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
			Ok(false)
		} => waiting?,
	};
	assert!(waiting, "cancel fixture did not reach replacement INSERT");
	// Another writer is excluded while the first holds the canonical root lock.
	let available: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
		.bind(cell.root_lock(World::Live)?)
		.fetch_one(&mut writer)
		.await?;
	assert!(!available);
	drop(task);
	drop(cancelled);
	sqlx::raw_sql("SELECT pg_advisory_unlock(6731899999)")
		.execute(&mut locker)
		.await?;
	let mut available = false;
	for _ in 0..100 {
		available = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
			.bind(cell.root_lock(World::Live)?)
			.fetch_one(&mut writer)
			.await?;
		if available {
			break;
		}
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	assert!(available, "cancelled writer did not release its root lock");
	assert_eq!(
		packed,
		crate::read_system(&mut reader, k.address.get())
			.await?
			.unwrap()
	);
	sqlx::raw_sql("DROP TRIGGER fixture_replacement_wait ON edda_galaxy_v1.station_detail; DROP FUNCTION public.fixture_replacement_wait()")
		.execute(&mut writer).await?;
	locker.close().await?;
	// Lossless arbitrary-precision/source-number spelling through actual JSONB.
	let mut scientific = f["inputs"][0].clone();
	scientific["id64"] = json!(42);
	// Reverse numeric/text ordering to check representation-independent members.
	scientific["bodies"][0]["bodyId"] = json!(10);
	scientific["bodies"][1]["bodyId"] = json!(2);
	scientific["bodies"][1]["materialSourceNames"] =
		regressions()["collision_source_value"].clone();
	scientific["coords"]["x"] = serde_json::from_str("0.12345678901234567890123456789")?;
	scientific["bodies"][0]["futureNumbers"] = serde_json::from_str(
		"{\"positive\":1e5,\"tiny\":1e-30,\"precise\":1.2345678901234567890123456789}",
	)?;
	let scientific = spansh_record(&scientific, World::Live, None)?;
	ingest_details(&mut writer, &scientific).await?;
	let directory_evidence = storage::directory(&mut reader, scientific.directory.key)
		.await?
		.unwrap()
		.1;
	assert_eq!(
		directory_evidence.source_coordinates,
		scientific.directory_evidence.source_coordinates
	);
	let before = read(&mut reader, scientific.directory.key).await?.unwrap();
	assert_eq!(
		semantic_hash(before.details.as_ref().unwrap())?,
		semantic_hash(&scientific.details)?,
		"input-to-first-read preservation, including exponent/precision and collision values"
	);
	set_packed(&mut writer, World::Live, cell, false).await?;
	let after = read(&mut reader, scientific.directory.key).await?.unwrap();
	assert_eq!(
		semantic_hash(before.details.as_ref().unwrap())?,
		semantic_hash(after.details.as_ref().unwrap())?
	);
	// Persist A+B before the bridging witness C, in every order. The unpacked
	// foreign key must reference the coalesced game-body identity afterwards.
	let regression = regressions();
	for (round, order) in PERMUTATIONS.into_iter().enumerate() {
		let mut aliases = Vec::new();
		for raw in regression["alias_records"].as_array().unwrap() {
			let mut raw = raw.clone();
			raw["id64"] = json!(100 + round as u64);
			aliases.push(spansh_record(&raw, World::Live, None)?);
		}
		for index in order {
			ingest_details(&mut writer, &aliases[index]).await?;
		}
		let key = aliases[0].directory.key;
		let packed = read(&mut reader, key).await?.unwrap();
		assert_late_alias(
			packed.details.as_ref().unwrap(),
			&regression["alias_expected"],
		)?;
		set_packed(&mut writer, World::Live, cell, false).await?;
		let unpacked = read(&mut reader, key).await?.unwrap();
		assert_eq!(
			semantic_hash(packed.details.as_ref().unwrap())?,
			semantic_hash(unpacked.details.as_ref().unwrap())?
		);
		assert_late_alias(
			unpacked.details.as_ref().unwrap(),
			&regression["alias_expected"],
		)?;
	}
	// A read paused after membership lookup sees the old cell and position even
	// when another connection commits a cross-root move and removes that cell.
	let mut moved = f["inputs"][1].clone();
	moved["coords"]["x"] = json!(2048);
	moved["date"] = json!("2026-11-03 00:00:00");
	let moved = spansh_record(&moved, World::Live, None)?;
	let old = read::read_boundary(&mut reader, k, async {
		ingest_details(&mut writer, &moved).await?;
		Ok(())
	})
	.await?
	.unwrap();
	assert_eq!(old.position_ly.unwrap().value.x, 0.);
	assert_eq!(
		read(&mut reader, k)
			.await?
			.unwrap()
			.position_ly
			.unwrap()
			.value
			.x,
		2048.
	);
	// Reject an outer transaction, including a literal BEGIN SQLx cannot track.
	sqlx::raw_sql("BEGIN").execute(&mut reader).await?;
	assert!(
		crate::read_system(&mut reader, k.address.get())
			.await
			.is_err()
	);
	sqlx::raw_sql("ROLLBACK").execute(&mut reader).await?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"adapter_index_pack_unpack_existing_read","overlay_preserved":true,"exact_extensions":true,"source_to_first_read_equal":true,"generated_name_collision_preserved":true,"late_alias_permutations":6,"member_order_normalized":true,"snapshot_move":true,"replacement_failure_preserved":true,"inflight_cancellation_preserved":true,"concurrent_writer_excluded":true,"pending_commodity_snapshots":extracted,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	reader.close().await?;
	writer.close().await?;
	pg.stop().await?;
	Ok(())
}

#[test]
fn live_body_temperature_survives_dump_replay() -> Result<()> {
	let f = fixture();
	let dump = spansh_record(&f["inputs"][0], World::Live, None)?.details;
	let row = &f["legacy_overlay"];
	let data = &row["data"];
	let id = SystemAddress::new(1);
	let provenance = crate::expand_provenance(&row["provenance"], data)?;
	let body = read::project_body_overlay(dump.key, id, data, &provenance)?;
	let live = SystemDetails {
		key: dump.key,
		metadata: SystemMetadata {
			primary_star_class: None,
			primary_star_class_ambiguous: false,
			population: None,
			allegiance: None,
			government: None,
			extensions: Extensions::new(),
		},
		bodies: vec![body],
		stations: vec![],
	};
	let expected = reconcile_details(&dump, &live)?;
	assert_eq!(expected, reconcile_details(&live, &dump)?);
	for repeated in [&dump, &live] {
		assert_eq!(expected, reconcile_details(&expected, repeated)?);
	}
	let planet = |details: &SystemDetails| {
		details
			.bodies
			.iter()
			.position(|b| b.identity == BodyIdentity::GameBodyId(id))
			.unwrap()
	};
	let original = &dump.bodies[planet(&dump)];
	let winner = &expected.bodies[planet(&expected)];
	let temperature = winner.temperature_k.as_ref().unwrap();
	assert_eq!(temperature.value.get(), 170.);
	assert_eq!(
		temperature.observed_at.as_deref(),
		Some("2026-11-02T00:00:00.000000000Z")
	);
	assert_eq!(temperature.support.len(), 1);
	let support = temperature.support.first().unwrap();
	assert_eq!(support.source, "synthetic-eddn");
	assert_eq!(support.source_schema, "legacy-entity-v36");
	assert_eq!(support.transformation, "edda-legacy-overlay-v1");
	assert!(support.artifact_sha256.is_none());
	assert_eq!(support.source_path, "/surfaceTemperature");
	assert_eq!(support.record_sha256, "a".repeat(64));
	assert_eq!(
		support.record_digest_scope,
		RecordDigestScope::LegacyObservation
	);
	assert_eq!(support.original_timestamp, temperature.observed_at);
	let old = original.temperature_k.as_ref().unwrap();
	assert_eq!(old.value.get(), 150.5);
	assert_eq!(
		old.observed_at.as_deref(),
		Some("2026-10-17T00:00:00.000000000Z")
	);
	assert_eq!(old.support.first().unwrap().source, "spansh");
	let public = body_projection(winner)?;
	assert_eq!(public["surfaceTemperature"].as_f64(), Some(170.));
	assert_eq!(public["isLandable"], false);
	assert!(!original.landable.as_ref().unwrap().value);
	assert_eq!(winner.landable, original.landable);
	assert_eq!(expected.bodies.len(), dump.bodies.len());
	assert_eq!(expected.bodies[0], dump.bodies[0]);
	let mut other = live.clone();
	other.key.world = World::Legacy;
	assert!(reconcile_details(&dump, &other).is_err());
	assert!(
		read::project_body_overlay(other.key, SystemAddress::new(0), data, &provenance).is_err()
	);
	other.key.address = SystemAddress::new(42);
	assert!(read::project_body_overlay(other.key, id, data, &provenance).is_err());
	let envelope = PackedDetails {
		contract: VERSION.into(),
		systems: vec![expected.into_parts().1],
	};
	assert_eq!(codec::decode_packed(codec::packed(&envelope)?)?, envelope);
	Ok(())
}

fn assert_live_overlay_witness<T>(fact: &Fact<T>, path: &str) {
	let time = Some("2026-11-02T00:00:00.000000000Z");
	assert_eq!(fact.observed_at.as_deref(), time);
	assert_eq!(fact.support.len(), 1);
	let witness = fact.support.first().unwrap();
	assert_eq!(witness.source, "synthetic-eddn");
	assert_eq!(witness.source_path, path);
	assert_eq!(witness.record_sha256, "a".repeat(64));
	assert_eq!(
		witness.record_digest_scope,
		RecordDigestScope::LegacyObservation
	);
	assert_eq!(witness.original_timestamp.as_deref(), time);
}

fn assert_overlay_replay(dump: &SystemDetails, live: &SystemDetails) -> Result<SystemDetails> {
	let merged = reconcile_details(dump, live)?;
	assert_eq!(merged, reconcile_details(live, dump)?);
	assert_eq!(merged, reconcile_details(&merged, dump)?);
	assert_eq!(merged, reconcile_details(&merged, live)?);
	Ok(merged)
}

#[test]
fn live_system_metadata_survives_dump_replay() -> Result<()> {
	let f = fixture();
	let mut raw = f["inputs"][0].clone();
	raw["government"] = json!("Democracy");
	raw["allegiance"] = json!("Independent");
	let dump = spansh_record(&raw, World::Live, None)?.details;
	let data = json!({
		"world": "live",
		"systemAddress": dump.key.address.get(),
		"id64": dump.key.address,
		"name": "Synthetic Renamed System",
		"coords": [0, 0, 0],
		"population": 120,
		"allegiance": "Alliance",
		"futureSystemField": {"live": true}
	});
	let provenance = crate::expand_provenance(&f["legacy_overlay"]["provenance"], &data)?;
	let live = SystemDetails {
		key: dump.key,
		metadata: read::project_system_metadata_overlay(dump.key, &data, &provenance)?,
		bodies: vec![],
		stations: vec![],
	};
	let expected = assert_overlay_replay(&dump, &live)?;
	let mut metadata = dump.metadata.clone();
	merge::merge_metadata(&mut metadata, &live.metadata)?;
	assert_eq!(metadata, expected.metadata);
	assert_eq!(dump.metadata.population.as_ref().unwrap().value, 0);
	let population = metadata.population.as_ref().unwrap();
	assert_eq!(population.value, 120);
	assert_live_overlay_witness(population, "/population");
	let allegiance = metadata.allegiance.as_ref().unwrap();
	assert_eq!(allegiance.value, "Alliance");
	assert_live_overlay_witness(allegiance, "/allegiance");
	assert_eq!(metadata.government, dump.metadata.government);
	let government = metadata.government.as_ref().unwrap();
	assert_eq!(government.value, "Democracy");
	assert_eq!(
		government.observed_at.as_deref(),
		Some("2026-10-18T20:55:18.000000000Z")
	);
	assert_eq!(government.support.first().unwrap().source, "spansh");
	let legacy = &metadata.extensions["legacy-overlay"];
	assert!(!legacy.contains_key("name") && !legacy.contains_key("coords"));
	let extension = &legacy["futureSystemField"];
	assert_eq!(extension.reported_value()?, json!({"live": true}));
	assert_live_overlay_witness(&extension.observations[0], "/futureSystemField");
	assert_eq!(
		metadata.extensions["spansh"]["futureSystemField"].reported_value()?,
		json!({"retained": true})
	);

	for (field, mismatched) in [
		("systemAddress", json!("42")),
		("id64", json!(42)),
		("world", json!("legacy")),
	] {
		let mut invalid = data.clone();
		invalid[field] = mismatched;
		let error =
			read::project_system_metadata_overlay(dump.key, &invalid, &provenance).unwrap_err();
		assert_eq!(
			error.to_string(),
			format!("overlay {field} identity mismatch")
		);
	}
	let mut other = live.clone();
	other.key.address = SystemAddress::new(42);
	assert!(reconcile_details(&dump, &other).is_err());
	other.key = SystemKey {
		world: World::Legacy,
		..dump.key
	};
	assert!(reconcile_details(&dump, &other).is_err());
	Ok(())
}

#[test]
fn live_station_fields_survive_dump_replay() -> Result<()> {
	let f = fixture();
	let dump = spansh_record(&f["inputs"][0], World::Live, None)?.details;
	let original = &dump.stations[0];
	let id = original.market_id;
	let data = json!({
		"world": "live",
		"marketId": id,
		"id": id.get(),
		"position": {"system": "Synthetic Contract Alpha", "systemAddress": dump.key.address},
		"name": "Synthetic Renamed Port",
		"type": null,
		"carrierDockingAccess": "all",
		"services": ["Refuel"]
	});
	let provenance = crate::expand_provenance(&f["legacy_overlay"]["provenance"], &data)?;
	let station = read::project_station_overlay(dump.key, id, &data, &provenance)?.unwrap();
	let mut live = dump.clone();
	live.stations = vec![station.clone()];
	live.bodies.clear();
	live.metadata = read::project_system_metadata_overlay(dump.key, &json!({}), &provenance)?;
	let expected = assert_overlay_replay(&dump, &live)?;
	let mut merged = original.clone();
	assert!(read::apply_station_overlay(
		dump.key,
		&mut merged,
		&data,
		&provenance
	)?);
	assert_eq!(expected.stations, [merged.clone()]);
	assert_eq!(original.name.as_ref().unwrap().value, "Synthetic Port");
	let name = merged.name.as_ref().unwrap();
	assert_eq!(name.value, "Synthetic Renamed Port");
	assert_live_overlay_witness(name, "/name");
	let docking = merged.carrier_docking_access.as_ref().unwrap();
	assert_eq!(docking.value, "all");
	assert_live_overlay_witness(docking, "/carrierDockingAccess");
	assert_eq!(merged.station_type, original.station_type);
	let retained_type = merged.station_type.as_ref().unwrap();
	assert_eq!(retained_type.value, "Coriolis Starport");
	assert_eq!(
		retained_type.observed_at.as_deref(),
		Some("2026-10-20T00:00:00.000000000Z")
	);
	assert_eq!(retained_type.support.first().unwrap().source, "spansh");
	assert_eq!(merged.services, original.services);
	assert_eq!(merged.parent_body, original.parent_body);
	let position = &merged.extensions["legacy-overlay"]["position"];
	assert_eq!(position.reported_value()?, data["position"]);
	assert_live_overlay_witness(&position.observations[0], "/position");
	assert!(!merged.extensions["legacy-overlay"].contains_key("marketId"));
	assert!(merged.identity_support.iter().any(|witness| {
		witness.source_path == "/marketId" && witness.record_sha256 == "a".repeat(64)
	}));

	for (field, mismatched) in [
		("marketId", json!(42)),
		("id", json!("42")),
		("world", json!("legacy")),
	] {
		let mut invalid = data.clone();
		invalid[field] = mismatched;
		let error = read::project_station_overlay(dump.key, id, &invalid, &provenance).unwrap_err();
		assert_eq!(
			error.to_string(),
			format!("overlay {field} identity mismatch")
		);
	}
	let mut other = station;
	other.market_id = SystemAddress::new(42);
	assert!(merge::merge_station(&mut merged, &other).is_err());
	assert_eq!(expected.stations, [merged]);
	Ok(())
}

#[test]
fn moved_carrier_overlay_leaves_former_system_station_intact() -> Result<()> {
	let f = fixture();
	let mut raw = f["inputs"][0].clone();
	raw["bodies"][1]["stations"][0]["type"] = json!("Fleet Carrier");
	let dump = spansh_record(&raw, World::Live, None)?.details;
	let original = &dump.stations[0];
	let mut retained = original.clone();
	let row = json!({
		"world": "live",
		"marketId": original.market_id,
		"id": original.market_id.get(),
		"name": "Synthetic Moved Carrier",
		"type": "FleetCarrier",
		"services": ["Refuel"]
	});
	let mut nested = row.clone();
	nested["position"] = json!({"systemAddress": "42", "system": "Synthetic Destination"});
	let mut top_level = row;
	top_level["systemAddress"] = json!(42);
	for moved in [nested, top_level] {
		let provenance = crate::expand_provenance(&f["legacy_overlay"]["provenance"], &moved)?;
		assert!(!read::apply_station_overlay(
			dump.key,
			&mut retained,
			&moved,
			&provenance
		)?);
		assert_eq!(&retained, original);

		for (field, mismatched) in [
			("world", json!("legacy")),
			("marketId", json!("99")),
			("id", json!(99)),
		] {
			let mut invalid = moved.clone();
			invalid[field] = mismatched;
			let error = read::apply_station_overlay(dump.key, &mut retained, &invalid, &provenance)
				.unwrap_err();
			assert_eq!(
				error.to_string(),
				format!("overlay {field} identity mismatch")
			);
			assert_eq!(&retained, original);
		}
	}
	Ok(())
}
