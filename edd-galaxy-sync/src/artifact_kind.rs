//! What a pinned source file holds.
use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// The kind of a pinned artifact. Manifests, the coverage chain and the database keep its
/// lowercase name, and an artifact's ID depends on that.
#[derive(
	Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ArtifactKind {
	/// Spansh's dump of the whole galaxy.
	Full,
	/// Spansh's dump of the systems that changed in one day.
	Day,
	/// The same for seven days.
	Week,
	/// The same for thirty days.
	Month,
	/// One day of messages from the public EDDN archive.
	Archive,
}

impl ArtifactKind {
	/// What Spansh offers, in the order in which reports and settings name it.
	pub(crate) const DUMPS: [Self; 4] = [Self::Full, Self::Day, Self::Week, Self::Month];

	pub(crate) const fn as_str(self) -> &'static str {
		match self {
			Self::Full => "full",
			Self::Day => "day",
			Self::Week => "week",
			Self::Month => "month",
			Self::Archive => "archive",
		}
	}

	/// How many days a rolling dump covers. `None` for the others.
	pub(crate) const fn rolling_days(self) -> Option<u32> {
		match self {
			Self::Day => Some(1),
			Self::Week => Some(7),
			Self::Month => Some(30),
			Self::Full | Self::Archive => None,
		}
	}

	/// Whether Spansh replaces the dump by a newer one with a later window.
	pub(crate) const fn is_rolling(self) -> bool {
		self.rolling_days().is_some()
	}
}

impl fmt::Display for ArtifactKind {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.as_str())
	}
}

impl FromStr for ArtifactKind {
	type Err = anyhow::Error;

	fn from_str(name: &str) -> Result<Self> {
		Self::value_variants()
			.iter()
			.copied()
			.find(|kind| kind.as_str() == name)
			.with_context(|| format!("unsupported artifact kind {name:?}"))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn every_form_of_a_kind_has_the_same_name() -> Result<()> {
		for &kind in ArtifactKind::value_variants() {
			let name = kind.as_str();
			assert_eq!(kind.to_string(), name);
			assert_eq!(name.parse::<ArtifactKind>()?, kind);
			assert_eq!(serde_json::to_value(kind)?, json!(name));
			assert_eq!(serde_json::from_value::<ArtifactKind>(json!(name))?, kind);
			let argument = kind.to_possible_value().context("hidden kind")?;
			assert_eq!(argument.get_name(), name);
		}
		"year".parse::<ArtifactKind>().unwrap_err();
		Ok(())
	}
}
