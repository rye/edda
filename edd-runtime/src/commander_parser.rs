//! Changes a commander to a newer version of the parser, for an operator.
//!
//! The *parser* is the code that understands a journal line. When a new version of
//! Eddington has a better one, the state of the commander can be computed again with it.
//! [`edd_commander`] explains the terms, and what each step does. The steps are:
//!
//! 1. Stop the server. Steps 3 and 5 need the archive for themselves. If the server runs
//!    again between two steps, repeat the second half of step 3 before the plan.
//! 2. [`commander_setup_parser_upgrade`] prepares the database. The two setups of
//!    [`commander_lifecycle`](crate::commander_lifecycle) must have been done before.
//! 3. [`edd_commander::new_generation`] and [`edd_commander::replay_generation`] compute the
//!    state with the new parser.
//! 4. [`commander_plan_parser_upgrade`] returns a plan for the operator to look at.
//! 5. [`commander_upgrade_parser`] carries it out. The server then needs the new authority
//!    in its settings.
//!
//! The functions here are those of [`edd_commander`] with one addition: they first check
//! the roles and their rights with
//! [`audit_commander_profile`](crate::audit_commander_profile). So use these if the database
//! was set up with this crate, as it always is with the commands. [`Command`] offers them on
//! the command line, as `eddington catalog runtime commander parser`.
//!
//! Each function needs a connection of the operator without an open transaction. If the
//! database holds several commanders, choose one before with
//! [`edd_commander::use_commander`].
//!
//! An [example](crate::commander_operator#example) shows the file for `--limits-file`.
use anyhow::Result;
use edd_commander::{ParserUpgradeOutcome, ParserUpgradePlan, ParserUpgradeStage, RebindLimits};
use serde_json::Value;
use sqlx::PgConnection;
use std::path::Path;
use uuid::Uuid;
async fn authorize(db: &mut PgConnection) -> Result<()> {
	edd_pg_session::ensure_idle_connection(db).await?;
	crate::audit_commander_profile(db).await?;
	Ok(())
}
/// Like [`edd_commander::setup_parser_upgrade`], after an audit of the commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_setup_parser_upgrade(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<Value> {
	authorize(db).await?;
	edd_commander::setup_parser_upgrade(db, path, limits).await
}
/// Like [`edd_commander::plan_parser_upgrade`], after an audit of the commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_plan_parser_upgrade(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	generation: Uuid,
) -> Result<ParserUpgradePlan> {
	authorize(db).await?;
	edd_commander::plan_parser_upgrade(db, path, limits, generation).await
}
/// Like [`edd_commander::perform_parser_upgrade`], after an audit of the commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_upgrade_parser(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &ParserUpgradePlan,
) -> Result<ParserUpgradeOutcome> {
	authorize(db).await?;
	edd_commander::perform_parser_upgrade(db, path, limits, plan).await
}
/// Like [`edd_commander::perform_parser_upgrade_with_hook`], after an audit of the
/// commander's roles.
///
/// # Errors
///
/// Returns an error if the audit fails, or for the reasons of that function.
pub async fn commander_upgrade_parser_with_hook<F>(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &ParserUpgradePlan,
	hook: F,
) -> Result<ParserUpgradeOutcome>
where
	F: FnMut(ParserUpgradeStage) -> Result<()>,
{
	authorize(db).await?;
	edd_commander::perform_parser_upgrade_with_hook(db, path, limits, plan, hook).await
}

mod cli;
pub use cli::{Command, execute};
