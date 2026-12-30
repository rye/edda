//! Explicit audited parser-upgrade operator boundary; never a service handler.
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
/// Returns an error if session checks or parser upgrade setup fail.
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
/// Returns an error if session checks or parser upgrade planning fail.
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
/// Returns an error if preflight, replay, or publication of the parser generation fails.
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
/// Returns an error if preflight, replay, a hook, or publication of the parser generation
/// fails.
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
