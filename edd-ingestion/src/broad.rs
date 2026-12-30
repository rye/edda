//! Operator-only bounded source progress, atomically composed with catalog merges.
use crate::{AcquisitionReservation, digest, lock};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Limits {
	pub max_records: u64,
	pub max_input_bytes: u64,
	pub max_record_bytes: u64,
	pub chunk_records: u64,
	pub chunk_bytes: u64,
	pub max_detail_systems: u64,
	pub max_detail_bodies: u64,
	pub max_detail_bytes: u64,
}
impl Default for Limits {
	fn default() -> Self {
		Self {
			max_records: 262_144,
			max_input_bytes: 64 * 1024 * 1024,
			max_record_bytes: 16 * 1024 * 1024,
			chunk_records: 32,
			chunk_bytes: 1024 * 1024,
			max_detail_systems: 4096,
			max_detail_bodies: 100_000,
			max_detail_bytes: 64 * 1024 * 1024,
		}
	}
}
impl Limits {
	/// # Errors
	/// Returns an error if input, chunk, or detail limits exceed the supported ranges.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			(1..=262_144).contains(&self.max_records)
				&& (1..=1_073_741_824).contains(&self.max_input_bytes)
				&& (1..=16 * 1024 * 1024).contains(&self.max_record_bytes),
			"invalid bounded broad input limits"
		);
		ensure!(
			(1..=64).contains(&self.chunk_records)
				&& (1024..=4 * 1024 * 1024).contains(&self.chunk_bytes)
				&& (1..=262_144).contains(&self.max_detail_systems)
				&& (1..=1_000_000).contains(&self.max_detail_bodies)
				&& (1..=67_108_864).contains(&self.max_detail_bytes),
			"invalid bounded broad chunk/detail limits"
		);
		Ok(())
	}
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
	pub schema_version: u32,
	pub selection: Value,
	pub limits: Limits,
	pub resource_policy_revision: i64,
}
impl Plan {
	/// # Errors
	/// Returns an error if limits, plan versions, resource policy revision, or selection
	/// encoding are invalid.
	pub fn validate(&self) -> Result<()> {
		self.limits.validate()?;
		ensure!(
			self.schema_version == 1
				&& self.resource_policy_revision > 0
				&& self.selection["schema_version"] == 1
				&& self.selection.is_object()
				&& serde_json::to_vec(self)?.len() <= 524_288,
			"invalid bounded frozen broad plan"
		);
		Ok(())
	}
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Progress {
	pub committed_records: u64,
	pub committed_chunks: u64,
	pub prefix_sha256: String,
	pub admitted_systems: u64,
	pub admitted_bodies: u64,
	pub admitted_bytes: u64,
	pub deferred_systems: u64,
}
impl Default for Progress {
	fn default() -> Self {
		Self {
			committed_records: 0,
			committed_chunks: 0,
			prefix_sha256: digest(b""),
			admitted_systems: 0,
			admitted_bodies: 0,
			admitted_bytes: 0,
			deferred_systems: 0,
		}
	}
}
/// What became of a [`Run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum RunState {
	Running,
	/// It can be resumed.
	Failed,
	/// The source was read and verified to its end.
	Complete,
}
#[derive(Debug, Clone)]
pub struct Run {
	pub id: Uuid,
	pub artifact_sha256: String,
	pub revision: u32,
	pub plan: Plan,
	pub plan_sha256: String,
	pub restore_review_required: bool,
	pub resume_resource_policy_revision: Option<i64>,
	pub execution_token: Uuid,
	/// Every resume and restore of the run raises this number, so an older process
	/// can no longer commit chunks.
	pub fence: i64,
	pub state: RunState,
	pub progress: Progress,
}
fn from_row(row: &sqlx::postgres::PgRow) -> Result<Run> {
	let plan: Plan = serde_json::from_value(row.get("frozen_plan"))?;
	plan.validate()?;
	ensure!(
		row.get::<String, _>("actual_plan_hash") == row.get::<String, _>("plan_sha256"),
		"frozen scan plan checksum differs"
	);
	Ok(Run {
		id: row.get::<String, _>("run_id_text").parse()?,
		artifact_sha256: row.get("artifact_sha256"),
		revision: u32::try_from(row.get::<i32, _>("normalizer_revision"))?,
		plan,
		plan_sha256: row.get("plan_sha256"),
		restore_review_required: row.try_get("restore_review_required")?,
		resume_resource_policy_revision: row.try_get("resume_resource_policy_revision")?,
		execution_token: row.get::<String, _>("execution_text").parse()?,
		fence: row.get("fence"),
		state: row.try_get("state")?,
		progress: Progress {
			committed_records: u64::try_from(row.get::<i64, _>("committed_records"))?,
			committed_chunks: u64::try_from(row.get::<i64, _>("committed_chunks"))?,
			prefix_sha256: row.get("prefix_sha256"),
			admitted_systems: u64::try_from(row.get::<i64, _>("admitted_systems"))?,
			admitted_bodies: u64::try_from(row.get::<i64, _>("admitted_bodies"))?,
			admitted_bytes: u64::try_from(row.get::<i64, _>("admitted_bytes"))?,
			deferred_systems: u64::try_from(row.get::<i64, _>("deferred_systems"))?,
		},
	})
}
const ROW: &str = "SELECT *,id::text AS run_id_text,execution_token::text AS execution_text,encode(sha256(convert_to(frozen_plan::text,'UTF8')),'hex') AS actual_plan_hash FROM edda_ingestion.broad_scan_run WHERE id=$1::text::uuid";
/// # Errors
/// Returns an error if the run is absent, unreadable, or its stored plan fails validation.
pub async fn read(db: &mut PgConnection, id: Uuid) -> Result<Run> {
	from_row(&sqlx::query(ROW).bind(id.to_string()).fetch_one(db).await?)
}
/// # Errors
/// Returns an error for an invalid artifact, plan, reservation, or resume state, or on
/// database failure.
pub async fn begin(
	db: &mut PgConnection,
	artifact: &str,
	revision: u32,
	plan: Option<&Plan>,
	resume: Option<Uuid>,
	guard: &AcquisitionReservation,
) -> Result<Run> {
	ensure!(
		artifact.len() == 64
			&& artifact.bytes().all(|b| b.is_ascii_hexdigit())
			&& (1..=65535).contains(&revision),
		"invalid broad immutable artifact identity"
	);
	let artifact = artifact.to_ascii_lowercase();
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	crate::validate_acquisition(&mut tx, guard).await?;
	let id = if let Some(id) = resume {
		let previous = from_row(
			&sqlx::query(sqlx::AssertSqlSafe(format!("{ROW} FOR UPDATE")))
				.bind(id.to_string())
				.fetch_one(&mut *tx)
				.await?,
		)?;
		ensure!(
			!previous.restore_review_required,
			"restored broad scan requires explicit target-host review before resume"
		);
		ensure!(
			previous
				.resume_resource_policy_revision
				.unwrap_or(previous.plan.resource_policy_revision)
				== guard.policy_revision(),
			"resume resource policy differs from frozen scan budget"
		);
		ensure!(
			previous.state != RunState::Complete
				&& previous.artifact_sha256 == artifact
				&& previous.revision == revision,
			"resume requires the same unfinished artifact/parser generation"
		);
		let held: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM edda_ingestion.resource_reservation WHERE id=$1::text::uuid)",
		)
		.bind(previous.execution_token.to_string())
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			!held,
			"review and release the prior scan reservation before resuming"
		);
		sqlx::query("UPDATE edda_ingestion.broad_scan_run SET execution_token=$2::text::uuid,fence=fence+1,state='running',reason='resumed_from_zero',updated_at=clock_timestamp() WHERE id=$1::text::uuid").bind(id.to_string()).bind(guard.id().to_string()).execute(&mut *tx).await?;
		id
	} else {
		let plan = plan.context("new broad scan requires frozen selection")?;
		plan.validate()?;
		ensure!(
			plan.resource_policy_revision == guard.policy_revision(),
			"broad plan resource policy differs from reservation"
		);
		let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.broad_scan_run")
			.fetch_one(&mut *tx)
			.await?;
		ensure!(count < 128, "bounded broad scan history capacity reached");
		let id = Uuid::new_v4();
		let raw = serde_json::to_value(plan)?;
		let plan_hash: String =
			sqlx::query_scalar("SELECT encode(sha256(convert_to(($1::jsonb)::text,'UTF8')),'hex')")
				.bind(&raw)
				.fetch_one(&mut *tx)
				.await?;
		sqlx::query("INSERT INTO edda_ingestion.broad_scan_run(id,artifact_sha256,normalizer_revision,frozen_plan,plan_sha256,execution_token,fence,state,reason,prefix_sha256) VALUES($1::text::uuid,$2,$3,$4,$5,$6::text::uuid,1,'running','frozen_plan',$7)").bind(id.to_string()).bind(&artifact).bind(i32::try_from(revision)?).bind(raw).bind(plan_hash).bind(guard.id().to_string()).bind(digest(b"")).execute(&mut *tx).await?;
		id
	};
	tx.commit().await?;
	read(db, id).await
}
#[derive(Debug)]
pub struct Chunk<'a> {
	pub identities: &'a Path,
	pub details: Option<&'a Path>,
	pub progress: &'a Progress,
}
fn check_progress(run: &Run, next: &Progress) -> Result<()> {
	let old = &run.progress;
	let limits = &run.plan.limits;
	ensure!(
		next.committed_records > old.committed_records
			&& next.committed_records <= old.committed_records + limits.chunk_records
			&& next.committed_records <= limits.max_records
			&& next.committed_chunks == old.committed_chunks + 1,
		"invalid broad checkpoint progression"
	);
	ensure!(
		next.prefix_sha256.len() == 64
			&& next.prefix_sha256.bytes().all(|b| b.is_ascii_hexdigit())
			&& next.admitted_systems >= old.admitted_systems
			&& next.admitted_bodies >= old.admitted_bodies
			&& next.admitted_bytes >= old.admitted_bytes
			&& next.deferred_systems >= old.deferred_systems,
		"invalid broad prefix/counters"
	);
	ensure!(
		next.admitted_systems <= limits.max_detail_systems
			&& next.admitted_bodies <= limits.max_detail_bodies
			&& next.admitted_bytes <= limits.max_detail_bytes
			&& next
				.admitted_systems
				.checked_add(next.deferred_systems)
				.is_some_and(|systems| systems <= next.committed_records),
		"broad detail admission exceeds frozen budget"
	);
	Ok(())
}

