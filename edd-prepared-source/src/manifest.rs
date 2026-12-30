//! What a manifest says about how its source was normalized.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

/// The facts that a prepared source supplies.
// In the order of their names, which artifact keys in the catalog depend on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionFamily {
	Body,
	System,
}

/// The revision of the normalizer that wrote an extract. The first extracts give only their
/// format, which had the same number.
///
/// # Errors
/// Returns an error if there is no revision, or it is not in 1 to 65535.
pub fn normalizer_revision(manifest: &Value) -> Result<i32> {
	let revision = manifest
		.get("normalizer_revision")
		.unwrap_or(&manifest["format_version"])
		.as_i64()
		.context("normalizer revision missing")?;
	ensure!(
		(1..=65535).contains(&revision),
		"normalizer revision must be 1..65535"
	);
	Ok(i32::try_from(revision)?)
}

/// The families that an extract supplies: both, if it does not say.
///
/// # Errors
/// Returns an error if the manifest names no family, more than two, or an unknown one.
pub fn projection_families(manifest: &Value) -> Result<BTreeSet<ProjectionFamily>> {
	let Some(families) = manifest.get("projection_families") else {
		return Ok([ProjectionFamily::Body, ProjectionFamily::System].into());
	};
	let families = families.as_array().context("invalid projection families")?;
	ensure!(
		(1..=2).contains(&families.len()),
		"unsupported projection families"
	);
	families
		.iter()
		.map(|family| match family.as_str() {
			Some("body") => Ok(ProjectionFamily::Body),
			Some("system") => Ok(ProjectionFamily::System),
			_ => bail!("unsupported projection families"),
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn an_early_extract_has_the_revision_of_its_format_and_both_families() {
		let manifest = json!({"format_version": 1});
		assert_eq!(normalizer_revision(&manifest).unwrap(), 1);
		assert_eq!(
			json!(projection_families(&manifest).unwrap()).to_string(),
			r#"["body","system"]"#
		);
	}

	#[test]
	fn families_are_sorted_and_named_once() {
		for (given, expected) in [
			(json!(["system", "body"]), json!(["body", "system"])),
			(json!(["system", "system"]), json!(["system"])),
			(json!(["body"]), json!(["body"])),
		] {
			let manifest = json!({"projection_families": given});
			assert_eq!(json!(projection_families(&manifest).unwrap()), expected);
		}
	}

	#[test]
	fn unsupported_values_are_refused() {
		for families in [
			json!([]),
			json!(["ring"]),
			json!(["body", "system", "body"]),
			json!("body"),
			json!([{"body": null}]),
			json!(null),
		] {
			projection_families(&json!({"projection_families": families})).unwrap_err();
		}
		for revision in [json!(0), json!(65536), json!("4"), json!(null)] {
			normalizer_revision(&json!({"format_version": 2, "normalizer_revision": revision}))
				.unwrap_err();
		}
	}
}
