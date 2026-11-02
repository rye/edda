//! Deterministic bottom-k by complete raw-record SHA, ordinal tie-break.
//! Fixed encoded slots make byte admission independent of traversal order.
use super::{SamplePolicy, encoded};
use crate::parser::RecordMetadata;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
pub struct Statistics {
	pub candidates: u64,
	pub excluded_size_or_zero_allowance: u64,
	pub excluded_size_original_record_bytes: u64,
	pub excluded_rank_or_count: u64,
	pub excluded_rank_original_record_bytes: u64,
	pub retained: usize,
	pub retained_original_record_bytes: u64,
	pub retained_encoded_row_bytes: usize,
	pub encoded_slot_bytes: usize,
}
pub struct Sampler {
	policy: SamplePolicy,
	max: usize,
	pub stats: Statistics,
	rows: BTreeMap<(String, u64), (Value, u64, usize)>,
}
impl Sampler {
	pub fn new(policy: SamplePolicy, max: usize, bytes: usize) -> Self {
		Self {
			policy,
			max,
			stats: Statistics {
				encoded_slot_bytes: if max == 0 {
					0
				} else {
					(bytes / max).saturating_sub(1)
				},
				..Statistics::default()
			},
			rows: BTreeMap::new(),
		}
	}
	pub fn offer(
		&mut self,
		meta: &RecordMetadata,
		minimum_bytes: usize,
		make: impl FnOnce() -> Value,
	) {
		self.stats.candidates += 1;
		if self.max == 0 || minimum_bytes > self.stats.encoded_slot_bytes {
			self.stats.excluded_size_or_zero_allowance += 1;
			self.stats.excluded_size_original_record_bytes += meta.original_object_bytes;
			return;
		}
		let value = make();
		let bytes = match encoded(&value, self.stats.encoded_slot_bytes) {
			Ok(bytes) => bytes.len(),
			Err(_) => {
				self.stats.excluded_size_or_zero_allowance += 1;
				self.stats.excluded_size_original_record_bytes += meta.original_object_bytes;
				return;
			}
		};
		let rank = match self.policy {
			SamplePolicy::FirstSelected => (String::new(), meta.ordinal),
			_ => (meta.original_object_sha256.clone(), meta.ordinal),
		};
		self.rows
			.insert(rank, (value, meta.original_object_bytes, bytes));
		self.stats.retained_original_record_bytes += meta.original_object_bytes;
		self.stats.retained_encoded_row_bytes += bytes;
		if self.rows.len() > self.max {
			let (_, (_, original_bytes, encoded_bytes)) =
				self.rows.pop_last().expect("nonempty samples");
			self.stats.retained_original_record_bytes -= original_bytes;
			self.stats.retained_encoded_row_bytes -= encoded_bytes;
			self.stats.excluded_rank_original_record_bytes += original_bytes;
			self.stats.excluded_rank_or_count += 1;
		}
		self.stats.retained = self.rows.len();
	}
	pub fn values(&self) -> Vec<&Value> {
		self.rows.values().map(|(value, _, _)| value).collect()
	}
}
