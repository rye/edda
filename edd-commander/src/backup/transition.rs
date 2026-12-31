//! Changes of the archive's authority: a physical rebind or a parser upgrade.
//! Each has an intent file beside the archive and one SQL row with its state.
use super::{AuditMode, absorb, migrations::Setup, table_exists};
use crate::archive::read_file;
use crate::states::ChangeState;
use crate::{ApiAuthority, GenerationPolicy};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgConnection;
use std::path::Path;
use std::time::Instant;

/// Checks the last physical rebind and its intent file, and adds its row to the
/// snapshot's metadata digest.
///
/// Returns the authority that it replaces if it is not finished.
pub(super) async fn check_rebind(
	db: &mut PgConnection,
	root: &Path,
	setup: Setup,
	mode: AuditMode<'_>,
	authority: &ApiAuthority,
	metadata: &mut Sha256,
) -> Result<Option<ApiAuthority>> {
	let installed = table_exists(db, "physical_rebind").await?;
	ensure!(
		installed == (setup >= Setup::PhysicalRebind),
		"commander rebind table/migration inventory differs"
	);
	check_intent_file(
		&root.join(".commander-rebind-intent"),
		mode.rebind_intent(),
		installed,
	)?;
	if !installed {
		return Ok(None);
	}
	let rebind: Option<Value> = sqlx::query_scalar(
		"SELECT pg_catalog.to_jsonb(r) \
		FROM edda_commander.physical_rebind r WHERE singleton",
	)
	.fetch_optional(db)
	.await?;
	let mut previous = None;
	if let Some(row) = &rebind {
		previous = unfinished(row, mode.rebind_intent(), authority)?;
		// With parser upgrades installed, the authority history proves this.
		if previous.is_none() && setup < Setup::ParserUpgrade {
			let next: ApiAuthority = serde_json::from_value(row["intent"]["next"].clone())?;
			ensure!(
				next == *authority,
				"completed rebind authority differs from current marker"
			);
		}
	}
	absorb(metadata, &rebind.unwrap_or(Value::Null))?;
	Ok(previous)
}

/// Does the same as [`check_rebind`] for the last parser upgrade.
pub(super) async fn check_parser_upgrade(
	db: &mut PgConnection,
	root: &Path,
	setup: Setup,
	mode: AuditMode<'_>,
	authority: &ApiAuthority,
	metadata: &mut Sha256,
) -> Result<Option<ApiAuthority>> {
	let installed = table_exists(db, "parser_upgrade").await?;
	ensure!(
		installed == (setup >= Setup::ParserUpgrade),
		"parser upgrade schema/migration inventory differs"
	);
	check_intent_file(
		&root.join(".commander-upgrade-intent"),
		mode.upgrade_intent(),
		installed,
	)?;
	if let Some(intent) = mode.upgrade_intent() {
		let intent: Value = serde_json::from_slice(intent)?;
		let valid: bool = sqlx::query_scalar("SELECT edda_commander.valid_upgrade_intent($1)")
			.bind(&intent)
			.fetch_one(&mut *db)
			.await?;
		ensure!(valid, "invalid frozen parser upgrade audit intent");
	}
	if !installed {
		return Ok(None);
	}
	let upgrade: Option<Value> = sqlx::query_scalar(
		"SELECT pg_catalog.to_jsonb(u) \
		FROM edda_commander.parser_upgrade u WHERE singleton",
	)
	.fetch_optional(db)
	.await?;
	let previous = match &upgrade {
		Some(row) => unfinished(row, mode.upgrade_intent(), authority)?,
		None => None,
	};
	absorb(metadata, &upgrade.unwrap_or(Value::Null))?;
	Ok(previous)
}

/// Checks the history of all finished changes, and adds how many there are and their
/// digest to the snapshot's metadata digest. Returns both.
///
/// `before_unfinished` is the authority that an unfinished change replaces. The history
/// does not have that change yet, so it ends there instead of at `authority`.
pub(super) async fn check_history(
	db: &mut PgConnection,
	authority: &ApiAuthority,
	before_unfinished: Option<&ApiAuthority>,
	policy: Option<&GenerationPolicy>,
	started: Instant,
	max_seconds: u32,
	metadata: &mut Sha256,
) -> Result<(u32, String)> {
	let policy = policy.context("parser upgrade requires lifecycle policy")?;
	let (count, sha256) = crate::authority_history::audit(
		db,
		authority,
		policy,
		before_unfinished,
		started,
		max_seconds,
	)
	.await?;
	absorb(
		metadata,
		&json!({"authority_transition_count":count,"authority_transitions_sha256":sha256}),
	)?;
	Ok((count, sha256))
}

/// Checks that the intent file is the expected one, or absent if none is.
/// `installed` is whether the database has the table for this change.
fn check_intent_file(path: &Path, expected: Option<&[u8]>, installed: bool) -> Result<()> {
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
fn unfinished(
	row: &Value,
	expected: Option<&[u8]>,
	authority: &ApiAuthority,
) -> Result<Option<ApiAuthority>> {
	let state = ChangeState::of(row).context("authority change state missing or unknown")?;
	if state == ChangeState::Verified {
		return Ok(None);
	}
	let expected: Value = serde_json::from_slice(
		expected.context("commander backup refuses unfinished SQL change")?,
	)?;
	ensure!(
		row["intent"] == expected,
		"authority change SQL intent differs"
	);
	let previous: ApiAuthority = serde_json::from_value(expected["previous"].clone())?;
	let next: ApiAuthority = serde_json::from_value(expected["next"].clone())?;
	let current = if state == ChangeState::Prepared {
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
			unfinished(&row(state), Some(&bytes), other).unwrap_err();
			unfinished(&row(state), None, current).unwrap_err();
			let another = serde_json::to_vec(&json!({"previous": old, "next": old})).unwrap();
			unfinished(&row(state), Some(&another), current).unwrap_err();
		}
		unfinished(&row("other"), Some(&bytes), &new).unwrap_err();
		unfinished(&json!({}), None, &new).unwrap_err();
	}
}
