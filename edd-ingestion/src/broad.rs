//! Runs over one Spansh file, which can go on after an interruption.
//!
//! The file can have up to 1 GiB on disk and 262,144 systems. So this is not for the dump of
//! the whole galaxy, but for smaller ones. See [`Limits`].
//!
//! A *run* reads a file of systems from the start to the end. It adds the identity of each
//! system to the catalog: its name, address and position. For the systems that its
//! *selection* chooses, it adds the *detail* too: the bodies and their materials. This module
//! keeps the plan and the progress of the runs in the database, and commits their parts. The
//! program that reads the file is `eddington broad-scan` in `edd-importer`.
//!
//! # The course of a run
//!
//! 1. Reserve room with [`begin_acquisition`](crate::begin_acquisition), and fix a [`Plan`].
//! 2. [`begin`] starts the run, or resumes an earlier one.
//! 3. [`commit_chunk`] merges up to 64 records at a time. Their facts and the new
//!    [`Progress`] are one transaction.
//! 4. [`complete`] ends the run when the file was read and verified to its end, or [`fail`]
//!    when something went wrong.
//! 5. Release the reservation with [`finish_acquisition`](crate::finish_acquisition).
//!
//! # Going on after an interruption
//!
//! There is no way to jump into the middle of a compressed file. A resumed run reads the file
//! from the start again, and doesn't merge the first [`Progress::committed_records`] a second
//! time. The caller has to compute [`Progress::prefix_sha256`] over them again and compare
//! it, so that the run can't go on with another file.
//!
//! A complete run doesn't mean that the catalog has all detail of the selection. Systems that
//! went over a limit are only counted, as [`Progress::deferred_systems`].
use crate::{AcquisitionReservation, digest, lock};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::path::Path;
use uuid::Uuid;

