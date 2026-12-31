//! A measured value that may be missing.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A value of the last measurement in a [`ResourceAdmission`](super::ResourceAdmission).
///
/// JSON keeps the difference between the two ways of missing: the key is left out for
/// [`Absent`](Self::Absent), and `null` for [`Unknown`](Self::Unknown).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Measured<T> {
	/// There is no such value, because no policy is set. It is also the default.
	#[default]
	Absent,
	/// A policy is set, but nothing was measured yet.
	Unknown,
	/// The value that was measured last. It can be old. See
	/// [`ResourceAdmission::reason`](super::ResourceAdmission::reason).
	Known(T),
}
impl<T> Measured<T> {
	/// The value, or `None` if it is missing for either reason.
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
