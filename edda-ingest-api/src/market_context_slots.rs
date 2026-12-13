//! Test-only slot-storage component, not context allocation admission.
//! The existing `ContextIndex` still uses its reviewed Vec backing store.
use super::storage_contract::{AppendFailure, Extent, SlotStore, sealed};
use super::{MAX_ENTRIES, Slot};
use std::{
	marker::PhantomData,
	mem::{align_of, size_of},
	ptr::NonNull,
	rc::Rc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
	Geometry,
	Capacity,
	MappingUnavailable,
}
type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Geometry {
	capacity: usize,
	mapping_bytes: usize,
}
impl Geometry {
	fn checked(capacity: usize, page_bytes: usize, mapping_limit: usize) -> Result<Self> {
		if !(1..=MAX_ENTRIES).contains(&capacity)
			|| !page_bytes.is_power_of_two()
			|| !page_bytes.is_multiple_of(align_of::<Slot>())
		{
			return Err(Failure::Geometry);
		}
		let payload = capacity
			.checked_mul(size_of::<Slot>())
			.ok_or(Failure::Geometry)?;
		let mapping_bytes = payload
			.checked_add(page_bytes - 1)
			.map(|n| n / page_bytes)
			.and_then(|n| n.checked_mul(page_bytes))
			.ok_or(Failure::Geometry)?;
		if mapping_bytes == 0 || mapping_bytes > isize::MAX as usize {
			return Err(Failure::Geometry);
		}
		if mapping_bytes > mapping_limit {
			return Err(Failure::Capacity);
		}
		Ok(Self {
			capacity,
			mapping_bytes,
		})
	}
}

/// One private anonymous mapping, no allocator fallback or growth. Only Slot is
/// accepted: it is Copy and has no nested ownership. No generic allocation API,
/// raw-pointer export, serialized handle, reset or reservation-refund operation.
pub(crate) struct MappedSlots {
	base: NonNull<Slot>,
	geometry: Geometry,
	initialized: usize,
	// Fixed metadata only; constructing PhantomData allocates no Rc. Keep this
	// storage on its owner thread, independently of raw-pointer auto traits.
	_owner_thread: PhantomData<Rc<()>>,
}
impl MappedSlots {
	pub(crate) fn new(capacity: usize, mapping_limit: usize) -> Result<Self> {
		// SAFETY: sysconf takes this constant selector and no borrowed pointers.
		let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
		let page = usize::try_from(page).map_err(|_| Failure::Geometry)?;
		let geometry = Geometry::checked(capacity, page, mapping_limit)?;
		// SAFETY: positive page-rounded length <= isize::MAX, no fixed address,
		// anonymous private read/write mapping, no file/offset/execute capability.
		let raw = unsafe {
			libc::mmap(
				std::ptr::null_mut(),
				geometry.mapping_bytes,
				libc::PROT_READ | libc::PROT_WRITE,
				libc::MAP_PRIVATE | libc::MAP_ANON,
				-1,
				0,
			)
		};
		if raw == libc::MAP_FAILED {
			return Err(Failure::MappingUnavailable);
		}
		let Some(base) = NonNull::new(raw.cast::<Slot>())
			.filter(|p| (p.as_ptr() as usize).is_multiple_of(align_of::<Slot>()))
		else {
			// SAFETY: mmap succeeded; use its original returned address and length.
			// A null/misaligned result is never turned into a Rust slice.
			unsafe { libc::munmap(raw, geometry.mapping_bytes) };
			return Err(Failure::MappingUnavailable);
		};
		Ok(Self {
			base,
			geometry,
			initialized: 0,
			_owner_thread: PhantomData,
		})
	}
	fn append(&mut self, slots: &[Slot]) -> Result<()> {
		let end = self
			.initialized
			.checked_add(slots.len())
			.ok_or(Failure::Capacity)?;
		if end > self.geometry.capacity {
			return Err(Failure::Capacity);
		}
		for (offset, slot) in slots.iter().enumerate() {
			// SAFETY: capacity was admitted before any write, each destination is
			// aligned/in this one mapping, and &mut self excludes borrowed slices.
			// Typed write initializes a Slot; zero bytes are NOT assumed valid for
			// its bool/Option fields. Slot is Copy and owns no heap/destructors.
			unsafe {
				self.base
					.as_ptr()
					.add(self.initialized + offset)
					.write(*slot);
			};
		}
		// No await or fallible operation occurs between first write and publish.
		self.initialized = end;
		Ok(())
	}
	fn as_slice(&self) -> &[Slot] {
		// SAFETY: only the typed-write initialized prefix is exposed; its size is
		// bounded by the single retained mapping and <= isize::MAX. A successful
		// constructor checked nonnull/alignment even when initialized == 0.
		// The lifetime is tied to &self, forbidding mutation/drop while borrowed.
		unsafe { std::slice::from_raw_parts(self.base.as_ptr(), self.initialized) }
	}
	fn mapping_bytes(&self) -> usize {
		// Always the whole rounded mapping, including unused capacity/padding.
		self.geometry.mapping_bytes
	}
}
impl Drop for MappedSlots {
	fn drop(&mut self) {
		// SAFETY: this non-clonable owner retains exactly the original successful
		// mapping, with no public unmap/remap API or escaping borrowed references.
		// No receipt/ledger refund is performed, including if munmap fails.
		unsafe { libc::munmap(self.base.as_ptr().cast(), self.geometry.mapping_bytes) };
	}
}

#[cfg(test)]
#[path = "market_context_slots_tests.rs"]
mod tests;

impl sealed::Sealed for MappedSlots {}
impl SlotStore for MappedSlots {
	fn initialized(&self) -> &[Slot] {
		self.as_slice()
	}
	fn capacity(&self) -> usize {
		self.geometry.capacity
	}
	fn append(&mut self, slots: &[Slot]) -> std::result::Result<(), AppendFailure> {
		// The reviewed inherent method admits the entire slice before typed writes.
		MappedSlots::append(self, slots).map_err(|_| AppendFailure::Capacity)
	}
	fn extent(&self) -> Extent {
		Extent::MappedSpan {
			bytes: self.mapping_bytes(),
		}
	}
}
