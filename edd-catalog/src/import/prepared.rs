//! Checks of a prepared extract that need no database.
use super::ExtractSelection;
use crate::projection;
use anyhow::{Context, Result, ensure};
use edd_prepared_source::{QuarantineSummary, read_manifest};
use serde_json::{Value, json};
use std::path::Path;

/// The manifest and the values that identify its artifact in the catalog. The
/// records themselves are checked while they are merged.
pub(crate) struct PreparedExtract {
	pub(crate) manifest: Value,
	pub(crate) quarantine: Option<QuarantineSummary>,
	pub(crate) provider: String,
	/// SHA-256 of the upstream source.
	pub(crate) source: String,
	/// SHA-256 of `systems.jsonl`.
	pub(crate) output: String,
	pub(crate) revision: i32,
	pub(crate) families: Value,
	pub(crate) snapshot: String,
}
impl PreparedExtract {
	/// `chunk` says that the extract is a part of a source that has not been read to
	/// its end.
	pub(crate) fn read(
		directory: &Path,
		selection: Option<&ExtractSelection>,
		chunk: bool,
	) -> Result<Self> {
		let metadata = read_manifest(directory)?;
		if let Some(selection) = selection {
			ensure!(
				metadata.sha256() == selection.manifest_sha256,
				"prepared source manifest changed"
			);
		}
		let manifest = metadata.into_value();
		let quarantine = if chunk {
			None
		} else {
			edd_prepared_source::manifest_quarantine(&manifest)?
		};
		if let Some(summary) = &quarantine {
			edd_prepared_source::verify_quarantine(directory, summary, &|| Ok(()))?;
		}
		ensure!(
			(manifest["format_version"] == 1
				|| manifest["format_version"] == 2
				|| quarantine.is_some())
				&& (quarantine.is_some() || manifest["source_scan_complete"] == !chunk),
			"unsupported or unfinished extract"
		);
		ensure!(
			manifest["coverage"]["status"] == "partial",
			"the manifest of the extract does not say that it is partial"
		);
		let provider = manifest["source"]
			.as_str()
			.context("missing provider")?
			.to_owned();
		ensure!(
			matches!(provider.as_str(), "edsm" | "spansh"),
			"unsupported provider"
		);
		let source = digest(&manifest, "source_sha256").context("missing source digest")?;
		let output = digest(&manifest, "output_sha256").context("missing output digest")?;
		for digest in [&source, &output] {
			ensure!(
				digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
				"invalid artifact digest"
			);
		}
		Ok(Self {
			quarantine,
			revision: edd_prepared_source::normalizer_revision(&manifest)?,
			families: json!(edd_prepared_source::projection_families(&manifest)?),
			snapshot: projection::snapshot_key(&source, &manifest)?,
			provider,
			source,
			output,
			manifest,
		})
	}
}
fn digest(manifest: &Value, key: &str) -> Option<String> {
	manifest[key].as_str().map(str::to_owned)
}
