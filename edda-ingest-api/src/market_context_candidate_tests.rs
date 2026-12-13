use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
fn fixture() -> Result<(
	CompanionSnapshot,
	MarketContextAttachmentV2,
	Vec<JournalRecord>,
)> {
	let f: Value = serde_json::from_str(include_str!(
		"../tests/fixtures/market-context-candidate.json"
	))?;
	Ok((
		serde_json::from_value(f["snapshot"].clone())?,
		serde_json::from_value(f["attachment"].clone())?,
		serde_json::from_value(f["records"].clone())?,
	))
}
// Mutated fixtures retain internally correct file offsets/digests, so the test
// reaches semantic admission instead of merely failing an unrelated wire hash.
fn replace(records: &mut [JournalRecord], index: usize, value: &Value) {
	records[index].raw_line = serde_json::to_string(&value).unwrap() + "\r\n";
	reseal(records);
}
fn reseal(records: &mut [JournalRecord]) {
	let mut offset = 0;
	for r in records {
		r.byte_offset = offset;
		r.event_id = r.expected_event_id();
		offset += r.raw_line.len() as u64;
	}
}
fn attach(attachment: &mut MarketContextAttachmentV2, records: &[JournalRecord]) {
	attachment.fileheader.event_id = records[0].event_id.clone();
	attachment.market_event.event_id = records.last().unwrap().event_id.clone();
}
fn check(records: &[JournalRecord], want: Deferral) -> Result<()> {
	let (snapshot, mut a, _) = fixture()?;
	attach(&mut a, records);
	assert_eq!(evaluate(&snapshot, &a, records)?, Verdict::Deferred(want));
	Ok(())
}
#[test]
fn world_accepts_numeric_live_minor_versions() {
	for version in ["4.1", "4.1.0.0", "4.5.0.0", "4.5.0.100"] {
		assert_eq!(
			world(Some(version), MIN_WORLD_MAPPING_TIME),
			Some(World::Live),
			"{version}"
		);
	}
	for version in [
		"5.0.0.0",
		"3.7.0.0",
		"4.5 Beta 1",
		"4.x.0.0",
		"4..0",
		"4",
		"4.5.0.0.0",
		&format!("4.{}", "5".repeat(63)),
	] {
		assert_eq!(
			world(Some(version), MIN_WORLD_MAPPING_TIME),
			None,
			"{version}"
		);
	}
}
#[test]
fn station_segment_accepts_matching_and_mixed_live_minor_versions() -> Result<()> {
	for load_version in ["4.5.0.0", "4.0.0.1475"] {
		let (snapshot, mut attachment, mut records) = fixture()?;
		for (index, version) in [(0, "4.5.0.0"), (1, load_version)] {
			let mut event: Value = serde_json::from_str(&records[index].raw_line)?;
			event["gameversion"] = json!(version);
			replace(&mut records, index, &event);
		}
		attach(&mut attachment, &records);
		let Verdict::Candidate(candidate) = evaluate(&snapshot, &attachment, &records)? else {
			panic!("Live candidate missing for LoadGame version {load_version}");
		};
		assert_eq!(candidate.key.world, World::Live);
	}
	Ok(())
}
#[test]
fn station_specific_segment_produces_only_a_private_semantic_candidate() -> Result<()> {
	let (snapshot, a, records) = fixture()?;
	let expected: Value = serde_json::from_str(include_str!(
		"../tests/fixtures/market-context-candidate.json"
	))?;
	let Verdict::Candidate(found) = evaluate(&snapshot, &a, &records)? else {
		panic!("candidate missing");
	};
	assert_eq!(json!(found.key.world), expected["expected"]["world"]);
	assert_eq!(json!(found.key.address), expected["expected"]["address"]);
	assert_eq!(found.snapshot_sha256, snapshot.sha256);
	assert!(snapshot.content.contains("\"Stock\":0"));
	// A later upload/capture clock never changes the original observation context.
	let mut delayed = snapshot.clone();
	delayed.captured_at_unix += 10 * 86400;
	assert_eq!(evaluate(&delayed, &a, &records)?, Verdict::Candidate(found));
	Ok(())
}
#[test]
fn station_segment_world_travel_unknown_and_clock_boundaries_defer() -> Result<()> {
	let (_, _, base) = fixture()?;
	for (index, event, want) in [
		(
			0,
			json!({"timestamp":"2026-11-01T19:00:00Z","event":"Fileheader","gameversion":"4.0 Beta 1"}),
			Deferral::UnknownWorld,
		),
		(
			0,
			json!({"timestamp":"2022-01-01T00:00:00Z","event":"Fileheader","gameversion":"4.0.0.100"}),
			Deferral::UnknownWorld,
		),
		(
			1,
			json!({"timestamp":"2026-11-01T19:00:01Z","event":"LoadGame","gameversion":"3.8.0.1"}),
			Deferral::UnknownWorld,
		),
		(
			2,
			json!({"timestamp":"2026-11-01T19:01:00Z","event":"Location","Docked":false,"MarketID":4_374_738_435_u64,"SystemAddress":903_847_364_995_u64}),
			Deferral::NoStationAnchor,
		),
		(
			3,
			json!({"timestamp":"2026-11-01T19:01:01Z","event":"Undocked"}),
			Deferral::NoStationAnchor,
		),
		(
			3,
			json!({"timestamp":"2026-11-01T19:01:01Z","event":"CarrierJump"}),
			Deferral::NoStationAnchor,
		),
		(
			3,
			json!({"timestamp":"2026-11-01T19:01:01Z","event":"StartJump"}),
			Deferral::NoStationAnchor,
		),
		(
			3,
			json!({"timestamp":"2026-11-01T19:01:01Z","event":"FutureUnclassifiedEvent"}),
			Deferral::UnknownEvent,
		),
		(
			3,
			json!({"timestamp":"2026-11-01T19:00:01Z","event":"Music"}),
			Deferral::InvalidClockOrder,
		),
	] {
		let mut records = base.clone();
		replace(&mut records, index, &event);
		check(&records, want)?;
	}
	Ok(())
}
#[test]
fn segment_requires_matching_station_address_and_exact_observation_instant() -> Result<()> {
	let (_, _, base) = fixture()?;
	for (event, want) in [
		(
			json!({"timestamp":"2026-11-01T19:13:24Z","event":"Market","MarketID":4_374_738_435_u64,"SystemAddress":12}),
			Deferral::ConflictingAddress,
		),
		(
			json!({"timestamp":"2026-11-01T19:13:25Z","event":"Market","MarketID":4_374_738_435_u64}),
			Deferral::InvalidClockOrder,
		),
	] {
		let mut records = base.clone();
		replace(&mut records, 4, &event);
		check(&records, want)?;
	}
	let mut records = base.clone();
	replace(
		&mut records,
		2,
		&json!({"timestamp":"2026-11-01T19:01:00Z","event":"Docked","MarketID":123,"SystemAddress":903_847_364_995_u64}),
	);
	check(&records, Deferral::NoStationAnchor)?;
	let (snapshot, mut a, _) = fixture()?;
	let mut records = base.clone();
	replace(
		&mut records,
		4,
		&json!({"timestamp":"2026-11-01T20:13:24+01:00","event":"Market","MarketID":4_374_738_435_u64}),
	);
	attach(&mut a, &records);
	assert!(matches!(
		evaluate(&snapshot, &a, &records)?,
		Verdict::Candidate(_)
	));
	Ok(())
}
#[test]
fn candidate_segment_refuses_gaps_replacements_tampering_and_duplicate_identity() -> Result<()> {
	let (snapshot, a, base) = fixture()?;
	let mut missing = base.clone();
	missing.remove(3);
	assert_eq!(
		evaluate(&snapshot, &a, &missing)?,
		Verdict::Deferred(Deferral::IncompleteSegment)
	);
	let mut replaced = base.clone();
	replaced[3].file_id = "other-generation".into();
	replaced[3].event_id = replaced[3].expected_event_id();
	assert_eq!(
		evaluate(&snapshot, &a, &replaced)?,
		Verdict::Deferred(Deferral::IncompleteSegment)
	);
	let mut changed = base.clone();
	changed[3].raw_line = changed[3].raw_line.replace("Synthetic only", "altered");
	assert!(evaluate(&snapshot, &a, &changed).is_err());
	let mut duplicate = base.clone();
	duplicate[3].raw_line =
		"{\"event\":\"Music\",\"event\":\"Market\",\"timestamp\":\"2026-11-01T19:01:01Z\"}\n"
			.into();
	reseal(&mut duplicate);
	check(&duplicate, Deferral::MalformedEvent)?;
	let mut unsupported = a.clone();
	unsupported.mapping_revision = 2;
	assert_eq!(
		evaluate(&snapshot, &unsupported, &base)?,
		Verdict::Deferred(Deferral::UnsupportedMapping)
	);
	Ok(())
}

