//! Why a build can't go on now, for callers that have to tell the reasons apart.
use std::fmt;

#[derive(Debug)]
pub(crate) enum Stop {
	/// Another build is at work, here or with another scratch directory.
	OtherBuild(&'static str),
	/// What an earlier run left can't be continued. Only discarding it helps.
	Unusable(String),
}

impl Stop {
	pub(super) fn unusable(text: impl Into<String>) -> Self {
		Self::Unusable(text.into())
	}
}

impl fmt::Display for Stop {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::OtherBuild(text) => f.write_str(text),
			Self::Unusable(text) => f.write_str(text),
		}
	}
}

impl std::error::Error for Stop {}
