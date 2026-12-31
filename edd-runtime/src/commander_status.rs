//! What the database says about its commander profile.
use anyhow::{Context, Result, ensure};
use edd_commander::CommanderRoles;
use edd_commander_state::CheckpointBounds;
use edd_domain::CommanderId;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

/// How a commander is set up in the database, as
/// [`audit_commander_profile`](crate::audit_commander_profile) reports it.
///
/// As JSON it also has `version`, which is 1, and, in a database with these features,
/// whether a rebind or a parser upgrade was started and not finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommanderStatus {
	version: u32,
	/// Identifies the commander in the database, as in their profile.
	pub profile_id: Uuid,
	/// The name of the commander in Eddington, as in their profile.
	pub commander_id: CommanderId,
	/// The database roles that belong to this commander.
	pub roles: CommanderRoles,
	/// How large a checkpoint may be, as in the profile.
	pub checkpoint_bounds: CheckpointBounds,
	/// Whether the archive was indexed completely, by
	/// [`bootstrap_archive`](edd_commander::bootstrap_archive).
	///
	/// `None` if the database has no information about the progress of this commander.
	pub bootstrap_complete: Option<bool>,
	/// The generation that the server shows and continues. `None` if none is active yet.
	pub active_generation: Option<Uuid>,
	/// The parser version of the active generation. `None` if no generation is active.
	pub active_parser_version: Option<u32>,
	/// The reducer version of the active generation. `None` if no generation is active.
	pub active_reducer_version: Option<u32>,
	/// None before the migration that adds the change.
	#[serde(skip_serializing_if = "Option::is_none")]
	physical_rebind_pending: Option<bool>,
	/// None before the migration that adds the change.
	#[serde(skip_serializing_if = "Option::is_none")]
	authority_upgrade_pending: Option<bool>,
}

impl CommanderStatus {
	pub(crate) async fn read(db: &mut PgConnection) -> Result<Self> {
		let status: Option<Json<Self>> =
			sqlx::query_scalar("SELECT edda_commander.configuration_status()")
				.fetch_one(db)
				.await
				.context("cannot read the commander status")?;
		let Json(status) = status.context("the database has no index of this commander; \"eddington catalog runtime commander configure\" sets it up")?;
		ensure!(
			status.version == 1,
			"this program does not know the version of the commander's index in the database"
		);
		status.roles.validate()?;
		Ok(status)
	}

	/// Whether no parser upgrade waits for its verification.
	pub(crate) async fn authority_upgrade_finished(&self, db: &mut PgConnection) -> Result<bool> {
		let installed = installed(db, "edda_commander.parser_upgrade").await?;
		Ok(!pending(self.authority_upgrade_pending, installed)?)
	}

	/// Whether no physical rebind waits for its verification.
	pub(crate) async fn physical_rebind_finished(&self, db: &mut PgConnection) -> Result<bool> {
		let installed = installed(db, "edda_commander.physical_rebind").await?;
		Ok(!pending(self.physical_rebind_pending, installed)?)
	}

	/// # Errors
	/// Returns an error if this program cannot read the active generation.
	pub(crate) fn require_supported_generation(&self) -> Result<()> {
		if self.active_generation.is_none() {
			return Ok(());
		}
		edd_commander_state::require_supported_versions(
			self.active_parser_version
				.context("missing active parser version")?,
			self.active_reducer_version
				.context("missing active reducer version")?,
		)
	}
}

async fn installed(db: &mut PgConnection, table: &str) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT pg_catalog.to_regclass($1) IS NOT NULL")
			.bind(table)
			.fetch_one(db)
			.await?,
	)
}

/// The migration that adds the table of a change also makes the status report it.
/// After that, a missing value is an error and not "nothing pending".
fn pending(reported: Option<bool>, installed: bool) -> Result<bool> {
	match reported {
		Some(pending) => Ok(pending),
		None if !installed => Ok(false),
		None => anyhow::bail!("commander status does not report an installed change"),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, json};

	fn status(extra: &Value) -> serde_json::Result<CommanderStatus> {
		let mut status = json!({
			"version": 1, "profile_id": Uuid::nil(), "commander_id": "synthetic",
			"roles": CommanderRoles::default(),
			"checkpoint_bounds": {
				"max_bytes": 1, "max_material_items_per_category": 1,
				"max_material_name_bytes": 1, "max_exploration_systems": 1,
				"max_exploration_bodies_per_system": 1, "max_warning_codes": 1,
			},
			"bootstrap_complete": null, "active_generation": null,
			"active_parser_version": null, "active_reducer_version": null,
		});
		for (key, value) in extra.as_object().unwrap() {
			status[key] = value.clone();
		}
		let parsed: CommanderStatus = serde_json::from_value(status.clone())?;
		assert_eq!(serde_json::to_value(&parsed)?, status);
		Ok(parsed)
	}

	#[test]
	fn an_unreported_change_passes_only_before_its_migration() {
		let old = status(&json!({})).unwrap();
		assert!(!pending(old.physical_rebind_pending, false).unwrap());
		pending(old.physical_rebind_pending, true).unwrap_err();
		let new = json!({"physical_rebind_pending": true, "authority_upgrade_pending": false});
		let new = status(&new).unwrap();
		assert!(pending(new.physical_rebind_pending, true).unwrap());
		assert!(!pending(new.authority_upgrade_pending, true).unwrap());
		status(&json!({"physical_rebind_pending": "true"})).unwrap_err();
	}

	#[test]
	fn an_active_generation_needs_its_versions() {
		status(&json!({}))
			.unwrap()
			.require_supported_generation()
			.unwrap();
		let unversioned = status(&json!({"active_generation": Uuid::nil()})).unwrap();
		assert!(unversioned.require_supported_generation().is_err());
	}
}
