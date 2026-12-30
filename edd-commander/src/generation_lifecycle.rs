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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPolicy {
	pub version: u32,
	pub revision: u64,
	pub configured: bool,
	pub resident_limit: u32,
	pub metadata_limit: u32,
	pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPolicyFence {
	pub revision: u64,
	pub sha256: String,
}
impl GenerationPolicy {
	/// Checks the limits of the policy, and that its checksum is well-formed.
	///
	/// # Errors
	///
	/// Returns an error if a limit, the revision or the form of the checksum is invalid.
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
	#[must_use]
	pub fn fence(&self) -> GenerationPolicyFence {
		GenerationPolicyFence {
			revision: self.revision,
			sha256: self.sha256.clone(),
		}
	}
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationUsage {
	pub total_metadata: u32,
	pub resident_generations: u32,
	pub pruned_checkpoints: u32,
	pub resident_payload_bytes: u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub aborted_generations: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationFence {
	pub authority: ApiAuthority,
	pub policy: GenerationPolicy,
	pub active_through: String,
	pub active_prefix_sha256: String,
	pub active_state_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationLifecycleStatus {
	pub fence: GenerationFence,
	pub usage: GenerationUsage,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPolicyRequest {
	pub version: u32,
	pub fence: GenerationFence,
	pub resident_limit: u32,
	pub metadata_limit: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationReclaimCandidate {
	pub generation_id: Uuid,
	pub parser_version: u32,
	pub reducer_version: u32,
	pub processed_through: String,
	pub prefix_sha256: String,
	pub state_sha256: String,
	pub payload_bytes: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationReclaimPlan {
	pub version: u32,
	pub fence: GenerationFence,
	pub candidates: Vec<GenerationReclaimCandidate>,
	pub sha256: String,
}
pub(crate) fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl GenerationFence {
	/// Checks the policy, the authority and the checkpoint that the fence names.
	///
	/// # Errors
	///
	/// Returns an error if the policy, the authority or the checkpoint is invalid.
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
	/// Checks the fence and the candidates of the plan.
	///
	/// # Errors
	///
	/// Returns an error if the fence, a candidate or the checksum is invalid.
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
/// Reads the policy for generations, or the default one before the setup.
///
/// # Errors
///
/// Returns an error if the database cannot supply valid generation policy or inventory
/// evidence.
pub async fn generation_policy(db: &mut PgConnection) -> Result<GenerationPolicy> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let result=async {
        crate::repository::lock(&mut tx).await?;
        let value:Value=if installed(&mut tx).await?{sqlx::query_scalar("SELECT edda_commander.generation_policy()").fetch_one(&mut *tx).await?}
        else{sqlx::query_scalar("SELECT p.body||pg_catalog.jsonb_build_object('sha256',pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(p.body::pg_catalog.text,'UTF8')),'hex')) FROM (SELECT pg_catalog.jsonb_build_object('version',1,'revision',0,'configured',false,'resident_limit',4,'metadata_limit',4) AS body) p").fetch_one(&mut *tx).await?};
        let policy:GenerationPolicy=serde_json::from_value(value)?;policy.validate()?;Ok::<_,anyhow::Error>(policy)
    }.await;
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
/// Counts the generations and what their checkpoints take.
///
/// # Errors
///
/// Returns an error if the database cannot supply valid generation policy or inventory
/// evidence.
pub async fn generation_usage(db: &mut PgConnection) -> Result<GenerationUsage> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let result=async {
        crate::repository::lock(&mut tx).await?;
        let value:Value=if installed(&mut tx).await?{sqlx::query_scalar("SELECT edda_commander.generation_usage()").fetch_one(&mut *tx).await?}
        else{sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('total_metadata',count(*),'resident_generations',count(*),'pruned_checkpoints',0,'resident_payload_bytes',coalesce(sum(pg_catalog.octet_length(c.state_bytes)),0)) FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id").fetch_one(&mut *tx).await?};
        let usage:GenerationUsage=serde_json::from_value(value)?;ensure!(usage.total_metadata<=128&&usage.resident_generations<=4&&usage.pruned_checkpoints<=128&&usage.aborted_generations.unwrap_or(0)<=128&&usage.total_metadata==usage.resident_generations+usage.pruned_checkpoints+usage.aborted_generations.unwrap_or(0)&&usage.resident_payload_bytes<=4_194_304,"generation inventory exceeds finite lifecycle bounds");Ok::<_,anyhow::Error>(usage)
    }.await;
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
	let result=async {
        let before=crate::verify_backup_archive(db,&root,&held,limits,None).await?;
        before.authority.verify_archive(&root,&held)?;
        if matches!(&action,Action::Setup){crate::rebind::install_rebind_migration(db).await?;install(db).await?;}
        ensure!(installed(db).await?,"explicit generation lifecycle setup is required");
        if matches!(&action,Action::PlanAbort(_)|Action::Abort(_)){ensure!(crate::generation_abort::installed(db).await?,"explicit abandoned-build setup is required");}
        match action {
            Action::Setup=>Ok(serde_json::to_value(generation_policy(db).await?)?),
            Action::SetupAbort=>{crate::generation_abort::install(db).await?;Ok(serde_json::to_value(generation_usage(db).await?)?)},
            Action::Status=>sql_port(db,"SELECT pg_catalog.jsonb_build_object('fence',edda_commander.generation_fence(),'usage',edda_commander.generation_usage()) WHERE $1::pg_catalog.jsonb IS NOT NULL",json!({})).await,
            Action::Configure(request)=>sql_port(db,"SELECT edda_commander.generation_configure($1)",serde_json::to_value(request)?).await,
            Action::Plan(ids)=>sql_port(db,"SELECT edda_commander.generation_plan($1)",json!(ids)).await,
            Action::Reclaim(plan)=>sql_port(db,"SELECT edda_commander.generation_reclaim($1)",serde_json::to_value(plan)?).await,
            Action::PlanAbort(ids)=>sql_port(db,"SELECT edda_commander.generation_abort_plan($1)",json!(ids)).await,
            Action::Abort(plan)=>sql_port(db,"SELECT edda_commander.generation_abort($1)",serde_json::to_value(plan)?).await,
        }
    }.await;
	lock.release(db, result).await
}
/// Data-owning ports. Runtime wrappers perform the required role/ACL preaudit.
///
/// # Errors
///
/// Returns an error if the limits are invalid, another writer session is active, the
/// archive or the database fails its audit, or the lifecycle of generations cannot be
/// installed.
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
/// Reads the fence for a change of the generations, and how much is in use.
///
/// # Errors
///
/// Returns an error if the database cannot supply valid generation policy or inventory
/// evidence.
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
/// Changes how many generations, and how many with a saved state, may exist.
///
/// # Errors
///
/// Returns an error if the policy is invalid or the database rejects its revision or
/// configuration.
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
/// Plans to delete the saved checkpoint states of some generations, without changing them.
///
/// # Errors
///
/// Returns an error if the supplied generation or expected state is invalid, or the database
/// cannot create the plan.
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
/// Deletes the saved states of a plan's checkpoints, but keeps their checksums on record.
///
/// # Errors
///
/// Returns an error if the operation or its fence is invalid, or the database refuses the
/// requested generation change.
pub async fn reclaim_generation_checkpoints(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &GenerationReclaimPlan,
) -> Result<Value> {
	plan.validate()?;
	lifecycle(db, path, limits, Action::Reclaim(plan.clone())).await
}
