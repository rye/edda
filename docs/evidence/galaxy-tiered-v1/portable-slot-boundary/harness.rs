//! Source-import boundary check, not a real Slot/layout/authority substitute.
//! Intentionally declares NO mapped_slots module or libc dependency.
#[derive(Clone, Copy)]
struct Slot([u8; 8]);
#[path = "../../../../apps/edda-ingest-api/src/market_context_slot_store.rs"]
mod storage_contract;
use storage_contract::{AppendFailure, Extent, PreparedSlots, SlotStore};
fn main() {
	let mut heap = Vec::new();
	heap.try_reserve_exact(3).unwrap();
	let mut stage = PreparedSlots::new();
	stage.push(Slot([1; 8])).unwrap();
	stage.push(Slot([2; 8])).unwrap();
	SlotStore::append(&mut heap, stage.as_slice()).unwrap();
	assert_eq!(heap.initialized()[0].0, [1; 8]);
	assert_eq!(heap.initialized()[1].0, [2; 8]);
	assert!(SlotStore::capacity(&heap) >= 3);
	assert_eq!(SlotStore::append(&mut heap, &[Slot([9;8]);4]), Err(AppendFailure::Capacity));
	assert_eq!(heap.initialized().len(), 2);
	assert_ne!(heap.extent(), Extent::MappedSpan { bytes: 4096 });
	assert!(matches!(heap.extent(), Extent::HeapValues { bytes } if bytes >= 24));
}
