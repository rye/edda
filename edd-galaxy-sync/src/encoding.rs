//! How a pinned source file is compressed.
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// Manifests keep the lowercase name, and an artifact's ID depends on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Encoding {
	#[default]
	Gzip,
	Bzip2,
	/// Not compressed.
	Raw,
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::{Context, Result};
	use serde_json::json;

	#[test]
	fn an_encoding_has_one_name_in_manifests_and_arguments() -> Result<()> {
		for (encoding, name) in [
			(Encoding::Gzip, "gzip"),
			(Encoding::Bzip2, "bzip2"),
			(Encoding::Raw, "raw"),
		] {
			assert_eq!(serde_json::to_value(encoding)?, json!(name));
			let argument = encoding.to_possible_value().context("hidden encoding")?;
			assert_eq!(argument.get_name(), name);
		}
		assert_eq!(Encoding::default(), Encoding::Gzip);
		Ok(())
	}
}
