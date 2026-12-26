//! What a root collects. The galaxy tables hold the whole galaxy, so there is
//! one choice. The file keeps roots apart that once were limited to a region.
use anyhow::{Context, Result};
use edd_eddn::storage::lock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const FILE: &str = "scope.json";

// Keep the fields for existing files and checkpoint hashes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(try_from = "Fields")]
pub(crate) struct Scope {
	all: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
	#[serde(default)]
	all: bool,
	center_ly: Option<serde::de::IgnoredAny>,
	half_extent_ly: Option<serde::de::IgnoredAny>,
}

impl TryFrom<Fields> for Scope {
	type Error = &'static str;

	fn try_from(fields: Fields) -> Result<Self, Self::Error> {
		if fields.center_ly.is_some() || fields.half_extent_ly.is_some() {
			Err(
				"this root is limited to a region, but the galaxy tables hold the whole galaxy; use a new root with configure-scope --all",
			)
		} else if fields.all {
			Ok(Self::ALL)
		} else {
			Err("scope requires all: true")
		}
	}
}

impl Scope {
	pub(crate) const ALL: Self = Self { all: true };

	pub(crate) fn load(root: &Path) -> Result<Self> {
		edd_eddn::storage::load(&root.join(FILE)).context("run configure-scope --all first")
	}
	pub(crate) fn load_optional(root: &Path) -> Result<Option<Self>> {
		if root.join(FILE).try_exists()? {
			return Self::load(root).map(Some);
		}
		Ok(None)
	}
	pub(crate) fn save(&self, root: &Path) -> Result<()> {
		edd_eddn::storage::atomic(&root.join(FILE), self)
	}
	pub(crate) fn id(&self) -> String {
		format!(
			"{:x}",
			Sha256::digest(serde_json::to_vec(self).expect("plain data always serializes"))
		)
	}
	/// Names what this scope has imported into the galaxy tables: the
	/// checkpoints, receipts and chain of dumps. A root that was used with the
	/// older tables has others under [`Self::id`].
	pub(crate) fn intake(&self) -> String {
		format!("{:x}", Sha256::digest(format!("typed {}", self.id())))
	}
}

/// The scope of a root, which it gets now if it has none.
pub(crate) fn configure_scope(root: &Path) -> Result<Scope> {
	let _guard = lock(root, "scope.lock")?;
	if let Some(stored) = Scope::load_optional(root)? {
		return Ok(stored);
	}
	Scope::ALL.save(root)?;
	Ok(Scope::ALL)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::cli::Cli;
	use clap::Parser;

	#[test]
	fn a_root_collects_the_whole_galaxy() -> Result<()> {
		let root = tempfile::tempdir()?;
		assert!(Scope::load_optional(root.path())?.is_none());
		Scope::ALL.save(root.path())?;
		assert_eq!(
			std::fs::read_to_string(root.path().join(FILE))?
				.split_whitespace()
				.collect::<String>(),
			r#"{"all":true}"#
		);
		assert_eq!(Scope::load(root.path())?, Scope::ALL);
		// Existing checkpoints and receipts are found by this name.
		assert_eq!(
			Scope::ALL.intake(),
			"d0cffe6d712bef924a68293063c25df75ba9ef628b34f182aa1bc98ed8f811e3"
		);
		Ok(())
	}

	#[test]
	fn a_region_is_refused() -> Result<()> {
		let root = tempfile::tempdir()?;
		std::fs::write(
			root.path().join(FILE),
			r#"{"center_ly":[-1.5,0.0,1.0],"half_extent_ly":500.0}"#,
		)?;
		let error = format!("{:#}", Scope::load(root.path()).unwrap_err());
		assert!(error.contains("limited to a region"), "{error}");
		std::fs::write(root.path().join(FILE), r#"{"all":false}"#)?;
		assert!(Scope::load(root.path()).is_err());
		Ok(())
	}

	#[test]
	fn configure_scope_takes_only_the_whole_galaxy() -> Result<()> {
		let parse = |arguments: &[&str]| {
			Cli::try_parse_from([&["sync", "configure-scope"], arguments].concat())
		};
		assert!(parse(&[]).is_err());
		assert!(parse(&["--all", "--half-extent-ly", "300"]).is_err());
		parse(&["--all"])?;

		let root = tempfile::tempdir()?;
		for _ in 0..2 {
			assert_eq!(configure_scope(root.path())?, Scope::ALL);
			assert_eq!(Scope::load(root.path())?, Scope::ALL);
		}
		Ok(())
	}
}