#[test]
fn candidate_limits_and_docked_location_support_unsigned_world_scoped_identity() -> Result<()> {
	let (snapshot, mut a, mut records) = fixture()?;
	let bytes = records.iter().map(|r| r.raw_line.len()).sum::<usize>();
	assert_eq!(
		evaluate_limited(&snapshot, &a, &records, 4, bytes)?,
		Verdict::Deferred(Deferral::LimitReached)
	);
	assert_eq!(
		evaluate_limited(&snapshot, &a, &records, 5, bytes - 1)?,
		Verdict::Deferred(Deferral::LimitReached)
	);
	assert!(matches!(
		evaluate_limited(&snapshot, &a, &records, 5, bytes)?,
		Verdict::Candidate(_)
	));
	for i in [0, 1] {
		let mut event: Value = serde_json::from_str(&records[i].raw_line)?;
		event["gameversion"] = json!("3.8.0.1");
		replace(&mut records, i, &event);
	}
	replace(
		&mut records,
		2,
		&json!({"timestamp":"2026-11-01T19:01:00Z","event":"Location","Docked":true,"MarketID":4_374_738_435_u64,"SystemAddress":u64::MAX}),
	);
	attach(&mut a, &records);
	let Verdict::Candidate(candidate) = evaluate(&snapshot, &a, &records)? else {
		panic!("Legacy Location candidate missing");
	};
	assert_eq!(candidate.key.world, World::Legacy);
	assert_eq!(candidate.key.address, SystemAddress::new(u64::MAX));
	// No station label or current commander coordinates were used.
	Ok(())
}

