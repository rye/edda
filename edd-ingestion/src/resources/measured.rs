//! A measurement that a receipt can leave out or report as unknown.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// SQL leaves the key out when no policy exists, and writes `null` when a policy
/// exists but nothing has been measured. Printed receipts keep that difference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Measured<T> {
	#[default]
	Absent,
	Unknown,
	Known(T),
}
impl<T> Measured<T> {
	pub fn known(&self) -> Option<&T> {
		match self {
			Self::Known(value) => Some(value),
			Self::Absent | Self::Unknown => None,
		}
	}
	pub(super) fn is_absent(&self) -> bool {
		matches!(self, Self::Absent)
	}
}
impl<T: Serialize> Serialize for Measured<T> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		self.known().serialize(serializer)
	}
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Measured<T> {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		Ok(Option::deserialize(deserializer)?.map_or(Self::Unknown, Self::Known))
	}
}
