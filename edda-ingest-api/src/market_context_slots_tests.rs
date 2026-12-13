use super::super::{Pattern, Segment, slot};
use super::*;
use edda_galaxy_contract::SystemAddress;
use edda_journal_protocol::JournalRecord;

fn value(sequence: u64) -> Slot {
	Slot {
		sequence,
		event_id: [sequence.to_le_bytes()[0]; 32],
		segment_start: Some(1),
		pattern: Pattern {
			market: Some(u64::MAX),
			clock: None,
		},
		uncertain: sequence.is_multiple_of(2),
	}
}
fn equal(a: &Slot, b: &Slot) -> bool {
	a.sequence == b.sequence
		&& a.event_id == b.event_id
		&& a.segment_start == b.segment_start
		&& a.pattern.market == b.pattern.market
		&& a.pattern.clock == b.pattern.clock
		&& a.uncertain == b.uncertain
}
#[test]
fn geometry_bounds_include_full_rounding_before_mapping() {
	let page = 4096;
	for count in [1, 2, 31, MAX_ENTRIES] {
		let geometry = Geometry::checked(count, page, 16 * 1024 * 1024).unwrap();
		assert_eq!(geometry.capacity, count);
		assert!(geometry.mapping_bytes >= count * size_of::<Slot>());
		assert!(geometry.mapping_bytes - count * size_of::<Slot>() < page);
		assert!(geometry.mapping_bytes.is_multiple_of(page));
		assert_eq!(
			Geometry::checked(count, page, geometry.mapping_bytes),
			Ok(geometry)
		);
		assert_eq!(
			Geometry::checked(count, page, geometry.mapping_bytes - 1),
			Err(Failure::Capacity)
		);
	}
	for count in [0, MAX_ENTRIES + 1, usize::MAX] {
		assert_eq!(
			Geometry::checked(count, page, usize::MAX),
			Err(Failure::Geometry)
		);
	}
	for page in [0, 3, 1, usize::MAX, 1usize << (usize::BITS - 1)] {
		assert_eq!(
			Geometry::checked(2, page, usize::MAX),
			Err(Failure::Geometry)
		);
	}
	assert!(matches!(
		MappedSlots::new(0, 1024 * 1024),
		Err(Failure::Geometry)
	));
	assert!(matches!(MappedSlots::new(1, 0), Err(Failure::Capacity)));
}
#[test]
fn mapping_publishes_initialized_prefix_without_growth_or_partial_append() {
	let mut store = MappedSlots::new(3, 1024 * 1024).unwrap();
	let bytes = store.mapping_bytes();
	let base = store.base;
	assert!(bytes >= 3 * size_of::<Slot>());
	assert!(bytes <= 1024 * 1024);
	assert!(store.as_slice().is_empty());
	assert_eq!(store.append(&[]), Ok(()));
	assert_eq!(store.append(&[value(1), value(2)]), Ok(()));
	assert_eq!(store.as_slice().len(), 2);
	assert!(equal(&store.as_slice()[0], &value(1)));
	assert_eq!(store.append(&[value(3), value(4)]), Err(Failure::Capacity));
	assert_eq!(store.as_slice().len(), 2);
	assert!(equal(&store.as_slice()[0], &value(1)) && equal(&store.as_slice()[1], &value(2)));
	assert_eq!(store.append(&[value(3)]), Ok(()));
	assert_eq!(store.mapping_bytes(), bytes);
	assert_eq!(store.base, base);
	assert!(
		store
			.as_slice()
			.iter()
			.zip([value(1), value(2), value(3)])
			.all(|(a, b)| equal(a, &b))
	);
	assert_eq!(store.append(&[value(4)]), Err(Failure::Capacity));
	// A replacement is a separate full mapping. Old borrowed values remain
	// valid while both owners exist, with no discount for old unused capacity.
	let mut replacement = MappedSlots::new(3, 1024 * 1024).unwrap();
	replacement.append(store.as_slice()).unwrap();
	assert_ne!(replacement.base, store.base);
	assert!(
		replacement
			.as_slice()
			.iter()
			.zip(store.as_slice())
			.all(|(a, b)| equal(a, b))
	);
	assert_eq!(
		replacement.mapping_bytes() + store.mapping_bytes(),
		bytes * 2
	);
}
#[test]
fn mapped_slots_preserve_existing_key_and_uncertainty_semantics() {
	use super::super::keys::LookupKey;
	let lines = [
		r#"{"event":"Market","MarketID":18446744073709551615,"timestamp":"2026-11-01T20:13:24+01:00"}"#,
		r#"{"event":"Market","MarketID":18446744073709551615,"timestamp":"invalid"}"#,
		r#"{"event":"Market","MarketID":"00","timestamp":"2026-11-01T19:13:24Z"}"#,
		r"{malformed}",
		r#"{"event":"Music","timestamp":"2026-11-01T19:13:24Z"}"#,
	];
	let keys = [
		LookupKey::new(SystemAddress::new(u64::MAX), "2026-11-01T19:13:24Z").unwrap(),
		LookupKey::new(SystemAddress::new(0), "2026-11-01T19:13:24Z").unwrap(),
		LookupKey::new(SystemAddress::new(u64::MAX), "2026-11-02T19:13:24Z").unwrap(),
	];
	let matrix = [
		[true, false, false],
		[true, false, true],
		[true, true, false],
		[true, true, true],
	];
	let mut store = MappedSlots::new(4, 1024 * 1024).unwrap();
	let mut segment = Segment::default();
	let mut offset = 0;
	for (n, line) in lines.iter().enumerate() {
		let raw_line = format!("{line}\n");
		let mut record = JournalRecord {
			sequence: n as u64 + 1,
			event_id: String::new(),
			file_id: "generated-slot-component".into(),
			byte_offset: offset,
			raw_line,
		};
		offset += record.raw_line.len() as u64;
		record.event_id = record.expected_event_id();
		if let Some(slot) = slot(&record, segment.advance(&record).unwrap()).unwrap() {
			store.append(&[slot]).unwrap();
		}
	}
	assert_eq!(store.as_slice().len(), 4);
	for (n, stored) in store.as_slice().iter().enumerate() {
		let actual = keys
			.each_ref()
			.map(|k| stored.pattern.matches(Pattern::exact(k).unwrap()));
		assert_eq!(actual, matrix[n]);
		assert_eq!(stored.uncertain, n != 0);
	}
	// Borrowed iteration and prefix clipping use the same native slice operations
	// as ContextIndex. This component does not fabricate a checked authority page.
	let through = store.as_slice().partition_point(|s| s.sequence <= 2);
	assert_eq!(through, 2);
	assert_eq!(
		store.as_slice()[..through]
			.iter()
			.map(|s| s.sequence)
			.sum::<u64>(),
		3
	);
}
