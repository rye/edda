use super::*;
fn fixture() -> Result<Retained> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/legacy-canonical.json"
	))?;
	Ok(Retained {
		reference: Reference {
			key: SystemKey {
				world: World::Live,
				address: SystemAddress::new(u64::MAX),
			},
			chunk: "ab".repeat(32),
			ordinal: 0,
		},
		system: fixture["system"].clone(),
		stamps: decode(&fixture["stamps"])?,
	})
}
fn ready(record: &Retained) -> Result<CanonicalInput> {
	Ok(prepared(record)?.input().clone())
}
fn prepared(record: &Retained) -> Result<Box<Ready>> {
	match adapt(record)? {
		Adaptation::Ready(input) => Ok(input),
		Adaptation::DeferredCommerce(_) => anyhow::bail!("fixture unexpectedly contains commerce"),
	}
}
#[test]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
fn typed_legacy_fields_aliases_extensions_and_unknown_relationship_times() -> Result<()> {
	let shared: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/legacy-canonical.json"
	))?;
	let expected = &shared["expected"];
	let record = fixture()?;
	let before = serde_json::to_vec(&(&record.system, &record.stamps))?;
	let input = ready(&record)?;
	input.validate()?;
	assert_eq!(input.directory.key, record.reference.key);
	assert_eq!(json!(input.directory.key.address), expected["address"]);
	assert_eq!(input.directory.position_ly.x, 200_000.);
	assert_eq!(
		input.directory_evidence.name.observed_at.as_deref(),
		Some("2026-11-01T00:00:00.000000000Z")
	);
	assert_eq!(input.details.metadata.population.as_ref().unwrap().value, 0);
	assert_eq!(
		input
			.details
			.metadata
			.population
			.as_ref()
			.unwrap()
			.observed_at
			.as_deref(),
		Some("2026-10-18T00:00:00.000000000Z")
	);
	assert_eq!(
		input.details.bodies.len(),
		usize::try_from(expected["body_count"].as_u64().unwrap()).expect("bounded fixture value")
	);
	let body = &input.details.bodies[0];
	assert_eq!(
		body.identity,
		BodyIdentity::GameBodyId(SystemAddress::new(1))
	);
	assert_eq!(body.body_address, Some(SystemAddress::new(777)));
	assert_eq!(
		body.name.as_ref().unwrap().value,
		expected["body_name"].as_str().unwrap()
	);
	assert_eq!(body.temperature_k.as_ref().unwrap().value.get(), 5778.);
	assert!(!body.landable.as_ref().unwrap().value);
	assert_eq!(
		body.materials_percent.as_ref().unwrap().value["iron"].get(),
		12.5
	);
	assert_eq!(
		body.extensions["edda.legacy-v1"]["materialSourceNames"].reported_value()?["iron"],
		"Iron"
	);
	assert_eq!(
		body.extensions[NAMESPACE]["materialSourceNames"].reported_value()?["original"],
		"keep"
	);
	assert_eq!(
		body.extensions[NAMESPACE]["futureScience"].reported_value()?["scale"].to_string(),
		"0.000007"
	);
	assert_eq!(
		body.extensions[NAMESPACE]["bodyId"].reported_value()?,
		json!(1)
	);
	let signals = &body.extensions[NAMESPACE]["signals"];
	assert_eq!(signals.observations.len(), 3);
	assert!(
		signals
			.observations
			.iter()
			.any(|f| f.value.get("count").is_some() && f.observed_at.is_none())
	);
	assert!(
		signals
			.observations
			.iter()
			.any(|f| f.value.get("genuses").is_some()
				&& f.observed_at.as_deref() == Some("2026-11-01T00:00:00.000000000Z"))
	);
	assert_eq!(
		input
			.details
			.metadata
			.primary_star_class
			.as_ref()
			.unwrap()
			.value,
		"G2 V"
	);
	assert_eq!(
		input.details.stations.len(),
		usize::try_from(expected["station_count"].as_u64().unwrap())
			.expect("bounded fixture value")
	);
	let station = &input.details.stations[0];
	assert_eq!(
		station.name.as_ref().unwrap().value,
		expected["station_name"].as_str().unwrap()
	);
	assert_eq!(
		station.services.as_ref().unwrap().value,
		Vec::<String>::new()
	);
	let parent = station.parent_body.as_ref().unwrap();
	assert_eq!(
		parent.value,
		BodyIdentity::GameBodyId(SystemAddress::new(1))
	);
	assert!(parent.observed_at.is_none());
	assert_eq!(
		serde_json::to_value(&parent.observed_at)?,
		expected["parent_observed_at"]
	);
	assert!(parent.support.iter().all(|s| s.original_timestamp.is_none()
		&& s.record_digest_scope == RecordDigestScope::LegacyObservation));
	assert_eq!(
		input.commerce,
		[] as [edda_galaxy_contract::CommerceObservation; 0]
	);
	assert_eq!(
		serde_json::to_vec(&(&record.system, &record.stamps))?,
		before
	);
	Ok(())
}
#[test]
fn legacy_mapper_refuses_normalization_collisions_and_unsupported_evidence() -> Result<()> {
	for case in 0..4 {
		let mut record = fixture()?;
		match case {
			0 => record.system["bodies"][0]["materials"]["iron"] = json!(1),
			1 => {
				record.stamps.remove("/name");
			}
			2 => {
				record.system["encodedFuture"] = json!("{\"market\":{\"commodities\":[]}}");
				record.stamps.insert(
					"/encodedFuture".into(),
					json!(["2026-10-18T00:00:00.000000000Z", "baseline"]),
				);
			}
			3 => record.reference.key.world = World::Legacy,
			_ => unreachable!(),
		}
		let before = serde_json::to_vec(&(&record.system, &record.stamps))?;
		assert!(adapt(&record).is_err(), "unsupported case {case} accepted");
		assert_eq!(
			serde_json::to_vec(&(&record.system, &record.stamps))?,
			before
		);
	}
	Ok(())
}
#[test]
fn recognized_legacy_commerce_defers_whole_record_without_conversion() -> Result<()> {
	for field in ["market", "shipyard", "outfitting"] {
		let mut record = fixture()?;
		record.system["stations"][0][field] =
			json!({"commodities":[],"updateTime":"2026-11-01T00:00:00Z"});
		let before = serde_json::to_vec(&(&record.system, &record.stamps))?;
		match adapt(&record)? {
			Adaptation::DeferredCommerce(reference) => assert_eq!(reference, record.reference),
			Adaptation::Ready(_) => anyhow::bail!("commerce was silently omitted"),
		}
		assert_eq!(
			serde_json::to_vec(&(&record.system, &record.stamps))?,
			before
		);
	}
	Ok(())
}
#[test]
fn retained_member_order_does_not_change_alias_values_or_membership_witnesses() -> Result<()> {
	let original = fixture()?;
	let a = ready(&original)?;
	let mut reordered = fixture()?;
	reordered.system["bodies"].as_array_mut().unwrap().reverse();
	let b = ready(&reordered)?;
	assert_eq!(a.details.bodies[0].identity, b.details.bodies[0].identity);
	assert_eq!(a.details.bodies[0].name, b.details.bodies[0].name);
	assert_eq!(
		a.details.stations[0].parent_body.as_ref().unwrap().value,
		b.details.stations[0].parent_body.as_ref().unwrap().value
	);
	let witnesses = |input: &CanonicalInput| {
		input.details.stations[0]
			.parent_body
			.as_ref()
			.unwrap()
			.support
			.iter()
			.map(|s| s.record_sha256.clone())
			.collect::<BTreeSet<_>>()
	};
	assert_eq!(witnesses(&a), witnesses(&b));
	Ok(())
}

