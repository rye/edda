//! Compiled storage adapter contract only. ContextIndex still owns its Vec.
use super::{MappedSlots, Slot};
use std::mem::{MaybeUninit, size_of};

const PAGE_SLOTS: usize = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppendFailure {
	Capacity,
}
/// Distinct units: heap value capacity is logical, mapped span is requested VM.
/// Neither branch claims whole-profile support, residency or refund authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extent {
	HeapValues { bytes: usize },
	MappedSpan { bytes: usize },
}
mod sealed {
	pub trait Sealed {}
}
/// Only the two audited private stores implement this contract. Once accepted,
/// append performs no further admission, allocation or source interpretation.
trait SlotStore: sealed::Sealed {
	fn initialized(&self) -> &[Slot];
	fn capacity(&self) -> usize;
	fn append(&mut self, slots: &[Slot]) -> Result<(), AppendFailure>;
	fn extent(&self) -> Extent;
}
impl sealed::Sealed for Vec<Slot> {}
impl SlotStore for Vec<Slot> {
	fn initialized(&self) -> &[Slot] {
		self.as_slice()
	}
	fn capacity(&self) -> usize {
		Vec::capacity(self)
	}
	fn append(&mut self, slots: &[Slot]) -> Result<(), AppendFailure> {
		let end = self
			.len()
			.checked_add(slots.len())
			.ok_or(AppendFailure::Capacity)?;
		if end > Vec::capacity(self) {
			return Err(AppendFailure::Capacity);
		}
		// The actual Vec capacity was checked before its first mutation. Slot is
		// Copy and each push fits, so none can grow or invoke a source converter.
		for slot in slots {
			self.push(*slot);
		}
		Ok(())
	}
	fn extent(&self) -> Extent {
		Extent::HeapValues {
			bytes: Vec::capacity(self) * size_of::<Slot>(),
		}
	}
}
impl sealed::Sealed for MappedSlots {}
impl SlotStore for MappedSlots {
	fn initialized(&self) -> &[Slot] {
		self.as_slice()
	}
	fn capacity(&self) -> usize {
		self.geometry.capacity
	}
	fn append(&mut self, slots: &[Slot]) -> Result<(), AppendFailure> {
		// The reviewed inherent method admits the entire slice before typed writes.
		MappedSlots::append(self, slots).map_err(|_| AppendFailure::Capacity)
	}
	fn extent(&self) -> Extent {
		Extent::MappedSpan {
			bytes: self.mapping_bytes(),
		}
	}
}

/// Fixed stack staging for one checked page. These values carry no raw-prefix
/// authority, cursor or fence. Full source validation must precede publication.
struct PreparedSlots {
	values: [MaybeUninit<Slot>; PAGE_SLOTS],
	initialized: usize,
}
impl PreparedSlots {
	fn new() -> Self {
		Self {
			values: [MaybeUninit::uninit(); PAGE_SLOTS],
			initialized: 0,
		}
	}
	fn push(&mut self, slot: Slot) -> Result<(), AppendFailure> {
		if self.initialized == PAGE_SLOTS {
			return Err(AppendFailure::Capacity);
		}
		self.values[self.initialized].write(slot);
		self.initialized += 1;
		Ok(())
	}
	fn as_slice(&self) -> &[Slot] {
		// SAFETY: MaybeUninit<Slot> has Slot's size/alignment; its one fixed array
		// holds exactly this initialized prefix, populated by typed writes. Slot
		// is Copy, so no element destructor is needed. The borrow prevents mutation
		// or drop while this slice lives, including the nonnull aligned empty case.
		unsafe { std::slice::from_raw_parts(self.values.as_ptr().cast(), self.initialized) }
	}
}

#[path = "market_context_slot_store_tests.rs"]
mod tests;
