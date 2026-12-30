//! Optional explicit abandonment of a building generation. Identity and every
//! checkpoint proof remain; neither raw receipt nor the active epoch changes.
use crate::generation_lifecycle::{Action, candidate_ids, digest, lifecycle};
use crate::{GenerationFence, GenerationUsage, RebindLimits};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::path::Path;
use uuid::Uuid;
const MIGRATION: &str = include_str!("../../migrations/0031_commander_abandoned_builds.sql");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAbortCheckpoint {
	pub processed_through: String,
	pub prefix_sha256: String,
	pub state_sha256: String,
	pub payload_bytes: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAbortCandidate {
	pub generation_id: Uuid,
	pub parser_version: u32,
	pub reducer_version: u32,
	pub checkpoint: Option<GenerationAbortCheckpoint>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAbortPlan {
	pub version: u32,
	pub fence: GenerationFence,
	pub candidates: Vec<GenerationAbortCandidate>,
	pub sha256: String,
}
impl GenerationAbortPlan {
	/// Checks the fence and the candidates of the plan.
	///
	/// # Errors
	///
	/// Returns an error if the abort intent has invalid identifiers, bounds, or authorization
	/// evidence.
	pub fn validate(&self) -> Result<()> {
		self.fence.validate()?;
		candidate_ids(
			&self
				.candidates
				.iter()
				.map(|c| c.generation_id)
				.collect::<Vec<_>>(),
		)?;
		ensure!(
			self.version == 1
				&& digest(&self.sha256)
				&& self
					.candidates
					.iter()
					.all(|c| (1..=65535).contains(&c.parser_version)
						&& (1..=65535).contains(&c.reducer_version)
						&& c.checkpoint.as_ref().is_none_or(|p| p
							.processed_through
							.parse::<u64>()
							.is_ok_and(|n| n.to_string() == p.processed_through)
							&& digest(&p.prefix_sha256)
							&& digest(&p.state_sha256)
							&& (2..=1_048_576).contains(&p.payload_bytes))),
			"invalid bounded abandoned-build plan"
		);
		crate::online::bounded_json(self, 16384)?;
		Ok(())
	}
}
pub(crate) async fn installed(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=31)",
	)
	.fetch_one(db)
	.await?)
}
pub(crate) async fn install(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	let result = async {
		crate::repository::lock(&mut tx).await?;
		sqlx::query("SET LOCAL synchronous_commit=on")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SELECT edda_commander.generation_assert_operator()")
			.execute(&mut *tx)
			.await?;
		let prior: Option<String> = sqlx::query_scalar(
			"SELECT sha256 FROM edda_commander.schema_migration WHERE version=31",
		)
		.fetch_optional(&mut *tx)
		.await?;
		let hash = crate::repository::sha(MIGRATION);
		if let Some(prior) = prior {
			ensure!(prior == hash, "abandoned-build migration checksum differs");
		} else {
			sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
			sqlx::query("INSERT INTO edda_commander.schema_migration VALUES(31,$1)")
				.bind(hash)
				.execute(&mut *tx)
				.await?;
		}
		Ok::<_, anyhow::Error>(())
	}
	.await;
	match result {
		Ok(()) => {
			tx.commit().await?;
			Ok(())
		}
		Err(e) => {
			tx.rollback().await?;
			Err(e)
		}
	}
}
/// Installs what the database needs to abort unfinished generations, and returns the usage.
///
/// # Errors
///
/// Returns an error if the limits are invalid, another writer session is active, the
/// archive or the database fails its audit, or what aborts generations cannot be installed.
pub async fn setup_generation_abort(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationUsage> {
	Ok(serde_json::from_value(
		lifecycle(db, path, limits, Action::SetupAbort).await?,
	)?)
}
/// Plans to abort some unfinished generations, without changing them.
///
/// # Errors
///
/// Returns an error if the supplied generation or expected state is invalid, or the database
/// cannot create the plan.
pub async fn plan_generation_abort(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	ids: &[Uuid],
) -> Result<GenerationAbortPlan> {
	candidate_ids(ids)?;
	let plan: GenerationAbortPlan = serde_json::from_value(
		lifecycle(db, path, limits, Action::PlanAbort(ids.to_vec())).await?,
	)?;
	plan.validate()?;
	Ok(plan)
}
/// Aborts the unfinished generations of a plan.
///
/// # Errors
///
/// Returns an error if the operation or its fence is invalid, or the database refuses the
/// requested generation change.
pub async fn abort_building_generations(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationAbortPlan,
) -> Result<Value> {
	plan.validate()?;
	lifecycle(db, path, limits, Action::Abort(plan.clone())).await
}
