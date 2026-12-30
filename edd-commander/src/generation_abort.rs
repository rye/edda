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

/// How far a generation had come when an operator planned to give it up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAbortCheckpoint {
	/// The last record in its checkpoint, as a decimal number.
	pub processed_through: String,
	/// The [prefix hash](crate::Locator::prefix_sha256) of that record.
	pub prefix_sha256: String,
	/// The SHA-256 of the checkpoint, in lowercase hexadecimal.
	pub state_sha256: String,
	/// The size of the checkpoint in bytes.
	pub payload_bytes: u32,
}
/// A generation that a plan gives up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAbortCandidate {
	/// The ID of the generation.
	pub generation_id: Uuid,
	/// The version of the parser that it was created for.
	pub parser_version: u32,
	/// The version of the reducer that it was created for.
	pub reducer_version: u32,
	/// Its checkpoint, or `None` if it was never saved.
	pub checkpoint: Option<GenerationAbortCheckpoint>,
}
/// Which generations to give up, as [`plan_generation_abort`] found them.
///
/// Look at its `candidates`, then give it to [`abort_building_generations`] unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationAbortPlan {
	/// The version of this format. Always 1.
	pub version: u32,
	/// The situation in which the plan was made.
	pub fence: GenerationFence,
	/// One to three generations.
	pub candidates: Vec<GenerationAbortCandidate>,
	/// A digest of the plan, in lowercase hexadecimal. The database computes it, and
	/// refuses a plan that was changed.
	pub sha256: String,
}
impl GenerationAbortPlan {
	/// Checks that the fields have valid values. It does not ask the database whether
	/// they are still true, and does not compute the digest again.
	///
	/// # Errors
	///
	/// Returns an error if a field is not valid, if there are no or more than three
	/// generations, or if one is named twice.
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
/// Prepares the database for giving up unfinished generations, and returns how many there
/// are.
///
/// It is needed once, after
/// [`setup_generation_lifecycle`](crate::setup_generation_lifecycle). Repeating it
/// changes nothing. It is an [audited operation](crate#audited-operations) on the archive
/// in `path`.
///
/// # Errors
///
/// Returns an error if a requirement of an audited operation is not met, if the earlier
/// setup is missing, or if the database cannot be changed.
pub async fn setup_generation_abort(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationUsage> {
	Ok(serde_json::from_value(
		lifecycle(db, path, limits, Action::SetupAbort).await?,
	)?)
}
/// Plans to give up some generations that are still being built. It changes nothing yet.
///
/// `ids` has one to three of them. It is an [audited operation](crate#audited-operations)
/// on the archive in `path`.
///
/// # Errors
///
/// Returns an error if a generation is not being built, if [`setup_generation_abort`] was
/// not done, or if a requirement of an audited operation is not met.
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
/// Gives up the generations of a plan, and deletes their checkpoints.
///
/// They cannot be continued, but stay on record. It is an [audited
/// operation](crate#audited-operations) on the archive in `path`.
///
/// The result is a JSON report. Its `status` is `aborted`, or `coalesced` if the same
/// plan was carried out before.
///
/// # Errors
///
/// Returns an error if the plan is invalid or the situation is no longer the one in its
/// fence, or if a requirement of an audited operation is not met.
pub async fn abort_building_generations(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationAbortPlan,
) -> Result<Value> {
	plan.validate()?;
	lifecycle(db, path, limits, Action::Abort(plan.clone())).await
}