/// What a run may read and merge at most.
///
/// The defaults are for a file of up to 64 MiB. [`validate`](Self::validate) checks the
/// ranges.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Limits {
	/// The most systems that the file may have, 1 to 262,144, which is the default.
	///
	/// It is not a way to read only a part: `edd-importer` fails a run whose file has more.
	pub max_records: u64,
	/// The size limit of the file as it is on disk, usually compressed, in bytes: up to 1
	/// GiB. The default is 64 MiB.
	pub max_input_bytes: u64,
	/// The size limit of one decompressed record in bytes: up to 16 MiB, which is the
	/// default.
	pub max_record_bytes: u64,
	/// The most records that are merged in one transaction: 1 to 64. The default is 32.
	pub chunk_records: u64,
	/// The size limit of the normalized records of one chunk in bytes: 1 KiB to 4 MiB. The
	/// default is 1 MiB.
	pub chunk_bytes: u64,
	/// How many systems may get detail in the whole run: 1 to 262,144. The default is 4,096.
	pub max_detail_systems: u64,
	/// How many bodies may be added in the whole run: 1 to 1,000,000. The default is 100,000.
	pub max_detail_bodies: u64,
	/// The size limit of the normalized detail of the whole run in bytes: up to 64 MiB, which
	/// is the default.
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
	/// Checks that each limit is in its range.
	///
	/// # Errors
	///
	/// Returns an error if one is not.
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
/// What a run will do. It is fixed when the run begins.
///
/// A resumed run keeps its plan, even if the policies that it was made from have changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
	/// The version of this structure: 1.
	pub schema_version: u32,
	/// The rule for which systems get detail, as a JSON object with `schema_version` 1.
	///
	/// `edd-importer` stores a `FrozenScanSelection` of `edd-cache` here. This crate checks
	/// only the version, and the size of the whole plan.
	pub selection: Value,
	/// The limits of the run.
	pub limits: Limits,
	/// The revision of the [`ResourcePolicy`](crate::ResourcePolicy) that the reservation is
	/// under.
	pub resource_policy_revision: i64,
}
impl Plan {
	/// Checks the limits, the versions and the size of the plan.
	///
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
/// How far a run is. The counters are from the start of the run, and include earlier
/// attempts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Progress {
	/// How many records of the file have been merged, from the first one on.
	pub committed_records: u64,
	/// How many chunks have been merged.
	pub committed_chunks: u64,
	/// A checksum over these records, in hexadecimal. With it a resumed run proves that it
	/// reads the same file.
	///
	/// This crate only stores it. `edd-importer` computes the SHA-256 over the normalized
	/// records with their bodies, each as JSON and a line feed. At the start of a run it is
	/// that of no bytes.
	pub prefix_sha256: String,
	/// How many systems got detail.
	pub admitted_systems: u64,
	/// How many bodies came with it.
	pub admitted_bodies: u64,
	/// The size of the normalized detail in bytes.
	pub admitted_bytes: u64,
	/// How many systems were chosen, but got no detail because of a limit.
	///
	/// Their identity is in the catalog like that of the others.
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
	/// The run has begun and not ended. It can also be the state of a run whose program has
	/// crashed.
	Running,
	/// The run ended early. It can be resumed.
	Failed,
	/// The file was read and verified to its end.
	Complete,
}
/// A run as the database has it.
#[derive(Debug, Clone)]
pub struct Run {
	/// The ID of the run.
	pub id: Uuid,
	/// The SHA-256 of the file as it is on disk, in lowercase hexadecimal.
	pub artifact_sha256: String,
	/// The revision of the normalizer that reads the records. A run can be resumed only with
	/// the same one.
	pub revision: u32,
	/// What the run will do.
	pub plan: Plan,
	/// The checksum of the plan, as the database computed it from its copy.
	pub plan_sha256: String,
	/// Whether somebody has to approve the run before it can go on, because the database was
	/// restored from a backup.
	///
	/// See [`review_restored`](crate::broad_restore::review_restored).
	pub restore_review_required: bool,
	/// The revision of the resource policy that was approved in that review.
	///
	/// It then counts instead of [`Plan::resource_policy_revision`]. `None` if there was no
	/// such review, or it is still to come.
	pub resume_resource_policy_revision: Option<i64>,
	/// Which attempt the run belongs to: the ID of its [`AcquisitionReservation`].
	///
	/// After a restore it is a random ID that no reservation has.
	pub execution_token: Uuid,
	/// The number of the attempt.
	///
	/// Each resume, restore and review raises it, so an older process can no longer commit
	/// chunks.
	pub fence: i64,
	/// What became of the run.
	pub state: RunState,
	/// How far the run is.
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
const ROW: &str = "SELECT *,id::text AS run_id_text,execution_token::text AS execution_text,\
	encode(sha256(convert_to(frozen_plan::text,'UTF8')),'hex') AS actual_plan_hash \
	FROM edda_ingestion.broad_scan_run WHERE id=$1::text::uuid";
/// Reads a run and its progress.
///
/// # Errors
///
/// Returns an error if there is no such run, its plan is not valid or has been changed, or
/// the database fails.
pub async fn read(db: &mut PgConnection, id: Uuid) -> Result<Run> {
	from_row(&sqlx::query(ROW).bind(id.to_string()).fetch_one(db).await?)
}
/// Starts a run with a plan, or resumes one that is not complete.
///
/// `artifact` is the SHA-256 of the Spansh file, and `revision` that of the normalizer. A new run
/// needs `plan`. To resume one, give its ID as `resume`, and the plan is ignored. The run
/// then belongs to the reservation `guard`. The login needs the rights of the database owner.
///
/// # Errors
///
/// Returns an error if the values or the reservation are not valid, there are already 128
/// runs, or the database fails. See [the limits](crate#limits-that-count-finished-work) for
/// how to make room. A run can't be resumed if, for example:
///
/// - it is complete, or has another file or normalizer,
/// - the reservation of its last attempt was not released,
/// - the reservation is under another revision of the resource policy,
/// - the database was restored, and nobody has reviewed the run.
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
			"SELECT EXISTS(SELECT 1 FROM edda_ingestion.resource_reservation WHERE \
			id=$1::text::uuid)",
		)
		.bind(previous.execution_token.to_string())
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			!held,
			"review and release the prior scan reservation before resuming"
		);
		sqlx::query(
			"UPDATE edda_ingestion.broad_scan_run \
			SET execution_token=$2::text::uuid,fence=fence+1,state='running',\
			reason='resumed_from_zero',updated_at=clock_timestamp() \
			WHERE id=$1::text::uuid",
		)
		.bind(id.to_string())
		.bind(guard.id().to_string())
		.execute(&mut *tx)
		.await?;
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
		sqlx::query(
			"INSERT INTO edda_ingestion.broad_scan_run(id,artifact_sha256,\
			normalizer_revision,frozen_plan,plan_sha256,execution_token,fence,state,reason,\
			prefix_sha256) \
			VALUES($1::text::uuid,$2,$3,$4,$5,$6::text::uuid,1,'running','frozen_plan',$7)",
		)
		.bind(id.to_string())
		.bind(&artifact)
		.bind(i32::try_from(revision)?)
		.bind(raw)
		.bind(plan_hash)
		.bind(guard.id().to_string())
		.bind(digest(b""))
		.execute(&mut *tx)
		.await?;
		id
	};
	tx.commit().await?;
	read(db, id).await
}
/// The next part of a run.
///
/// `identities` and `details` are directories with a `manifest.json` and a `systems.jsonl`,
/// similar to a prepared source.
#[derive(Debug)]
pub struct Chunk<'a> {
	/// The directory with all systems of the chunk, without their bodies.
	pub identities: &'a Path,
	/// The directory with those systems that get detail. `None` if there is none in this
	/// chunk.
	pub details: Option<&'a Path>,
	/// The progress of the run after this chunk.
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

