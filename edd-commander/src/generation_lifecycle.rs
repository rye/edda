//! Explicit operator lifecycle for derived checkpoints. Raw receipt facts and
//! generation identities are never removed by these ports.
use crate::commanders::WriterLock;
use crate::{ApiAuthority, RebindLimits};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{collections::BTreeSet, path::Path};
use uuid::Uuid;
const MIGRATION: &str = include_str!("../../migrations/0030_commander_checkpoint_lifecycle.sql");
/// How many generations of a commander there may be.
///
/// [`configure_generation_policy`] changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPolicy {
	/// The version of this format. Always 1.
	pub version: u32,
	/// How often the policy was changed. 0 for the default one.
	pub revision: u64,
	/// Whether an operator has set the limits. Otherwise both are 4.
	pub configured: bool,
	/// How many generations may have a checkpoint in the database: 1 to 4. Those that are
	/// being built count from the start.
	pub resident_limit: u32,
	/// How many generations there may be in total: 1 to 128. Retired and aborted ones
	/// count too, since a generation is never forgotten, even if its checkpoint was
	/// deleted.
	///
	/// Each parser upgrade and each rebind needs one more. If the limit is reached, raise
	/// it. After 128 generations neither is possible any longer.
	pub metadata_limit: u32,
	/// A digest of the other fields, in lowercase hexadecimal. The database computes it.
	pub sha256: String,
}
/// Names one exact version of a [`GenerationPolicy`], to notice if it changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPolicyFence {
	/// As [`GenerationPolicy::revision`].
	pub revision: u64,
	/// As [`GenerationPolicy::sha256`].
	pub sha256: String,
}
impl GenerationPolicy {
	/// Checks the limits and the form of the digest. It does not compute the digest
	/// again.
	///
	/// # Errors
	///
	/// Returns an error if a field is outside its range or the fields contradict each
	/// other.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.version == 1
				&& i64::try_from(self.revision).is_ok()
				&& (1..=4).contains(&self.resident_limit)
				&& (1..=128).contains(&self.metadata_limit)
				&& self.sha256.len() == 64
				&& self
					.sha256
					.bytes()
					.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
				&& if self.configured {
					self.revision > 0
				} else {
					self.revision == 0 && self.resident_limit == 4 && self.metadata_limit == 4
				},
			"invalid finite commander generation policy"
		);
		Ok(())
	}
	/// The revision and the digest of this policy.
	#[must_use]
	pub fn fence(&self) -> GenerationPolicyFence {
		GenerationPolicyFence {
			revision: self.revision,
			sha256: self.sha256.clone(),
		}
	}
}
/// How many generations a commander has, and how much space their checkpoints take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationUsage {
	/// All generations. The policy limits this by [`GenerationPolicy::metadata_limit`].
	pub total_metadata: u32,
	/// Those that are neither aborted nor have lost their checkpoint. The policy limits
	/// this by [`GenerationPolicy::resident_limit`].
	pub resident_generations: u32,
	/// Retired ones whose checkpoint was deleted by [`reclaim_generation_checkpoints`].
	pub pruned_checkpoints: u32,
	/// The size of all checkpoints in the database, in bytes.
	pub resident_payload_bytes: u64,
	/// Those that an operator gave up. `None` if
	/// [`setup_generation_abort`](crate::setup_generation_abort) was not done, so that
	/// there can be none.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub aborted_generations: Option<u32>,
}
/// The situation in which a change of the generations was planned.
///
/// A plan contains it. The database compares it when the plan is carried out, and refuses
/// if anything is different. So get a new plan if records were processed in the meantime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationFence {
	/// The authority, with the active generation.
	pub authority: ApiAuthority,
	/// The policy that applied.
	pub policy: GenerationPolicy,
	/// The last record in the active checkpoint, as a decimal number.
	pub active_through: String,
	/// The [prefix hash](crate::Locator::prefix_sha256) of that record.
	pub active_prefix_sha256: String,
	/// The SHA-256 of the active checkpoint, in lowercase hexadecimal.
	pub active_state_sha256: String,
}
/// What [`generation_lifecycle_status`] returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationLifecycleStatus {
	/// The present situation, for a [`GenerationPolicyRequest`].
	pub fence: GenerationFence,
	/// How many generations there are.
	pub usage: GenerationUsage,
}
/// New limits for the generations, for [`configure_generation_policy`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPolicyRequest {
	/// The version of this format. It must be 1.
	pub version: u32,
	/// The situation for which the limits were chosen. It comes from
	/// [`generation_lifecycle_status`].
	pub fence: GenerationFence,
	/// The new [`GenerationPolicy::resident_limit`].
	pub resident_limit: u32,
	/// The new [`GenerationPolicy::metadata_limit`].
	pub metadata_limit: u32,
}
/// A retired generation whose checkpoint a plan deletes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationReclaimCandidate {
	/// The ID of the generation.
	pub generation_id: Uuid,
	/// The version of the parser that it was created for.
	pub parser_version: u32,
	/// The version of the reducer that it was created for.
	pub reducer_version: u32,
	/// The last record in its checkpoint, as a decimal number.
	pub processed_through: String,
	/// The [prefix hash](crate::Locator::prefix_sha256) of that record.
	pub prefix_sha256: String,
	/// The SHA-256 of the checkpoint, in lowercase hexadecimal.
	pub state_sha256: String,
	/// The size of the checkpoint in bytes, which is what deleting it frees.
	pub payload_bytes: u32,
}
/// Which checkpoints to delete, as [`plan_generation_reclaim`] found them.
///
/// Look at its `candidates`, then give it to [`reclaim_generation_checkpoints`]
/// unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationReclaimPlan {
	/// The version of this format. Always 1.
	pub version: u32,
	/// The situation in which the plan was made.
	pub fence: GenerationFence,
	/// One to three generations.
	pub candidates: Vec<GenerationReclaimCandidate>,
	/// A digest of the plan, in lowercase hexadecimal. The database computes it, and
	/// refuses a plan that was changed.
	pub sha256: String,
}
pub(crate) fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl GenerationFence {
	/// Checks that the fields have valid values. It does not ask the database whether
	/// they are still true.
	///
	/// # Errors
	///
	/// Returns an error if a field is not valid.
	pub fn validate(&self) -> Result<()> {
		self.policy.validate()?;
		ensure!(
			self.authority.version == 1
				&& !self.authority.profile_id.is_nil()
				&& !self.authority.authority_id.is_nil()
				&& !self.authority.generation_id.is_nil()
				&& self.active_through.parse::<u64>()?.to_string() == self.active_through
				&& digest(&self.active_prefix_sha256)
				&& digest(&self.active_state_sha256),
			"invalid generation authority/checkpoint fence"
		);
		Ok(())
	}
}
impl GenerationReclaimPlan {
	/// Checks that the fields have valid values. It does not ask the database whether
	/// they are still true, and does not compute the digest again.
	///
	/// # Errors
	///
	/// Returns an error if a field is not valid, if there are no or more than three
	/// generations, or if one is named twice.
	pub fn validate(&self) -> Result<()> {
		self.fence.validate()?;
		let ids = self
			.candidates
			.iter()
			.map(|c| c.generation_id)
			.collect::<Vec<_>>();
		candidate_ids(&ids)?;
		ensure!(
			self.version == 1
				&& digest(&self.sha256)
				&& self.candidates.iter().all(|c| !c.generation_id.is_nil()
					&& (1..=65535).contains(&c.parser_version)
					&& (1..=65535).contains(&c.reducer_version)
					&& c.processed_through
						.parse::<u64>()
						.is_ok_and(|n| n.to_string() == c.processed_through)
					&& digest(&c.prefix_sha256)
					&& digest(&c.state_sha256)
					&& (2..=1_048_576).contains(&c.payload_bytes)),
			"invalid bounded generation reclamation plan"
		);
		crate::online::bounded_json(self, 16384)?;
		Ok(())
	}
}
pub(crate) fn candidate_ids(ids: &[Uuid]) -> Result<()> {
	ensure!(
		!ids.is_empty()
			&& ids.len() <= 3
			&& ids.iter().all(|id| !id.is_nil())
			&& ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
		"one to three distinct generation candidates required"
	);
	Ok(())
}
pub(crate) async fn installed(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_commander.generation_policy') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}
/// Reads the policy for generations.
///
/// Before [`setup_generation_lifecycle`] this is the default one.
///
/// # Errors
///
/// Returns an error if the connection has a transaction open that `SQLx` did not begin,
/// or if the policy cannot be read.
pub async fn generation_policy(db: &mut PgConnection) -> Result<GenerationPolicy> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let result = async {
		crate::repository::lock(&mut tx).await?;
		let value: Value = if installed(&mut tx).await? {
			sqlx::query_scalar("SELECT edda_commander.generation_policy()")
				.fetch_one(&mut *tx)
				.await?
		} else {
			sqlx::query_scalar(
				"SELECT p.body||pg_catalog.jsonb_build_object('sha256',\
				pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(p.body::pg_catalog.text,\
				'UTF8')),'hex')) \
				FROM (SELECT pg_catalog.jsonb_build_object('version',1,'revision',0,\
				'configured',false,'resident_limit',4,'metadata_limit',4) AS body) p",
			)
			.fetch_one(&mut *tx)
			.await?
		};
		let policy: GenerationPolicy = serde_json::from_value(value)?;
		policy.validate()?;
		Ok::<_, anyhow::Error>(policy)
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
/// Counts the generations and the size of their checkpoints.
///
/// # Errors
///
/// Returns an error if the connection has a transaction open that `SQLx` did not begin,
/// or if the counts cannot be read or are beyond what any policy allows.
pub async fn generation_usage(db: &mut PgConnection) -> Result<GenerationUsage> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let result = async {
		crate::repository::lock(&mut tx).await?;
		let value: Value = if installed(&mut tx).await? {
			sqlx::query_scalar("SELECT edda_commander.generation_usage()")
				.fetch_one(&mut *tx)
				.await?
		} else {
			sqlx::query_scalar(
				"SELECT pg_catalog.jsonb_build_object('total_metadata',count(*),\
				'resident_generations',count(*),'pruned_checkpoints',0,'resident_payload_bytes',\
				coalesce(sum(pg_catalog.octet_length(c.state_bytes)),0)) \
				FROM edda_commander.generation g \
				LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id",
			)
			.fetch_one(&mut *tx)
			.await?
		};
		let usage: GenerationUsage = serde_json::from_value(value)?;
		ensure!(
			usage.total_metadata <= 128
				&& usage.resident_generations <= 4
				&& usage.pruned_checkpoints <= 128
				&& usage.aborted_generations.unwrap_or(0) <= 128
				&& usage.total_metadata
					== usage.resident_generations
						+ usage.pruned_checkpoints
						+ usage.aborted_generations.unwrap_or(0)
				&& usage.resident_payload_bytes <= 4_194_304,
			"generation inventory exceeds finite lifecycle bounds"
		);
		Ok::<_, anyhow::Error>(usage)
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
pub(crate) enum Action {
	Setup,
	SetupAbort,
	Status,
	Configure(GenerationPolicyRequest),
	Plan(Vec<Uuid>),
	Reclaim(GenerationReclaimPlan),
	PlanAbort(Vec<Uuid>),
	Abort(crate::GenerationAbortPlan),
}
async fn sql_port(db: &mut PgConnection, sql: &'static str, arg: Value) -> Result<Value> {
	let mut tx = db.begin().await?;
	let result = async {
		crate::repository::lock(&mut tx).await?;
		sqlx::query("SET LOCAL synchronous_commit=on")
			.execute(&mut *tx)
			.await?;
		Ok::<_, anyhow::Error>(
			sqlx::query_scalar(sql)
				.bind(arg)
				.fetch_one(&mut *tx)
				.await?,
		)
	}
	.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
async fn install(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	let result = async {
		crate::repository::lock(&mut tx).await?;
		sqlx::query("SET LOCAL synchronous_commit=on")
			.execute(&mut *tx)
			.await?;
		let prior: Option<String> = sqlx::query_scalar(
			"SELECT sha256 FROM edda_commander.schema_migration WHERE version=30",
		)
		.fetch_optional(&mut *tx)
		.await?;
		let hash = crate::repository::sha(MIGRATION);
		if let Some(prior) = prior {
			ensure!(
				prior == hash,
				"checkpoint lifecycle migration checksum differs"
			);
		} else {
			sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
			sqlx::query("INSERT INTO edda_commander.schema_migration VALUES(30,$1)")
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
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}
pub(crate) async fn lifecycle(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	action: Action,
) -> Result<Value> {
	edd_pg_session::ensure_idle_connection(db).await?;
	limits.validate()?;
	crate::rebind::operator(db).await?;
	let (root, held) = crate::rebind::root_lock(path)?;
	let lock = WriterLock::try_acquire(db)
		.await?
		.context("another writer session prevents checkpoint lifecycle work")?;
	let result = async {
		let before = crate::verify_backup_archive(db, &root, &held, limits, None).await?;
		before.authority.verify_archive(&root, &held)?;
		if matches!(&action, Action::Setup) {
			crate::rebind::install_rebind_migration(db).await?;
			install(db).await?;
		}
		ensure!(
			installed(db).await?,
			"explicit generation lifecycle setup is required"
		);
		if matches!(&action, Action::PlanAbort(_) | Action::Abort(_)) {
			ensure!(
				crate::generation_abort::installed(db).await?,
				"explicit abandoned-build setup is required"
			);
		}
		match action {
			Action::Setup => Ok(serde_json::to_value(generation_policy(db).await?)?),
			Action::SetupAbort => {
				crate::generation_abort::install(db).await?;
				Ok(serde_json::to_value(generation_usage(db).await?)?)
			}
			Action::Status => {
				sql_port(
					db,
					"SELECT pg_catalog.jsonb_build_object('fence',edda_commander.generation_fence(),\
					'usage',edda_commander.generation_usage()) \
					WHERE $1::pg_catalog.jsonb IS NOT NULL",
					json!({}),
				)
				.await
			}
			Action::Configure(request) => {
				sql_port(
					db,
					"SELECT edda_commander.generation_configure($1)",
					serde_json::to_value(request)?,
				)
				.await
			}
			Action::Plan(ids) => {
				sql_port(db, "SELECT edda_commander.generation_plan($1)", json!(ids)).await
			}
			Action::Reclaim(plan) => {
				sql_port(
					db,
					"SELECT edda_commander.generation_reclaim($1)",
					serde_json::to_value(plan)?,
				)
				.await
			}
			Action::PlanAbort(ids) => {
				sql_port(
					db,
					"SELECT edda_commander.generation_abort_plan($1)",
					json!(ids),
				)
				.await
			}
			Action::Abort(plan) => {
				sql_port(
					db,
					"SELECT edda_commander.generation_abort($1)",
					serde_json::to_value(plan)?,
				)
				.await
			}
		}
	}
	.await;
	lock.release(db, result).await
}
/// Prepares the database for limits on generations and for deleting checkpoints, and
/// returns the policy that applies.
///
/// Call it once, before [`generation_lifecycle_status`], [`configure_generation_policy`],
/// [`plan_generation_reclaim`] and [`reclaim_generation_checkpoints`]. Repeating it
/// changes nothing. It is an [audited operation](crate#audited-operations) on the archive
/// in `path`.
///
/// # Errors
///
/// Returns an error if a requirement of an audited operation is not met, or if the
/// database cannot be changed.
pub async fn setup_generation_lifecycle(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationPolicy> {
	let policy: GenerationPolicy =
		serde_json::from_value(lifecycle(db, path, limits, Action::Setup).await?)?;
	policy.validate()?;
	Ok(policy)
}
/// Reads how many generations there are, and the [`GenerationFence`] for a change of the
/// policy.
///
/// It is an [audited operation](crate#audited-operations) on the archive in `path`. To
/// read only the numbers, [`generation_usage`] is enough.
///
/// # Errors
///
/// Returns an error if a requirement of an audited operation is not met, or if
/// [`setup_generation_lifecycle`] was not done.
pub async fn generation_lifecycle_status(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<GenerationLifecycleStatus> {
	let status: GenerationLifecycleStatus =
		serde_json::from_value(lifecycle(db, path, limits, Action::Status).await?)?;
	status.fence.validate()?;
	Ok(status)
}
/// Changes how many generations there may be, and returns the new policy.
///
/// The limits cannot be lower than what is in use already. It is an [audited
/// operation](crate#audited-operations) on the archive in `path`.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - a requirement of an audited operation is not met, or [`setup_generation_lifecycle`]
///   was not done,
/// - a limit is out of range or below the present number,
/// - the situation is no longer the one in `request.fence`.
pub async fn configure_generation_policy(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	request: &GenerationPolicyRequest,
) -> Result<GenerationPolicy> {
	request.fence.validate()?;
	ensure!(
		request.version == 1
			&& (1..=4).contains(&request.resident_limit)
			&& (1..=128).contains(&request.metadata_limit),
		"invalid finite checkpoint policy request"
	);
	let policy: GenerationPolicy = serde_json::from_value(
		lifecycle(db, path, limits, Action::Configure(request.clone())).await?,
	)?;
	policy.validate()?;
	Ok(policy)
}
/// Plans to delete the checkpoints of some retired generations. It deletes nothing yet.
///
/// `ids` has one to three generations. They must be retired and still have a checkpoint,
/// and must not be part of the rebind or parser upgrade that led to the present
/// authority. It is an [audited operation](crate#audited-operations) on the archive in
/// `path`.
///
/// # Errors
///
/// Returns an error if a generation does not qualify, if [`setup_generation_lifecycle`]
/// was not done, or if a requirement of an audited operation is not met.
pub async fn plan_generation_reclaim(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	ids: &[Uuid],
) -> Result<GenerationReclaimPlan> {
	candidate_ids(ids)?;
	let plan: GenerationReclaimPlan =
		serde_json::from_value(lifecycle(db, path, limits, Action::Plan(ids.to_vec())).await?)?;
	plan.validate()?;
	Ok(plan)
}
/// Deletes the checkpoints of a plan.
///
/// The generations themselves stay on record with their digests. The state could be
/// computed again from the archive, in a new generation. It is an [audited
/// operation](crate#audited-operations) on the archive in `path`.
///
/// The result is a JSON report. Its `status` is `reclaimed`, or `coalesced` if the same
/// plan was carried out before.
///
/// # Errors
///
/// Returns an error if the plan is invalid or the situation is no longer the one in its
/// fence, or if a requirement of an audited operation is not met.
pub async fn reclaim_generation_checkpoints(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationReclaimPlan,
) -> Result<Value> {
	plan.validate()?;
	lifecycle(db, path, limits, Action::Reclaim(plan.clone())).await
}
