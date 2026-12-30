//! Read-time policy only. Source age never changes completeness, retained facts,
//! receipt clocks, cache-interest admission or event delivery.
use serde_json::{Value, json};
use std::num::NonZeroU32;

/// How long ago something happened, as far as its time says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Age {
	Known(u64),
	/// The time is later than the read.
	Future,
	OutOfRange,
	/// There is no usable time.
	Unknown,
}
impl Age {
	/// The age at `now` of what happened at `timestamp`, both in Unix time.
	pub(crate) fn at(now: u64, timestamp: Option<i128>) -> Self {
		match timestamp {
			Some(at) if at > i128::from(now) => Self::Future,
			Some(at) => u64::try_from(i128::from(now) - at).map_or(Self::OutOfRange, Self::Known),
			None => Self::Unknown,
		}
	}
	pub(crate) fn seconds(self) -> Option<u64> {
		match self {
			Self::Known(seconds) => Some(seconds),
			Self::Future | Self::OutOfRange | Self::Unknown => None,
		}
	}
	pub(crate) fn status(self) -> &'static str {
		match self {
			Self::Known(_) => "known",
			Self::Future => "future_timestamp",
			Self::OutOfRange => "out_of_range",
			Self::Unknown => "unknown",
		}
	}
}

/// The age from which a source counts as stale.
#[derive(Clone, Copy)]
pub(crate) struct SourceAgePolicy {
	max_age_seconds: NonZeroU32,
}
impl SourceAgePolicy {
	pub(crate) fn new(max_age_seconds: NonZeroU32) -> Self {
		Self { max_age_seconds }
	}
	/// The policy as the reads show it.
	pub(crate) fn descriptor(self) -> Value {
		json!({"version":1,"basis":"source_observation_age","max_age_seconds":self.max_age_seconds.get()})
	}
	/// `None` if the age of the source is not known.
	pub(crate) fn is_stale(self, source: Age) -> Option<bool> {
		source
			.seconds()
			.map(|age| age > u64::from(self.max_age_seconds.get()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_a_known_source_age_is_stale_or_fresh() {
		let policy = SourceAgePolicy::new(NonZeroU32::new(60).unwrap());
		for (source, expected) in [
			(Age::Known(59), Some(false)),
			(Age::Known(60), Some(false)),
			(Age::Known(61), Some(true)),
			(Age::Unknown, None),
			(Age::Future, None),
			(Age::OutOfRange, None),
		] {
			assert_eq!(policy.is_stale(source), expected, "{source:?}");
		}
	}
	#[test]
	fn future_and_out_of_range_times_are_unknown_age_instead_of_zero() {
		assert_eq!(Age::at(100, Some(101)), Age::Future);
		assert_eq!(Age::at(100, None), Age::Unknown);
		assert_eq!(Age::at(100, Some(80)), Age::Known(20));
		assert_eq!(Age::at(u64::MAX, Some(-1)), Age::OutOfRange);
	}
}
