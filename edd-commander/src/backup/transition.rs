//! Changes of the archive's authority: a physical rebind or a parser upgrade.
//! Each has an intent file beside the archive and one SQL row with its state.
use crate::ApiAuthority;
use crate::archive::read_file;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::Path;

/// Checks that the intent file is the expected one, or absent if none is.
/// `installed` is whether the database has the table for this change.
pub(super) fn check_intent_file(
	path: &Path,
	expected: Option<&[u8]>,
	installed: bool,
) -> Result<()> {
	if let Some(expected) = expected {
		ensure!(
			installed && read_file(path, 16384)? == expected,
			"authority change intent file differs"
		);
	} else {
		ensure!(
			edd_files::entry_absent(path)?,
			"commander backup refuses an unfinished authority change"
		);
	}
	Ok(())
}

/// The authority that an unfinished change replaces, or `None` when the change
/// in `row` is verified. An unfinished change must be the expected one, and
/// `authority` must be the one its phase calls for.
pub(super) fn unfinished(
	row: &Value,
	expected: Option<&[u8]>,
	authority: &ApiAuthority,
) -> Result<Option<ApiAuthority>> {
	let state = row["state"]
		.as_str()
		.context("authority change state missing")?;
	if state == "verified" {
		return Ok(None);
	}
	let expected: Value = serde_json::from_slice(
		expected.context("commander backup refuses unfinished SQL change")?,
	)?;
	ensure!(
		matches!(state, "prepared" | "applied") && row["intent"] == expected,
		"authority change SQL intent differs"
	);
	let previous: ApiAuthority = serde_json::from_value(expected["previous"].clone())?;
	let next: ApiAuthority = serde_json::from_value(expected["next"].clone())?;
	let current = if state == "prepared" {
		&previous
	} else {
		&next
	};
	ensure!(
		authority == current,
		"authority change phase differs from the current authority"
	);
	Ok(Some(previous))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ArchiveIdentity;
	use serde_json::json;
	use uuid::Uuid;

	fn authority(id: u128) -> ApiAuthority {
		ApiAuthority {
			version: 1,
			profile_id: Uuid::from_u128(1),
			authority_id: Uuid::from_u128(id),
			generation_id: Uuid::from_u128(id),
			filesystem: ArchiveIdentity {
				root_device: 1,
				root_inode: 2,
				lock_device: 1,
				lock_inode: 3,
			},
		}
	}

	#[test]
	fn an_unfinished_change_must_be_expected_and_match_its_phase() {
		let (old, new) = (authority(2), authority(3));
		let intent = json!({"previous": old, "next": new});
		let bytes = serde_json::to_vec(&intent).unwrap();
		let row = |state: &str| json!({"state": state, "intent": intent});

		assert_eq!(unfinished(&row("verified"), None, &new).unwrap(), None);
		for (state, current, other) in [("prepared", &old, &new), ("applied", &new, &old)] {
			let previous = unfinished(&row(state), Some(&bytes), current).unwrap();
			assert_eq!(previous.as_ref(), Some(&old), "{state}");
			assert!(unfinished(&row(state), Some(&bytes), other).is_err());
			assert!(unfinished(&row(state), None, current).is_err());
			let another = serde_json::to_vec(&json!({"previous": old, "next": old})).unwrap();
			assert!(unfinished(&row(state), Some(&another), current).is_err());
		}
		assert!(unfinished(&row("other"), Some(&bytes), &new).is_err());
		assert!(unfinished(&json!({}), None, &new).is_err());
	}
}