#[test]
fn candidate_clock_identity_and_byte_continuity_errors_never_create_context() -> Result<()> {
	let (mut snapshot, mut a, base) = fixture()?;
	for (index, event, want) in [
		(
			2,
			json!({"timestamp":"2026-11-01T19:01:00Z","event":"Docked","MarketID":"04374738435","SystemAddress":903_847_364_995_u64}),
			Deferral::MalformedEvent,
		),
		(
			3,
			json!({"timestamp":"missing-clock","event":"Music"}),
			Deferral::InvalidClockOrder,
		),
		(3, json!({"event":"Music"}), Deferral::MalformedEvent),
	] {
		let mut records = base.clone();
		replace(&mut records, index, &event);
		check(&records, want)?;
	}
	let mut gap = base.clone();
	gap[3].byte_offset += 1;
	gap[3].event_id = gap[3].expected_event_id();
	assert_eq!(
		evaluate(&snapshot, &a, &gap)?,
		Verdict::Deferred(Deferral::IncompleteSegment)
	);
	let mut huge = base.clone();
	huge[3].raw_line = " ".repeat(edda_journal_protocol::MAX_RECORD_BYTES + 1);
	assert_eq!(
		evaluate(&snapshot, &a, &huge)?,
		Verdict::Deferred(Deferral::LimitReached)
	);
	// Both supported source-address spellings must agree with the station witness.
	let mut raw: Value = serde_json::from_str(&snapshot.content)?;
	raw["systemAddress"] = json!(12);
	snapshot.content = serde_json::to_string(&raw)?;
	snapshot.sha256 = format!("{:x}", Sha256::digest(&snapshot.content));
	a.snapshot_sha256 = snapshot.sha256.clone();
	assert_eq!(
		evaluate(&snapshot, &a, &base)?,
		Verdict::Deferred(Deferral::ConflictingAddress)
	);
	Ok(())
}