use crate::test_footprint as footprint;
use chrono::{DateTime, SecondsFormat, TimeDelta};
use edda_test_support::IsolatedPostgres;
use std::time::Duration;

#[tokio::test]
#[ignore = "exact legacy adapter storage proof; <=8 synthetic records/2 MiB; owned PG <=256 MiB/180 seconds"]
async fn retained_adapter_roundtrips_without_refreshing_fields_or_losing_newer_facts() -> Result<()>
{
	tokio::time::timeout(Duration::from_secs(180),async {
		let mut pg=IsolatedPostgres::start().await?;
		let monitor=footprint::Monitor::start(pg.root().into(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=proof(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
		println!("{}",json!({"proof":"legacy_adapter_storage","cluster":monitor.summary()}));
		drop(monitor);pg.stop().await?;result
	}).await??;
	Ok(())
}
async fn raw_details(db: &mut PgConnection, key: SystemKey) -> Result<SystemDetails> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut *tx)
		.await?;
	let details = super::super::storage::details(&mut tx, key)
		.await?
		.context("stored details absent")?;
	tx.commit().await?;
	Ok(details)
}
// A fixture composition, not an operational converter or durable skip protocol.
// Deliberately never writes conversion_progress: version binding is not frozen.
async fn copy_fixture(
	db: &mut PgConnection,
	charges: &markets::VerifiedCharges,
	fail: bool,
) -> Result<CanonicalInput> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
		.bind(3_671_360_037i64)
		.fetch_one(&mut *db)
		.await?;
	ensure!(acquired, "record write lock unavailable");
	let result = async {
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
			.execute(&mut *tx)
			.await?;
		let address = SystemAddress::new(u64::MAX);
		let retained = retained::read(&mut tx, address)
			.await?
			.context("legacy source absent")?;
		let prepared = prepared(&retained)?;
		let input = prepared.input().clone();
		let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
			.fetch_one(&mut *tx)
			.await?;
		markets::ingest_tx(&mut tx, &[], &now, charges, None).await?;
		let report = super::super::storage::ingest_retained_details_tx(&mut tx, &prepared).await?;
		ensure!(
			report.details_retained && report.pending_commerce.is_empty(),
			"retained copy was not admitted"
		);
		let current: (String, i32) = sqlx::query_as(
			"SELECT chunk,ordinal FROM edda_galaxy.system_record_location WHERE address=$1",
		)
		.bind(address.to_string())
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			current
				== (
					retained.reference.chunk,
					i32::from(retained.reference.ordinal)
				),
			"retained reference changed"
		);
		if fail {
			anyhow::bail!("controlled rollback after canonical writes");
		}
		tx.commit().await?;
		Ok(input)
	}
	.await;
	let released: bool = sqlx::query_scalar("SELECT pg_advisory_unlock($1)")
		.bind(3_671_360_037i64)
		.fetch_one(db)
		.await?;
	ensure!(released, "fixture old exclusion lost");
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof(pg: &IsolatedPostgres) -> Result<()> {
	let database = pg.create_database().await?;
	let mut owner = database.connect().await?;
	migrate_tiered(&mut owner).await?;
	let record = fixture()?;
	encoded_bytes(&record.system, 2 * 1024 * 1024)?;
	crate::ingest_spansh_chunk(
		&mut owner,
		std::slice::from_ref(&record.system),
		"old-baseline",
	)
	.await?;
	let update = json!({"id64":u64::MAX,"name":"Newest retained","date":"2026-11-01T00:00:00Z","coords":{"x":200_000,"y":0,"z":0},"bodies":[{"bodyId":1,"id64":777,"name":"Main late","spectralClass":"K1 V","updateTime":"2026-11-01T00:00:00Z"}],"stations":[{"id":55,"name":"Newest port","updateTime":"2026-11-01T00:00:00Z"}]});
	crate::ingest_spansh_chunk(&mut owner, &[update], "new-baseline").await?;
	let overlay = json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0.0"},"message":{"event":"Location","timestamp":"2026-11-02T00:00:00Z","SystemAddress":u64::MAX,"StarSystem":"Overlay winner","StarPos":[200_000,0,0]}});
	crate::ingest_eddn(&mut owner, &overlay, "newer-overlay").await?;
	let old_reference: (String, i32) =
		sqlx::query_as("SELECT chunk,ordinal FROM edda_galaxy.system_record_location")
			.fetch_one(&mut owner)
			.await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut owner)
		.await?;
	let charges = markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: (DateTime::parse_from_rfc3339(&now)? + TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024 + pg.allocated_footprint_bytes()?),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	let mut tx = owner.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut *tx)
		.await?;
	let retained = retained::read(&mut tx, SystemAddress::new(u64::MAX))
		.await?
		.unwrap();
	tx.commit().await?;
	let candidate = prepared(&retained)?;
	// Ordinary source admission still publishes only the index outside region18.
	let mut tx = owner.begin().await?;
	markets::ingest_tx(&mut tx, &[], &now, &charges, None).await?;
	let reports =
		ingest_source_batch_tx(&mut tx, &[SourceWrite::Details(candidate.input())]).await?;
	ensure!(
		!reports[0].detail_written,
		"regional source admission was widened"
	);
	ensure!(
		super::super::storage::details(&mut tx, candidate.input().directory.key)
			.await?
			.is_none(),
		"regional source created outside details"
	);
	tx.rollback().await?;
	for case in 0..4 {
		if case != 0 {
			sqlx::query("SELECT pg_advisory_lock($1)")
				.bind(3_671_360_037i64)
				.execute(&mut owner)
				.await?;
		}
		let mut tx = owner.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
			.execute(&mut *tx)
			.await?;
		if case != 1 {
			markets::ingest_tx(&mut tx, &[], &now, &charges, None).await?;
		}
		if case == 3 {
			sqlx::query("SELECT pg_advisory_xact_lock($1)")
				.bind(DIRECTORY_ADVISORY_LOCK)
				.execute(&mut *tx)
				.await?;
		}
		let mut packet = (*candidate).clone();
		if case == 2 {
			packet.reference.chunk = "00".repeat(32);
		}
		ensure!(
			super::super::storage::ingest_retained_details_tx(&mut tx, &packet)
				.await
				.is_err(),
			"retained guard accepted case {case}"
		);
		tx.rollback().await?;
		if case != 0 {
			sqlx::query("SELECT pg_advisory_unlock($1)")
				.bind(3_671_360_037i64)
				.execute(&mut owner)
				.await?;
		}
	}
	let before_clock: String =
		sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
			.fetch_one(&mut owner)
			.await?;
	ensure!(
		copy_fixture(&mut owner, &charges, true).await.is_err(),
		"controlled copy did not roll back"
	);
	let count:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM edda_galaxy_v1.system_index)+(SELECT count(*) FROM edda_galaxy_v1.membership)").fetch_one(&mut owner).await?;
	ensure!(count == 0, "rolled-back canonical copy survived");
	let clock: String = sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
		.fetch_one(&mut owner)
		.await?;
	ensure!(
		clock == before_clock,
		"rolled-back copy changed market clock"
	);
	let copied = copy_fixture(&mut owner, &charges, false).await?;
	let key = copied.directory.key;
	ensure!(
		copied.directory.name == "Newest retained",
		"adapter borrowed overlay values"
	);
	ensure!(
		copied
			.details
			.metadata
			.population
			.as_ref()
			.unwrap()
			.observed_at
			.as_deref()
			== Some("2026-10-18T00:00:00.000000000Z"),
		"system date refreshed retained population"
	);
	let body = &copied.details.bodies[0];
	ensure!(
		body.temperature_k.as_ref().unwrap().observed_at.as_deref()
			== Some("2026-10-18T00:00:00.000000000Z")
			&& body.spectral_class.as_ref().unwrap().observed_at.as_deref()
				== Some("2026-11-01T00:00:00.000000000Z"),
		"body updateTime refreshed independent fields"
	);
	let expected = serde_json::to_vec(&copied.details)?;
	ensure!(
		serde_json::to_vec(&raw_details(&mut owner, key).await?)? == expected,
		"first canonical read lost adapted facts"
	);
	for packed in [false, true, false] {
		set_packed(
			&mut owner,
			key.world,
			Cell::root_for(copied.directory.position_ly)?,
			packed,
		)
		.await?;
		ensure!(
			serde_json::to_vec(&raw_details(&mut owner, key).await?)? == expected,
			"legacy canonical pack round trip changed facts"
		);
	}
	let read = super::super::read::read(&mut owner, key)
		.await?
		.context("typed retained details absent")?;
	ensure!(
		read.name.as_ref().unwrap().value == "Overlay winner" && read.details.is_some(),
		"newer overlay facts lost"
	);
	ensure!(
		read.index_coverage.status == CoverageStatus::Unknown
			&& !read.detail_coverage.includes_retained_legacy_islands,
		"fixture copy invented completed conversion coverage"
	);
	let fresh = json!({"id64":u64::MAX,"name":"Canonical newer","coords":{"x":200_000,"y":0,"z":0},"date":now,"population":99});
	let newer = spansh_record(&fresh, World::Live, None)?;
	ingest_details(&mut owner, &newer).await?;
	copy_fixture(&mut owner, &charges, false).await?;
	let latest = raw_details(&mut owner, key).await?;
	ensure!(
		latest.metadata.population.as_ref().unwrap().value == 99,
		"old conversion replaced a newer canonical fact"
	);
	let current: (String, i32) =
		sqlx::query_as("SELECT chunk,ordinal FROM edda_galaxy.system_record_location")
			.fetch_one(&mut owner)
			.await?;
	let progress: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.conversion_progress")
			.fetch_one(&mut owner)
			.await?;
	ensure!(
		current == old_reference && progress == 0,
		"fixture changed old authority or invented progress"
	);
	owner.close().await?;
	Ok(())
}
