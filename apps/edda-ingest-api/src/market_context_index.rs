//! Disposable bounded enumeration over the existing checked raw-authority pages.
//! Test-only: no scheduler, production reservation or normalization consumer.
use super::market_context_keys::{self as keys, Classification, LookupKey};
use edda_commander::{OnlineArchive, ProcessedReadFence, ProcessedReadPage};
use edda_galaxy_contract::{MARKET_BUDGET_BYTES, semantic_hash};
use edda_journal_protocol::JournalRecord;
use sha2::{Digest, Sha256};
use std::mem::size_of;
use storage_contract::{Extent, PreparedSlots, SlotStore};

const MAX_ENTRIES: usize = 16_384;
const MAX_SEGMENT_BYTES: usize = 16 * 1024 * 1024;
const VERSION: &str = "edda-companion-context-index-v1";
pub(super) fn fingerprint() -> anyhow::Result<String> {
	semantic_hash(&(
		VERSION,
		keys::fingerprint()?,
		edda_commander::PROCESSED_READ_CONTRACT,
		include_str!("market_context_index.rs"),
		include_str!("market_context_slots.rs"),
		include_str!("market_context_slot_store.rs"),
		include_str!("../../../crates/edda-commander/src/processed_read.rs"),
		include_str!("../../../crates/edda-commander/src/processed_read_work.rs"),
		include_str!("../../../crates/edda-commander/src/online.rs"),
		include_str!("../../../crates/edda-commander/src/archive.rs"),
		include_str!("../../../crates/edda-commander/src/repository.rs"),
		include_str!("../../../crates/edda-commander/src/profile.rs"),
		include_str!("../../../migrations/0023_commander_metadata.sql"),
		include_str!("../../../migrations/0024_commander_service_profile.sql"),
		include_str!("../../../migrations/0027_commander_receipt_authority.sql"),
	))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Incomplete {
	Capacity,
	AuthorityChanged,
	AuthorityUnavailable,
	PageOrder,
	MalformedPage,
	Building,
	WorkLimit,
	UncertainMatch,
	SegmentUnavailable,
}
type Result<T> = std::result::Result<T, Incomplete>;

// All retained slots are fixed-size: no per-entry String/Value/container heap.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Clock {
	bytes: [u8; 64],
	len: u8,
}
impl Clock {
	fn new(value: &str) -> Result<Self> {
		if value.len() > 64 {
			return Err(Incomplete::Capacity);
		}
		let mut bytes = [0; 64];
		bytes[..value.len()].copy_from_slice(value.as_bytes());
		Ok(Self {
			bytes,
			len: value.len() as u8,
		})
	}
}
#[derive(Clone, Copy)]
struct Pattern {
	market: Option<u64>,
	clock: Option<Clock>,
}
impl Pattern {
	fn matches(self, other: Self) -> bool {
		self.market.is_none_or(|m| other.market == Some(m))
			&& self.clock.is_none_or(|t| other.clock == Some(t))
	}
	fn exact(key: &LookupKey) -> Result<Self> {
		let (market, instant) = key.components();
		Ok(Self {
			market: Some(market.get()),
			clock: Some(Clock::new(instant)?),
		})
	}
}
#[derive(Clone, Copy)]
pub(crate) struct Slot {
	sequence: u64,
	event_id: [u8; 32],
	segment_start: Option<u64>,
	pattern: Pattern,
	uncertain: bool,
}
#[derive(Clone, Copy, Default)]
struct Segment {
	file_hash: [u8; 32],
	next_offset: u64,
	start: Option<u64>,
	records: usize,
	bytes: usize,
}
impl Segment {
	fn advance(&mut self, record: &JournalRecord) -> Result<Option<u64>> {
		self.advance_bounded(record, 16_384, MAX_SEGMENT_BYTES)
	}
	fn advance_bounded(
		&mut self,
		record: &JournalRecord,
		max_records: usize,
		max_bytes: usize,
	) -> Result<Option<u64>> {
		let file_hash = Sha256::digest(record.file_id.as_bytes()).into();
		if record.byte_offset == 0 {
			*self = Self {
				file_hash,
				start: Some(record.sequence),
				..Self::default()
			};
		} else if self.file_hash != file_hash || self.next_offset != record.byte_offset {
			self.start = None;
			self.records = 0;
			self.bytes = 0;
		}
		self.file_hash = file_hash;
		self.next_offset = record
			.byte_offset
			.checked_add(record.raw_line.len() as u64)
			.ok_or(Incomplete::MalformedPage)?;
		self.records = self.records.saturating_add(1);
		self.bytes = self.bytes.saturating_add(record.raw_line.len());
		if self.records > max_records || self.bytes > max_bytes {
			self.start = None;
		}
		Ok(self.start)
	}
}
fn event_id(record: &JournalRecord) -> Result<[u8; 32]> {
	let mut result = [0; 32];
	if record.event_id.len() != 64 {
		return Err(Incomplete::MalformedPage);
	}
	for (i, pair) in record
		.event_id
		.as_bytes()
		.as_chunks::<2>()
		.0
		.iter()
		.enumerate()
	{
		fn digit(b: u8) -> Result<u8> {
			match b {
				b'0'..=b'9' => Ok(b - b'0'),
				b'a'..=b'f' => Ok(b - b'a' + 10),
				_ => Err(Incomplete::MalformedPage),
			}
		}
		result[i] = digit(pair[0])? * 16 + digit(pair[1])?;
	}
	Ok(result)
}
fn slot(record: &JournalRecord, segment_start: Option<u64>) -> Result<Option<Slot>> {
	let (pattern, uncertain) = match keys::classify(&record.raw_line) {
		Classification::NotMarket => return Ok(None),
		Classification::Market(key) => (Pattern::exact(&key)?, false),
		Classification::Uncertain(pattern) => {
			let (market, clock) = pattern.components();
			(
				Pattern {
					market: market.map(|m| m.get()),
					clock: clock.map(Clock::new).transpose()?,
				},
				true,
			)
		}
	};
	Ok(Some(Slot {
		sequence: record.sequence,
		event_id: event_id(record)?,
		segment_start,
		pattern,
		uncertain,
	}))
}