/// Merges the next chunk into the catalog, and saves the progress with it.
///
/// It first measures the disk with [`observe_resources`](crate::observe_resources). The
/// merge, the progress and a last check of the reservation are one transaction. On success it
/// updates `run`.
///
/// # Errors
///
/// Returns an error, and merges nothing, if the progress doesn't follow the last one or goes
/// over a limit, the resources or the reservation don't allow it, another attempt has taken
/// over the run, or the merge fails.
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
	sqlx::query(
		"UPDATE edda_ingestion.broad_scan_run \
		SET committed_records=$2,identity_records=$2,committed_chunks=$3,\
		prefix_sha256=$4,admitted_systems=$5,admitted_bodies=$6,admitted_bytes=$7,\
		deferred_systems=$8,reason='partial_committed_prefix',\
		updated_at=clock_timestamp() WHERE id=$1::text::uuid",
	)
	.bind(run.id.to_string())
	.bind(i64::try_from(p.committed_records)?)
	.bind(i64::try_from(p.committed_chunks)?)
	.bind(&p.prefix_sha256)
	.bind(i64::try_from(p.admitted_systems)?)
	.bind(i64::try_from(p.admitted_bodies)?)
	.bind(i64::try_from(p.admitted_bytes)?)
	.bind(i64::try_from(p.deferred_systems)?)
	.execute(&mut *tx)
	.await?;
	crate::validate_acquisition(&mut tx, guard).await?;
	tx.commit().await?;
	run.progress = p.clone();
	Ok(())
}
/// Marks a run as complete, once the caller has read and verified its file to the end.
///
/// `verified_source_bytes` is the size of the file on disk.
///
/// # Errors
///
/// Returns an error if the file is larger than the plan allows, the resources or the
/// reservation don't allow it, the run is no longer in the state that `run` says, or the
/// database fails.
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
	let changed = sqlx::query(
		"UPDATE edda_ingestion.broad_scan_run \
		SET state='complete',verified_eof=true,source_bytes=$4,\
		reason='verified_eof_partial_coverage',updated_at=clock_timestamp() \
		WHERE id=$1::text::uuid AND execution_token=$2::text::uuid \
		AND fence=$3 AND state='running' AND committed_records=$5",
	)
	.bind(run.id.to_string())
	.bind(guard.id().to_string())
	.bind(run.fence)
	.bind(i64::try_from(verified_source_bytes)?)
	.bind(i64::try_from(run.progress.committed_records)?)
	.execute(&mut *tx)
	.await?
	.rows_affected();
	ensure!(changed == 1, "broad completion lost its execution fence");
	crate::validate_acquisition(&mut tx, guard).await?;
	tx.commit().await?;
	run.state = RunState::Complete;
	Ok(())
}
/// Marks a run as failed, with a code for the reason. It can be resumed.
///
/// `reason` has up to 64 lowercase ASCII letters, digits and `_`. If another attempt has
/// taken over the run, or it has ended, nothing changes, and the function still returns `Ok`.
///
/// # Errors
///
/// Returns an error if the code is not allowed, or the database fails.
pub async fn fail(db: &mut PgConnection, run: &Run, reason: &str) -> Result<()> {
	crate::code(reason, 64)?;
	sqlx::query(
		"UPDATE edda_ingestion.broad_scan_run \
		SET state='failed',reason=$4,updated_at=clock_timestamp() \
		WHERE id=$1::text::uuid AND execution_token=$2::text::uuid \
		AND fence=$3 AND state='running'",
	)
	.bind(run.id.to_string())
	.bind(run.execution_token.to_string())
	.bind(run.fence)
	.bind(reason)
	.execute(db)
	.await?;
	Ok(())
}
/// A run as JSON for the operator: its state, progress, limits and versions.
///
/// It leaves out the selection, because that can show where a commander is. `coverage` is
/// `partial` even for a complete run.
#[must_use]
pub fn report(run: &Run) -> Value {
	json!({
		"run_id":run.id.to_string(),
		"state":run.state,
		"verified_eof":run.state==RunState::Complete,
		"fence":run.fence,
		"artifact_sha256":run.artifact_sha256,
		"normalizer_revision":run.revision,
		"plan_sha256":run.plan_sha256,
		"restore_review_required":run.restore_review_required,
		"progress":run.progress,
		"limits":run.plan.limits,
		"resource_policy_revision":run.resume_resource_policy_revision.unwrap_or(run.plan.resource_policy_revision),
		"original_resource_policy_revision":run.plan.resource_policy_revision,
		"coverage":"partial",
		"frozen_policy_revision":run.plan.selection["policy_revision"],
		"frozen_interest_revision":run.plan.selection["interest_revision"],
		"source_resume":"replay_from_zero_verified_prefix",
		"retained_source_copy":false
	})
}
