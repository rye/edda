#[cfg(unix)]
use super::super::mapped_slots::MappedSlots;
use super::*;

fn value(n: u64) -> Slot {
	Slot {
		sequence: n,
		event_id: [n as u8; 32],
		segment_start: Some(1),
		pattern: super::super::Pattern {
			market: Some(u64::MAX),
			clock: None,
		},
		uncertain: n.is_multiple_of(2),
	}
}
fn summary(slots: &[Slot]) -> Vec<(u64, bool)> {
	slots.iter().map(|s| (s.sequence, s.uncertain)).collect()
}
fn exercise(store: &mut impl SlotStore) {
	let cap = store.capacity();
	assert!((3..=16).contains(&cap));
	assert!(store.initialized().is_empty());
	assert_eq!(store.append(&[]), Ok(()));
	store.append(&[value(1), value(2)]).unwrap();
	let before = summary(store.initialized());
	assert_eq!(
		store.append(&vec![value(3); cap]),
		Err(AppendFailure::Capacity)
	);
	assert_eq!(summary(store.initialized()), before);
	let remaining: Vec<_> = (3..=cap as u64).map(value).collect();
	store.append(&remaining).unwrap();
	assert_eq!(store.initialized().len(), cap);
	assert_eq!(store.append(&[value(99)]), Err(AppendFailure::Capacity));
	assert_eq!(store.initialized().len(), cap);
}
#[cfg(unix)]
#[test]
fn both_sealed_stores_share_atomic_append_without_conflating_extents() {
	let mut heap = Vec::new();
	heap.try_reserve_exact(4).unwrap();
	let capacity = Vec::capacity(&heap);
	let mut mapped = MappedSlots::new(capacity, 1024 * 1024).unwrap();
	let expected_heap = capacity * size_of::<Slot>();
	let Extent::MappedSpan {
		bytes: expected_mapped,
	} = SlotStore::extent(&mapped)
	else {
		panic!("mapping extent label");
	};
	exercise(&mut heap);
	exercise(&mut mapped);
	assert_eq!(summary(heap.initialized()), summary(mapped.initialized()));
	assert_eq!(
		heap.extent(),
		Extent::HeapValues {
			bytes: expected_heap
		}
	);
	assert_eq!(
		mapped.extent(),
		Extent::MappedSpan {
			bytes: expected_mapped
		}
	);
	assert!(expected_mapped >= expected_heap);
	fn assert_send_sync<T: Send + Sync>() {}
	// A future adapter must preserve this property of the existing default mode;
	// introducing a non-Send enum variant must not infect all legacy heap users.
	assert_send_sync::<super::super::ContextIndex<'static>>();
}
#[cfg(unix)]
#[test]
fn prepared_page_is_typed_bounded_and_can_be_refused_before_store_mutation() {
	let mut stage = PreparedSlots::new();
	assert!(stage.as_slice().is_empty());
	for n in 1..=PAGE_SLOTS as u64 {
		stage.push(value(n)).unwrap();
	}
	let before = summary(stage.as_slice());
	assert_eq!(stage.push(value(999)), Err(AppendFailure::Capacity));
	assert_eq!(summary(stage.as_slice()), before);
	let mut heap = Vec::new();
	heap.try_reserve_exact(3).unwrap();
	let mut mapped = MappedSlots::new(3, 1024 * 1024).unwrap();
	assert_eq!(
		SlotStore::append(&mut heap, stage.as_slice()),
		Err(AppendFailure::Capacity)
	);
	assert_eq!(
		SlotStore::append(&mut mapped, stage.as_slice()),
		Err(AppendFailure::Capacity)
	);
	assert!(heap.initialized().is_empty() && mapped.initialized().is_empty());
	let mut fitting = PreparedSlots::new();
	fitting.push(value(1)).unwrap();
	fitting.push(value(2)).unwrap();
	SlotStore::append(&mut heap, fitting.as_slice()).unwrap();
	SlotStore::append(&mut mapped, fitting.as_slice()).unwrap();
	assert_eq!(summary(heap.initialized()), summary(mapped.initialized()));
	assert!(size_of::<PreparedSlots>() < 1024 * 1024);
}

#[test]
fn heap_and_prepared_stage_do_not_require_the_mapping_module() {
	let mut heap = Vec::new();
	heap.try_reserve_exact(4).unwrap();
	exercise(&mut heap);
	let mut stage = PreparedSlots::new();
	stage.push(value(1)).unwrap();
	stage.push(value(2)).unwrap();
	let mut destination = Vec::new();
	destination.try_reserve_exact(4).unwrap();
	SlotStore::append(&mut destination, stage.as_slice()).unwrap();
	assert_eq!(
		summary(destination.initialized()),
		vec![(1, false), (2, true)]
	);
	assert!(matches!(destination.extent(), Extent::HeapValues { .. }));
	fn assert_send_sync<T: Send + Sync>() {}
	assert_send_sync::<super::super::ContextIndex<'static>>();
}
