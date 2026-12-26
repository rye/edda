use serde::{Deserialize, Serialize};
use std::fmt;

/// Kind of engineering material. The journal, the saved state and the API all
/// use the same names. The order is that of the names, which fixes the order in
/// saved checkpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MaterialCategory {
	Encoded,
	Manufactured,
	Raw,
}

impl MaterialCategory {
	/// In the order of the journal's `Materials` event.
	pub const ALL: [Self; 3] = [Self::Raw, Self::Manufactured, Self::Encoded];

	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Raw => "Raw",
			Self::Manufactured => "Manufactured",
			Self::Encoded => "Encoded",
		}
	}

	/// Journal events differ in how they capitalize a category.
	pub(crate) fn parse(name: &str) -> Option<Self> {
		Self::ALL
			.into_iter()
			.find(|category| category.as_str().eq_ignore_ascii_case(name))
	}
}

impl fmt::Display for MaterialCategory {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.as_str())
	}
}
