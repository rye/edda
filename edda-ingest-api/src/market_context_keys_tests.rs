use super::*;
#[test]
fn lookup_matches_original_instant_without_world_or_system_filter() -> Result<()> {
	let a = LookupKey::new(SystemAddress::new(u64::MAX), "2026-11-01T19:13:24Z")?;
	let b = LookupKey::new(SystemAddress::new(u64::MAX), "2026-11-01T20:13:24+01:00")?;
	assert_eq!(a, b);
	for (system, world) in [(1, "4.0.0.1901"), (2, "3.8.0.1")] {
		let raw = format!(
			"{{\"event\":\"Market\",\"MarketID\":18446744073709551615,\"timestamp\":\"2026-11-01T19:13:24Z\",\"SystemAddress\":{system},\"gameversion\":\"{world}\"}}\n"
		);
		assert_eq!(classify(&raw), Classification::Market(a.clone()));
	}
	assert_eq!(fingerprint()?.len(), 64);
	Ok(())
}
#[test]
fn uncertain_identity_or_clock_blocks_every_plausible_competitor() -> Result<()> {
	let a = LookupKey::new(SystemAddress::new(1), "2026-11-01T00:00:00Z")?;
	let b = LookupKey::new(SystemAddress::new(2), "2026-11-01T00:00:00Z")?;
	let c = LookupKey::new(SystemAddress::new(1), "2026-11-02T00:00:00Z")?;
	for (raw, want) in [
		(
			"{\"event\":\"Market\",\"MarketID\":1,\"timestamp\":\"invalid\"}\n",
			[true, false, true],
		),
		(
			"{\"event\":\"Market\",\"MarketID\":\"01\",\"timestamp\":\"2026-11-01T00:00:00Z\"}\n",
			[true, true, false],
		),
		(
			"{\"event\":null,\"MarketID\":1,\"timestamp\":\"2026-11-01T00:00:00Z\"}\n",
			[true, false, false],
		),
		("{malformed}\n", [true, true, true]),
	] {
		let Classification::Uncertain(u) = classify(raw) else {
			panic!("uncertainty lost");
		};
		assert_eq!([u.can_match(&a), u.can_match(&b), u.can_match(&c)], want);
	}
	Ok(())
}
#[test]
fn duplicate_fields_and_unframed_input_cannot_certify_absence() -> Result<()> {
	for raw in [
		"",
		"{}",
		"[]\n",
		"[\"Market\",\"2026-11-01T00:00:00Z\",1]\n",
		"{\"event\":\"Music\",\"event\":\"Market\"}\n",
		"{\"event\":null,\"event\":\"Market\",\"timestamp\":\"2026-11-01T00:00:00Z\",\"MarketID\":1}\n",
		"{\"event\":\"Market\",\"MarketID\":1,\"MarketID\":2}\n",
		"{}\n{}\n",
	] {
		assert_eq!(classify(raw), wildcard());
	}
	let mut raw = " ".repeat(edda_journal_protocol::MAX_RECORD_BYTES);
	raw.push('\n');
	assert_eq!(classify(&raw), wildcard());
	Ok(())
}
#[test]
fn unrelated_event_is_not_market_but_does_not_validate_segment_semantics() -> Result<()> {
	assert_eq!(
		classify("{\"event\":\"Music\",\"timestamp\":42,\"MarketID\":{\"not\":\"scalar\"}}\n"),
		Classification::NotMarket
	);
	assert_eq!(classify("{\"event\":\"FutureUnknownEvent\"}\n"), wildcard());
	// R30 still rejects unknown events or malformed clocks inside a proof segment.
	let Classification::Uncertain(u) =
		classify("{\"event\":\"Market\",\"MarketID\":[1],\"timestamp\":false}\n")
	else {
		panic!("complex identity became absent");
	};
	assert!(u.can_match(&LookupKey::new(
		SystemAddress::new(1),
		"2026-11-01T00:00:00Z"
	)?));
	Ok(())
}

#[test]
fn pinned_fingerprints_match_dda5901() -> anyhow::Result<()> {
	assert_eq!(
		super::fingerprint()?,
		"e371add5286e4bddb773f9ddf57f60ea8c422c8fcbd234ab80f0704197671ab4"
	);
	Ok(())
}