#[cfg(test)]
#[test]
fn broad_progress_rejects_overflowing_deferred_count() {
	let run = Run {
		id: Uuid::nil(),
		artifact_sha256: digest(b"artifact"),
		revision: 1,
		plan: Plan {
			schema_version: 1,
			selection: json!({"schema_version": 1}),
			limits: Limits::default(),
			resource_policy_revision: 1,
		},
		plan_sha256: digest(b"plan"),
		restore_review_required: false,
		resume_resource_policy_revision: None,
		execution_token: Uuid::nil(),
		fence: 1,
		state: RunState::Running,
		progress: Progress::default(),
	};
	let mut next = Progress {
		committed_records: 2,
		committed_chunks: 1,
		admitted_systems: 1,
		deferred_systems: 1,
		..Progress::default()
	};
	check_progress(&run, &next).unwrap();
	next.deferred_systems = u64::MAX;
	assert_eq!(
		check_progress(&run, &next).unwrap_err().to_string(),
		"broad detail admission exceeds frozen budget"
	);
}

/// # Errors
/// Returns an error if the checkpoint, resource observation, acquisition fence, or catalog
/// transaction fails.
pub async fn commit_chunk(
	db: &mut PgConnection,
	run: &mut Run,
	guard: &AcquisitionReservation,
	chunk: Chunk<'_>,
) -> Result<()> {
	check_progress(run, chunk.progress)?;
	// This committed invalidation/measurement MUST be outside merge/checkpoint
	// TX. A failed observation cannot roll back into an older usable sample.
	let observation = crate::observe_resources(db).await?;
	ensure!(observation.allowed, "broad resource observation refused");
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let current = from_row(
		&sqlx::query(sqlx::AssertSqlSafe(format!("{ROW} FOR UPDATE")))
			.bind(run.id.to_string())
			.fetch_one(&mut *tx)
			.await?,
	)?;
	ensure!(
		current.state == RunState::Running
			&& current.execution_token == guard.id()
			&& current.fence == run.fence
			&& current.progress == run.progress,
		"broad scan execution/checkpoint changed"
	);
	edd_catalog::load_broad_chunk(
		&mut tx,
		chunk.identities,
		edd_catalog::BroadChunkKind::Identities,
		&run.artifact_sha256,
	)
	.await?;
	if let Some(details) = chunk.details {
		edd_catalog::load_broad_chunk(
			&mut tx,
			details,
			edd_catalog::BroadChunkKind::Details,
			&run.artifact_sha256,
		)
		.await?;
	}
	let p = chunk.progress;
	sqlx::query("UPDATE edda_ingestion.broad_scan_run SET committed_records=$2,identity_records=$2,committed_chunks=$3,prefix_sha256=$4,admitted_systems=$5,admitted_bodies=$6,admitted_bytes=$7,deferred_systems=$8,reason='partial_committed_prefix',updated_at=clock_timestamp() WHERE id=$1::text::uuid").bind(run.id.to_string()).bind(i64::try_from(p.committed_records)?).bind(i64::try_from(p.committed_chunks)?).bind(&p.prefix_sha256).bind(i64::try_from(p.admitted_systems)?).bind(i64::try_from(p.admitted_bodies)?).bind(i64::try_from(p.admitted_bytes)?).bind(i64::try_from(p.deferred_systems)?).execute(&mut *tx).await?;
	crate::validate_acquisition(&mut tx, guard).await?;
	tx.commit().await?;
	run.progress = p.clone();
	Ok(())
}
/// # Errors
/// Returns an error if verified bytes exceed the frozen budget, resource or fence checks
/// fail, or the database update fails.
pub async fn complete(
	db: &mut PgConnection,
	run: &mut Run,
	guard: &AcquisitionReservation,
	verified_source_bytes: u64,
) -> Result<()> {
	ensure!(
		verified_source_bytes <= run.plan.limits.max_input_bytes,
		"verified source exceeds frozen byte budget"
	);
	let observed = crate::observe_resources(db).await?;
	ensure!(
		observed.allowed,
		"broad completion resource observation refused"
	);
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let changed=sqlx::query("UPDATE edda_ingestion.broad_scan_run SET state='complete',verified_eof=true,source_bytes=$4,reason='verified_eof_partial_coverage',updated_at=clock_timestamp() WHERE id=$1::text::uuid AND execution_token=$2::text::uuid AND fence=$3 AND state='running' AND committed_records=$5").bind(run.id.to_string()).bind(guard.id().to_string()).bind(run.fence).bind(i64::try_from(verified_source_bytes)?).bind(i64::try_from(run.progress.committed_records)?).execute(&mut *tx).await?.rows_affected();
	ensure!(changed == 1, "broad completion lost its execution fence");
	crate::validate_acquisition(&mut tx, guard).await?;
	tx.commit().await?;
	run.state = RunState::Complete;
	Ok(())
}
/// # Errors
/// Returns an error if the reason code is invalid or the database update fails.
pub async fn fail(db: &mut PgConnection, run: &Run, reason: &str) -> Result<()> {
	crate::code(reason, 64)?;
	sqlx::query("UPDATE edda_ingestion.broad_scan_run SET state='failed',reason=$4,updated_at=clock_timestamp() WHERE id=$1::text::uuid AND execution_token=$2::text::uuid AND fence=$3 AND state='running'").bind(run.id.to_string()).bind(run.execution_token.to_string()).bind(run.fence).bind(reason).execute(db).await?;
	Ok(())
}
#[must_use]
pub fn report(run: &Run) -> Value {
	json!({"run_id":run.id.to_string(),"state":run.state,"verified_eof":run.state==RunState::Complete,"fence":run.fence,"artifact_sha256":run.artifact_sha256,"normalizer_revision":run.revision,"plan_sha256":run.plan_sha256,"restore_review_required":run.restore_review_required,"progress":run.progress,"limits":run.plan.limits,"resource_policy_revision":run.resume_resource_policy_revision.unwrap_or(run.plan.resource_policy_revision),"original_resource_policy_revision":run.plan.resource_policy_revision,"coverage":"partial","frozen_policy_revision":run.plan.selection["policy_revision"],"frozen_interest_revision":run.plan.selection["interest_revision"],"source_resume":"replay_from_zero_verified_prefix","retained_source_copy":false})
}
/// Legacy empty-state predicate. Stateful backups use `broad_restore`'s bounded
/// snapshot, quarantine and explicit target review instead.
///
/// # Errors
/// Returns an error if the database cannot check for active broad scan runs.
pub async fn backup_quiescent(db: &mut PgConnection) -> Result<bool> {
	let present: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('edda_ingestion.broad_scan_run') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	if !present {
		return Ok(true);
	}
	Ok(
		sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM edda_ingestion.broad_scan_run)")
			.fetch_one(db)
			.await?,
	)
}