pub(super) struct ContextIndex<'scope, S: SlotStore = Vec<Slot>> {
	scope: &'scope ProcessedReadFence,
	slots: S,
	through: u64,
	segment: Segment,
	invalid: Option<Incomplete>,
	max_entries: usize,
}
impl<'scope> ContextIndex<'scope> {
	/// The byte limit bounds requested retained slot/struct storage only. The
	/// production wrapper must also charge the borrowed scope, allocator overhead,
	/// raw pages, parsing buffers and replacements; it is not implemented here.
	pub(super) fn new(
		scope: &'scope ProcessedReadFence,
		max_entries: usize,
		logical_byte_limit: usize,
	) -> Result<Self> {
		let bytes = max_entries
			.checked_mul(size_of::<Slot>())
			.and_then(|n| n.checked_add(size_of::<Self>()))
			.ok_or(Incomplete::Capacity)?;
		if !(1..=MAX_ENTRIES).contains(&max_entries)
			|| logical_byte_limit as u64 > MARKET_BUDGET_BYTES
			|| bytes > logical_byte_limit
		{
			return Err(Incomplete::Capacity);
		}
		let mut slots = Vec::new();
		slots
			.try_reserve_exact(max_entries)
			.map_err(|_| Incomplete::Capacity)?;
		if slots.capacity() * size_of::<Slot>() + size_of::<Self>() > logical_byte_limit {
			return Err(Incomplete::Capacity);
		}
		Ok(Self {
			scope,
			slots,
			through: 0,
			segment: Segment::default(),
			invalid: None,
			max_entries,
		})
	}
}
#[cfg(unix)]
impl<'scope> ContextIndex<'scope, mapped_slots::MappedSlots> {
	fn new_mapped(
		scope: &'scope ProcessedReadFence,
		max_entries: usize,
		logical_byte_limit: usize,
		mapping_limit: usize,
	) -> Result<Self> {
		let bytes = max_entries
			.checked_mul(size_of::<Slot>())
			.and_then(|n| n.checked_add(size_of::<Self>()))
			.ok_or(Incomplete::Capacity)?;
		if !(1..=MAX_ENTRIES).contains(&max_entries)
			|| logical_byte_limit as u64 > MARKET_BUDGET_BYTES
			|| bytes > logical_byte_limit
		{
			return Err(Incomplete::Capacity);
		}
		let slots = mapped_slots::MappedSlots::new(max_entries, mapping_limit)
			.map_err(|_| Incomplete::Capacity)?;
		Ok(Self {
			scope,
			slots,
			through: 0,
			segment: Segment::default(),
			invalid: None,
			max_entries,
		})
	}
}
impl<S: SlotStore> ContextIndex<'_, S> {
	pub(super) fn logical_retained_bytes(&self) -> usize {
		size_of::<Self>() + self.slots.capacity() * size_of::<Slot>()
	}
	fn storage_extent(&self) -> Extent {
		self.slots.extent()
	}
	pub(super) fn through(&self) -> u64 {
		self.through
	}
	pub(super) fn apply(&mut self, page: &ProcessedReadPage) -> Result<()> {
		if let Some(reason) = self.invalid {
			return Err(reason);
		}
		if !self.scope.same_authority(page.fence()) {
			self.invalid = Some(Incomplete::AuthorityChanged);
			return Err(Incomplete::AuthorityChanged);
		}
		if page.after() != self.through {
			return Err(Incomplete::PageOrder);
		}
		// Stage and admit the whole checked page without changing retained state.
		// One sealed append then publishes cursor/segment without source re-parsing.
		let prepared = (|| {
			if page.records().len() > 256 {
				return Err(Incomplete::MalformedPage);
			}
			let mut cursor = self.through;
			let mut segment = self.segment;
			let mut stage = PreparedSlots::new();
			let mut bytes = 0usize;
			for stored in page.records() {
				let record = &stored.record;
				bytes = bytes
					.checked_add(record.raw_line.len())
					.ok_or(Incomplete::MalformedPage)?;
				if cursor.checked_add(1) != Some(record.sequence)
					|| record.sequence > page.fence().processed_through()
					|| bytes > 4 * 1024 * 1024
				{
					return Err(Incomplete::MalformedPage);
				}
				cursor = record.sequence;
				if let Some(value) = slot(record, segment.advance(record)?)? {
					stage.push(value).map_err(|_| Incomplete::Capacity)?;
				}
			}
			if self
				.slots
				.initialized()
				.len()
				.checked_add(stage.as_slice().len())
				.is_none_or(|n| n > self.max_entries)
			{
				return Err(Incomplete::Capacity);
			}
			Ok((cursor, segment, stage))
		})();
		let (cursor, final_segment, stage) = match prepared {
			Ok(value) => value,
			Err(e) => {
				self.invalid = Some(e);
				return Err(e);
			}
		};
		if self.slots.append(stage.as_slice()).is_err() {
			self.invalid = Some(Incomplete::Capacity);
			return Err(Incomplete::Capacity);
		}
		self.segment = final_segment;
		self.through = cursor;
		Ok(())
	}
	/// Live source validation is mandatory even for an old captured attempt.
	/// Callers cannot substitute a cached "current" fence for this check.
	pub(super) async fn select<'a>(
		&'a self,
		archive: &OnlineArchive,
		db: &mut sqlx::PgConnection,
		fence: &'a ProcessedReadFence,
		key: &LookupKey,
		max_examined: usize,
		max_matches: usize,
	) -> Result<Enumeration<'a>> {
		let current = archive
			.capture_processed_read_fence(db)
			.await
			.map_err(|_| Incomplete::AuthorityUnavailable)?;
		self.select_under_current(&current, fence, key, max_examined, max_matches)
	}
	fn select_under_current<'a>(
		&'a self,
		current: &ProcessedReadFence,
		fence: &'a ProcessedReadFence,
		key: &LookupKey,
		max_examined: usize,
		max_matches: usize,
	) -> Result<Enumeration<'a>> {
		if let Some(reason) = self.invalid {
			return Err(reason);
		}
		if !self.scope.same_authority(fence)
			|| !self.scope.same_authority(current)
			|| fence.processed_through() > current.processed_through()
		{
			return Err(Incomplete::AuthorityChanged);
		}
		if fence.processed_through() > self.through {
			return Err(Incomplete::Building);
		}
		let slots = self.slots.initialized();
		let end = slots.partition_point(|s| s.sequence <= fence.processed_through());
		if end > max_examined {
			return Err(Incomplete::WorkLimit);
		}
		let query = Pattern::exact(key)?;
		let mut matches = 0usize;
		for slot in &slots[..end] {
			if slot.pattern.matches(query) {
				if slot.uncertain {
					return Err(Incomplete::UncertainMatch);
				}
				if slot.segment_start.is_none() {
					return Err(Incomplete::SegmentUnavailable);
				}
				matches += 1;
				if matches > max_matches {
					return Err(Incomplete::WorkLimit);
				}
			}
		}
		Ok(Enumeration {
			fence,
			slots: &slots[..end],
			query,
		})
	}
}

/// Complete bounded key enumeration only; every candidate still needs a fresh
/// raw-segment read and R30 proof against the original immutable snapshot.
pub(super) struct Enumeration<'a> {
	fence: &'a ProcessedReadFence,
	slots: &'a [Slot],
	query: Pattern,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CandidateReference {
	pub sequence: u64,
	pub event_id: [u8; 32],
	pub segment_start: u64,
}
impl Enumeration<'_> {
	pub(super) fn fence(&self) -> &ProcessedReadFence {
		self.fence
	}
	pub(super) fn candidates(&self) -> impl Iterator<Item = CandidateReference> + '_ {
		self.slots
			.iter()
			.filter(|s| s.pattern.matches(self.query))
			.map(|s| CandidateReference {
				sequence: s.sequence,
				event_id: s.event_id,
				segment_start: s.segment_start.expect("selection admitted full segments"),
			})
	}
}

#[path = "market_context_index_tests.rs"]
mod tests;

#[cfg(unix)]
#[path = "market_context_slots.rs"]
pub(crate) mod mapped_slots;

#[path = "market_context_slot_store.rs"]
pub(crate) mod storage_contract;
