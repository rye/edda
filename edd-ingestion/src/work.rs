use crate::{
	code, lock,
	work_outcome::{CompletedWork, Enqueued, StoppedState, StoppedWork, WorkOutcome},
};
use anyhow::{Context, Result, ensure};
use edd_catalog::ExtractSelection;
use edd_domain::{DetailTier, SystemAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row, types::Json};
use std::{collections::BTreeSet, path::Path};

/// What a caller wants to have in the catalog, and what it may cost.
///
/// There is one job for each set of systems and tier. When a request meets an existing job,
/// the job takes the stricter value of each field, for example the higher revision and the
/// lower byte limit. If that is more than the job had to fulfill before, it starts over with
/// new attempts. It also starts over for another [`policy_version`](Self::policy_version),
/// and when a new request asks for a job that failed because all its
/// [interests](crate::enqueue_interest) had ended.
///
/// Otherwise the job stays as it is, also if it is complete or failed. Nothing is imported
/// again then.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
	/// The game addresses of 1 to 64 systems. A source has to have all of them.
	pub systems: BTreeSet<SystemAddress>,
	/// How much detail to merge. Lower tiers come with it.
	pub tier: DetailTier,
	/// From 0 to 100. Among the jobs that are ready, a worker takes the highest first.
	///
	/// [`enqueue_interest`](crate::enqueue_interest) ignores it, and has a priority of its
	/// own.
	pub priority: u32,
	/// Why somebody wants it: 1 to 16 short codes for the operator, such as
	/// `operator_request`.
	///
	/// Each has up to 64 ASCII letters, digits, `_`, `.` or `-`. A job collects the reasons
	/// of its requests, and refuses a request that would give it more than 16.
	pub reasons: BTreeSet<String>,
	/// The caller's name for the rules that it made the request by, in up to 128 of the same
	/// characters.
	///
	/// This crate only compares it. A different one starts the job over, so change it when
	/// old results are no longer good enough.
	pub policy_version: String,
	/// A counter of the caller, from 0. A higher one than the job has starts it over.
	///
	/// Raise it to have the same systems imported again, for example after a job has failed,
	/// or after the catalog has evicted their details. It has nothing to do with the
	/// generation of the catalog.
	pub required_generation: i64,
	/// The lowest normalizer revision that a source may have, from 1 to 65,535.
	///
	/// Each provider counts its own revisions, but this number applies to all of them. If more
	/// than one provider will do, use the lowest that you accept from any. See
	/// [`PreparedSource::normalizer_revision`](edd_prepared_source::PreparedSource::normalizer_revision).
	pub required_revision: u32,
	/// How recent the facts have to be, in RFC 3339. `None` accepts any age.
	///
	/// With a time, a source counts only if all its facts for the wanted systems and tier
	/// have a time, and none is older. A source with quarantined records doesn't count then.
	pub required_observed_after: Option<String>,
	/// How long the job may take from now, in seconds: 1 to 86,400, which is a day.
	///
	/// The job fails when the time is over, even if it only waited for a source. This is not
	/// the pause between attempts. For a job that exists it counts only if the job starts
	/// over.
	pub retry_seconds: u32,
	/// How often a worker may begin the job before it fails: 1 to 5. Waiting for a source is
	/// no attempt.
	pub max_attempts: u32,
	/// The size limit for the source in bytes, up to 64 MiB.
	///
	/// It counts the whole `systems.jsonl`, not only the wanted systems.
	pub max_bytes: u64,
	/// The most bodies that the whole source may have, up to 100,000.
	pub max_bodies: u64,
}
impl Request {
	/// Checks that each field is in its range. [`enqueue`] does it too.
	///
	/// # Errors
	///
	/// Returns an error for the first field that is not.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.systems.is_empty() && self.systems.len() <= 64,
			"work scope must contain 1..64 systems"
		);
		ensure!(
			self.priority <= 100 && !self.reasons.is_empty() && self.reasons.len() <= 16,
			"invalid work priority/reasons"
		);
		for reason in &self.reasons {
			code(reason, 64)?;
		}
		code(&self.policy_version, 128)?;
		ensure!(
			self.required_generation >= 0 && (1..=65535).contains(&self.required_revision),
			"invalid required generation/revision"
		);
		ensure!(
			(1..=86400).contains(&self.retry_seconds) && (1..=5).contains(&self.max_attempts),
			"work retry budget must be 1..86400 seconds and 1..5 attempts"
		);
		ensure!(
			(1..=64 * 1024 * 1024).contains(&self.max_bytes)
				&& (1..=100_000).contains(&self.max_bodies),
			"work exceeds finite byte/body budgets"
		);
		if let Some(t) = &self.required_observed_after {
			chrono::DateTime::parse_from_rfc3339(t).context("invalid required source freshness")?;
		}
		Ok(())
	}
}
/// The right of one worker to do one job for a limited time.
///
/// Hand it to [`finish`] or [`retry`]. It doesn't say when it ends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lease {
	/// The job.
	pub job_id: String,
	/// The number of this lease. It has to be the current one of the job.
	///
	/// Each claim, expiry and new start of the job raises that number, so `finish` and
	/// `retry` refuse a worker that holds an older lease.
	pub fence: i64,
	/// The name that the worker gave to [`claim`].
	pub worker_id: String,
	/// The source that was chosen for the job. See
	/// [`PreparedSource::id`](edd_prepared_source::PreparedSource::id).
	pub source_id: String,
}

/// Asks for systems, as a new job or as part of an existing one.
///
/// The request does not have to be possible yet: the job waits for a source. See [`Request`]
/// for what happens to an existing job.
///
/// # Errors
///
/// Returns an error if the request is not valid, there are already 8,192 jobs, the job has too
/// many reasons or attempts behind it, the admission of a restricted login is refused, or the
/// database fails. See [the limits](crate#limits-that-count-finished-work) for how to make
/// room.
pub async fn enqueue(db: &mut PgConnection, request: &Request) -> Result<Enqueued> {
	enqueue_inner(db, request, false).await
}
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
pub(crate) async fn enqueue_inner(
	db: &mut PgConnection,
	request: &Request,
	interest: bool,
) -> Result<Enqueued> {
	request.validate()?;
	let priority = i32::try_from(request.priority)?;
	let required_revision = i32::try_from(request.required_revision)?;
	let max_attempts = i32::try_from(request.max_attempts)?;
	let max_bytes = i64::try_from(request.max_bytes)?;
	let max_bodies = i64::try_from(request.max_bodies)?;
	let systems = request
		.systems
		.iter()
		.map(ToString::to_string)
		.collect::<Vec<_>>();
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let key: String = sqlx::query_scalar("SELECT edda_ingestion.work_key($1,$2)")
		.bind(&systems)
		.bind(request.tier.as_str())
		.fetch_one(&mut *tx)
		.await?;
	let prior = sqlx::query(
		"SELECT *,required_observed_after::text AS observed_after \
		FROM edda_ingestion.work WHERE request_key=$1 FOR UPDATE",
	)
	.bind(&key)
	.fetch_optional(&mut *tx)
	.await?;
	if let Some(prior) = prior {
		let id: String = prior.get("id");
		let mut reasons = prior
			.get::<Vec<String>, _>("reasons")
			.into_iter()
			.collect::<BTreeSet<_>>();
		reasons.extend(request.reasons.iter().cloned());
		ensure!(reasons.len() <= 16, "coalesced work exceeds reason budget");
		let stronger: bool = sqlx::query_scalar(
			"SELECT required_generation<$2 OR required_revision<$3 \
			OR ($4::text IS NOT NULL AND (required_observed_after IS NULL OR \
			required_observed_after<($4::text)::timestamptz)) \
			OR max_bytes>$5 OR max_bodies>$6 OR max_attempts>$7 \
			OR policy_version<>$8 \
			OR (interest_managed AND coalesce(last_error='interest_expired',false) AND NOT \
			$9) FROM edda_ingestion.work WHERE id=$1",
		)
		.bind(&id)
		.bind(request.required_generation)
		.bind(required_revision)
		.bind(&request.required_observed_after)
		.bind(max_bytes)
		.bind(max_bodies)
		.bind(max_attempts)
		.bind(&request.policy_version)
		.bind(interest)
		.fetch_one(&mut *tx)
		.await?;
		if stronger {
			let history: i64 =
				sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=$1")
					.bind(&id)
					.fetch_one(&mut *tx)
					.await?;
			ensure!(
				history < 128,
				"work attempt history capacity reached; operator cleanup required"
			);
		}
		if stronger && prior.get::<String, _>("state") == "leased" {
			sqlx::query(
				"UPDATE edda_ingestion.attempt \
				SET state='cancelled',finished_at=clock_timestamp(),\
				error_code='requirements_changed' WHERE job_id=$1 \
				AND fence=$2 AND state='running'",
			)
			.bind(&id)
			.bind(prior.get::<i64, _>("fence"))
			.execute(&mut *tx)
			.await?;
			edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
		}
		sqlx::query(
			"UPDATE edda_ingestion.work \
			SET priority=greatest(priority,$2),base_priority=CASE WHEN $13 THEN \
			base_priority ELSE greatest(base_priority,$2) END,\
			interest_managed=interest_managed \
			AND $13,reasons=$3,required_generation=greatest(required_generation,$4),\
			required_revision=greatest(required_revision,$5),\
			required_observed_after=greatest(required_observed_after,\
			($6::text)::timestamptz),policy_version=CASE WHEN $7 THEN $8 ELSE policy_version \
			END,state=CASE WHEN $7 THEN 'queued' ELSE state END,attempts=CASE WHEN $7 THEN 0 \
			ELSE attempts END,fence=fence+CASE WHEN $7 THEN 1 ELSE 0 END,worker_id=CASE WHEN \
			$7 THEN NULL ELSE worker_id END,lease_until=CASE WHEN $7 THEN NULL ELSE \
			lease_until END,available_at=CASE WHEN $7 THEN clock_timestamp() ELSE \
			available_at END,retry_deadline=CASE WHEN $7 THEN clock_timestamp()+($9::double \
			precision*interval '1 second') ELSE retry_deadline END,\
			max_bytes=least(max_bytes,$10),max_bodies=least(max_bodies,$11),\
			max_attempts=least(max_attempts,$12),receipt=CASE WHEN $7 THEN NULL ELSE receipt \
			END,last_error=CASE WHEN $7 THEN NULL ELSE last_error END,\
			updated_at=clock_timestamp() WHERE id=$1",
		)
		.bind(&id)
		.bind(priority)
		.bind(reasons.into_iter().collect::<Vec<_>>())
		.bind(request.required_generation)
		.bind(required_revision)
		.bind(&request.required_observed_after)
		.bind(stronger)
		.bind(&request.policy_version)
		.bind(f64::from(request.retry_seconds))
		.bind(max_bytes)
		.bind(max_bodies)
		.bind(max_attempts)
		.bind(interest)
		.execute(&mut *tx)
		.await?;
		tx.commit().await?;
		return Ok(Enqueued::Coalesced {
			job_id: id,
			reopened: stronger,
		});
	}
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.work")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		count < 8192,
		"durable work history capacity reached; admission paused"
	);
	let id = uuid::Uuid::new_v4().to_string();
	sqlx::query(
		"INSERT INTO edda_ingestion.work(id,request_key,systems,tier,priority,reasons,\
		policy_version,required_generation,required_revision,required_observed_after,\
		state,max_attempts,retry_deadline,max_bytes,max_bodies,base_priority,\
		interest_managed) \
		VALUES($1,$2,($3::text[])::numeric[],$4,$5,$6,$7,$8,$9,($10::text)::timestamptz,\
		'queued',$11,clock_timestamp()+($12::double precision*interval '1 second'),$13,\
		$14,$5,$15)",
	)
	.bind(&id)
	.bind(key)
	.bind(systems)
	.bind(request.tier.as_str())
	.bind(priority)
	.bind(request.reasons.iter().collect::<Vec<_>>())
	.bind(&request.policy_version)
	.bind(request.required_generation)
	.bind(required_revision)
	.bind(&request.required_observed_after)
	.bind(max_attempts)
	.bind(f64::from(request.retry_seconds))
	.bind(max_bytes)
	.bind(max_bodies)
	.bind(interest)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(Enqueued::Accepted { job_id: id })
}

/// The part of an admission receipt that a claim needs. An operator session is
/// admitted without a reason.
#[derive(Deserialize)]
struct ClaimAdmission {
	allowed: bool,
	reason: Option<String>,
}
enum ClaimOutcome {
	Leased(Lease),
	Idle,
	ResourcePaused(&'static str),
}
fn resource_reason(reason: &str) -> Option<&'static str> {
	Some(match reason {
		"resource_policy_unconfigured" => "resource_policy_unconfigured",
		"resource_observation_unknown" => "resource_observation_unknown",
		"resource_database_host_unverified" => "resource_database_host_unverified",
		"resource_observation_stale" => "resource_observation_stale",
		"resource_reservation_expired" => "resource_reservation_expired",
		"resource_database_high" => "resource_database_high",
		"resource_pressure_latched" => "resource_pressure_latched",
		"resource_source_cap" => "resource_source_cap",
		"resource_staging_cap" => "resource_staging_cap",
		"resource_disk_headroom" => "resource_disk_headroom",
		_ => return None,
	})
}
fn trigger_resource_refusal(error: &sqlx::Error) -> Option<&'static str> {
	let error = error.as_database_error()?;
	if error.code().as_deref() != Some("P0001") {
		return None;
	}
	resource_reason(
		error
			.message()
			.strip_prefix("resource admission refused: ")?,
	)
}

/// Leases the most urgent job that is ready and has a source.
///
/// `worker` is a name for the operator, in up to 128 ASCII letters, digits, `_`, `.` or `-`.
/// The lease lasts for `lease_seconds`, 1 to 300, but not longer than the job has time.
/// Before it looks for a job, the call takes back jobs whose lease or time has run out.
///
/// If several sources fit, it takes the one with the highest normalizer revision, and of
/// those the one that was registered last. It compares the revisions of different providers
/// too, although each counts its own. A job without a source is looked at again after 30
/// seconds, or when one is registered.
///
/// It returns `None` if none of the first 32 ready jobs has a source, two jobs are already
/// leased, or the admission refuses new work. [`run_one`] tells the last case apart.
///
/// # Errors
///
/// Returns an error if the name or the time is not allowed, or the database fails.
pub async fn claim(
	db: &mut PgConnection,
	worker: &str,
	lease_seconds: u32,
) -> Result<Option<Lease>> {
	Ok(match claim_outcome(db, worker, lease_seconds).await? {
		ClaimOutcome::Leased(lease) => Some(lease),
		ClaimOutcome::Idle | ClaimOutcome::ResourcePaused(_) => None,
	})
}
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
async fn claim_outcome(
	db: &mut PgConnection,
	worker: &str,
	lease_seconds: u32,
) -> Result<ClaimOutcome> {
	code(worker, 128)?;
	ensure!(
		(1..=300).contains(&lease_seconds),
		"lease must be 1..300 seconds"
	);
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	// Bounded recovery, never an unbounded queue rewrite. A crashed worker's
	// generation is fenced before another attempt can acquire the work.
	let expired = sqlx::query(
		"SELECT id,fence,attempts,max_attempts,retry_deadline<=clock_timestamp() \
		AS deadline FROM edda_ingestion.work \
		WHERE (state='leased' AND lease_until<=clock_timestamp()) \
		OR (state IN ('queued','retry_wait','waiting_for_source') AND \
		retry_deadline<=clock_timestamp()) ORDER BY updated_at \
		LIMIT 256 FOR UPDATE SKIP LOCKED",
	)
	.fetch_all(&mut *tx)
	.await?;
	if !expired.is_empty() {
		edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
	}
	for row in expired {
		let failed = row.get::<bool, _>("deadline")
			|| row.get::<i32, _>("attempts") >= row.get::<i32, _>("max_attempts");
		let id: String = row.get("id");
		sqlx::query(
			"UPDATE edda_ingestion.attempt \
			SET state='expired',finished_at=clock_timestamp(),error_code='lease_expired' \
			WHERE job_id=$1 AND fence=$2 AND state='running'",
		)
		.bind(&id)
		.bind(row.get::<i64, _>("fence"))
		.execute(&mut *tx)
		.await?;
		sqlx::query(
			"UPDATE edda_ingestion.work \
			SET state=$2,worker_id=NULL,lease_until=NULL,fence=fence+1,\
			last_error='lease_expired',available_at=clock_timestamp()+interval '2 seconds',\
			updated_at=clock_timestamp() WHERE id=$1",
		)
		.bind(id)
		.bind(if failed { "failed" } else { "retry_wait" })
		.execute(&mut *tx)
		.await?;
	}
	crate::interest::refresh(&mut tx).await?;
	// Expiry/interest maintenance remains available under pressure. Only new
	// leases pause. Match the trigger's existing operator/development exception;
	// a restricted service cannot obtain it through SET ROLE.
	let Json(admission): Json<ClaimAdmission> = sqlx::query_scalar(
		"SELECT CASE WHEN pg_catalog.pg_has_role(session_user,'pg_database_owner',\
		'MEMBER') \
		OR coalesce((SELECT rolsuper FROM pg_catalog.pg_roles WHERE \
		rolname=session_user),false) THEN pg_catalog.jsonb_build_object('allowed',true) \
		ELSE edda_ingestion.resource_admission(0,0,0) END",
	)
	.fetch_one(&mut *tx)
	.await?;
	if !admission.allowed {
		let reason = admission
			.reason
			.as_deref()
			.and_then(resource_reason)
			.unwrap_or("resource_unavailable");
		tx.commit().await?;
		return Ok(ClaimOutcome::ResourcePaused(reason));
	}
	let active: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_ingestion.work \
		WHERE state='leased' AND lease_until>clock_timestamp()",
	)
	.fetch_one(&mut *tx)
	.await?;
	if active >= 2 {
		tx.commit().await?;
		return Ok(ClaimOutcome::Idle);
	}
	let jobs = sqlx::query(
		"SELECT id FROM edda_ingestion.work \
		WHERE state IN ('queued','retry_wait','waiting_for_source') \
		AND available_at<=clock_timestamp() \
		AND retry_deadline>clock_timestamp() \
		AND attempts<max_attempts \
		ORDER BY priority DESC,available_at,created_at,id LIMIT 32 \
		FOR UPDATE SKIP LOCKED",
	)
	.fetch_all(&mut *tx)
	.await?;
	for row in jobs {
		let id: String = row.get("id");
		let attempts: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=$1")
				.bind(&id)
				.fetch_one(&mut *tx)
				.await?;
		if attempts >= 128 {
			sqlx::query(
				"UPDATE edda_ingestion.work \
				SET state='failed',last_error='attempt_history_capacity',\
				updated_at=clock_timestamp() WHERE id=$1",
			)
			.bind(&id)
			.execute(&mut *tx)
			.await?;
			continue;
		}
		let source = choose_source(&mut tx, &id).await?;
		let Some(source) = source else {
			sqlx::query(
				"UPDATE edda_ingestion.work \
				SET state='waiting_for_source',last_error='accessible_source_unavailable',\
				available_at=clock_timestamp()+interval '30 seconds',\
				updated_at=clock_timestamp() WHERE id=$1",
			)
			.bind(id)
			.execute(&mut *tx)
			.await?;
			continue;
		};
		let claimed = sqlx::query_scalar(
			"UPDATE edda_ingestion.work \
			SET state='leased',source_id=$2,worker_id=$3,lease_until=least(retry_deadline,\
			clock_timestamp()+($4::double precision*interval '1 second')),fence=fence+1,\
			attempts=attempts+1,last_error=NULL,updated_at=clock_timestamp() \
			WHERE id=$1 RETURNING fence",
		)
		.bind(&id)
		.bind(&source)
		.bind(worker)
		.bind(f64::from(lease_seconds))
		.fetch_one(&mut *tx)
		.await;
		let fence: i64 = match claimed {
			Ok(fence) => fence,
			Err(error) => {
				if let Some(reason) = trigger_resource_refusal(&error) {
					tx.rollback().await?;
					return Ok(ClaimOutcome::ResourcePaused(reason));
				}
				return Err(error.into());
			}
		};
		sqlx::query(
			"INSERT INTO edda_ingestion.attempt(job_id,fence,source_id,worker_id,state) \
			VALUES($1,$2,$3,$4,'running')",
		)
		.bind(&id)
		.bind(fence)
		.bind(&source)
		.bind(worker)
		.execute(&mut *tx)
		.await?;
		edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
		tx.commit().await?;
		return Ok(ClaimOutcome::Leased(Lease {
			job_id: id,
			fence,
			worker_id: worker.into(),
			source_id: source,
		}));
	}
	tx.commit().await?;
	Ok(ClaimOutcome::Idle)
}

/// Merges the source of a leased job into the catalog, and completes the job.
///
/// It merges only the systems and the tier that the job wants. The merge and the end of the
/// job are one transaction. If the lease runs out before the commit, all of it is rolled
/// back.
///
/// It relies on the files being as registered. [`run_one`] checks that before.
///
/// # Errors
///
/// Returns an error if the lease is not valid any more, the source is missing or not valid,
/// or the merge fails. The job stays leased. Call [`retry`], or let the lease run out.
pub async fn finish(db: &mut PgConnection, lease: &Lease) -> Result<CompletedWork> {
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let row = sqlx::query(
		"SELECT w.*,w.lease_until::text AS lease_deadline,w.retry_deadline::text \
		AS retry_deadline_text,w.systems::text[] AS addresses,a.directory,\
		s.manifest_sha256,s.bytes AS source_bytes \
		FROM edda_ingestion.work w \
		JOIN edda_ingestion.source_reference s ON s.id=w.source_id \
		JOIN edda_ingestion.source_access a ON a.source_id=s.id \
		WHERE w.id=$1 AND w.state='leased' AND w.fence=$2 \
		AND w.worker_id=$3 AND w.source_id=$4 \
		AND w.lease_until>clock_timestamp() AND a.state='available' \
		FOR UPDATE OF w",
	)
	.bind(&lease.job_id)
	.bind(lease.fence)
	.bind(&lease.worker_id)
	.bind(&lease.source_id)
	.fetch_optional(&mut *tx)
	.await?
	.context("lease lost, expired or source unavailable")?;
	let selection = ExtractSelection {
		systems: row
			.get::<Vec<String>, _>("addresses")
			.into_iter()
			.map(|v| v.parse())
			.collect::<Result<BTreeSet<SystemAddress>>>()?,
		tier: DetailTier::parse(&row.get::<String, _>("tier"))?,
		manifest_sha256: row.get("manifest_sha256"),
		max_bytes: u64::try_from(row.get::<i64, _>("max_bytes"))?,
		max_bodies: u64::try_from(row.get::<i64, _>("max_bodies"))?,
	};
	let directory: String = row.get("directory");
	// Catalog uses a nested transaction/savepoint. Its commit cannot publish
	// outside this outer transaction. Tests prove rollback after nested merge.
	let receipt = edd_catalog::load_leased_extract(
		&mut tx,
		Path::new(&directory),
		&selection,
		&edd_catalog::ImportLease {
			job_id: lease.job_id.clone(),
			fence: lease.fence,
			worker_id: lease.worker_id.clone(),
			source_id: lease.source_id.clone(),
		},
	)
	.await?;
	let complete = sqlx::query(
		"UPDATE edda_ingestion.work \
		SET state='complete',receipt=$5,worker_id=NULL,lease_until=NULL,last_error=NULL,\
		updated_at=clock_timestamp() WHERE id=$1 AND state='leased' \
		AND fence=$2 AND worker_id=$3 AND source_id=$4 \
		AND lease_until>clock_timestamp() \
		AND retry_deadline>clock_timestamp()",
	)
	.bind(&lease.job_id)
	.bind(lease.fence)
	.bind(&lease.worker_id)
	.bind(&lease.source_id)
	.bind(Json(&receipt))
	.execute(&mut *tx)
	.await?
	.rows_affected();
	ensure!(
		complete == 1,
		"lease expired during merge; catalog and checkpoint rolled back"
	);
	sqlx::query(
		"UPDATE edda_ingestion.attempt \
		SET state='complete',finished_at=clock_timestamp(),checkpoint=$3 \
		WHERE job_id=$1 AND fence=$2 AND state='running'",
	)
	.bind(&lease.job_id)
	.bind(lease.fence)
	.bind(Json(&receipt))
	.execute(&mut *tx)
	.await?;
	edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
	// Check again after checkpoint/trigger work, not just before it. Those writes
	// can block too; an expired worker must roll back the whole publication.
	let timely: bool = sqlx::query_scalar(
		"SELECT clock_timestamp()<($1::text)::timestamptz \
		AND clock_timestamp()<($2::text)::timestamptz",
	)
	.bind(row.get::<String, _>("lease_deadline"))
	.bind(row.get::<String, _>("retry_deadline_text"))
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		timely,
		"lease expired during checkpoint; catalog and checkpoint rolled back"
	);
	tx.commit().await?;
	Ok(CompletedWork {
		job_id: lease.job_id.clone(),
		fence: lease.fence,
		checkpoint: receipt,
	})
}

/// Ends an attempt that failed, so that the job can be tried again.
///
/// `error` is a short code for the operator, in up to 128 ASCII letters, digits, `_`, `.` or
/// `-`. The job waits before the next attempt: 2 seconds after the first, and twice as long
/// after each further one. It fails instead if it has no attempts or no time left.
///
/// The code `source_missing` is special. It marks the source as missing for all jobs, and
/// this job then waits for another source, if it has attempts and time left.
///
/// # Errors
///
/// Returns an error if the code is not allowed, the lease is not valid any more, or the
/// database fails.
pub async fn retry(db: &mut PgConnection, lease: &Lease, error: &str) -> Result<StoppedWork> {
	code(error, 128)?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let row = sqlx::query(
		"SELECT attempts,max_attempts,retry_deadline<=clock_timestamp() AS deadline \
		FROM edda_ingestion.work WHERE id=$1 AND state='leased' \
		AND fence=$2 AND worker_id=$3 AND source_id=$4 \
		AND lease_until>clock_timestamp() FOR UPDATE",
	)
	.bind(&lease.job_id)
	.bind(lease.fence)
	.bind(&lease.worker_id)
	.bind(&lease.source_id)
	.fetch_optional(&mut *tx)
	.await?
	.context("lease lost or expired; stale worker cannot record retry")?;
	let failed = row.get::<bool, _>("deadline")
		|| row.get::<i32, _>("attempts") >= row.get::<i32, _>("max_attempts");
	let state = if failed {
		StoppedState::Failed
	} else if error == "source_missing" {
		StoppedState::WaitingForSource
	} else {
		StoppedState::RetryWait
	};
	let delay = 2i32
		.pow(u32::try_from(row.get::<i32, _>("attempts"))?)
		.min(60);
	sqlx::query(
		"UPDATE edda_ingestion.work \
		SET state=$3,worker_id=NULL,lease_until=NULL,last_error=$4,\
		available_at=clock_timestamp()+($5::double precision*interval '1 second'),\
		updated_at=clock_timestamp() WHERE id=$1 AND fence=$2",
	)
	.bind(&lease.job_id)
	.bind(lease.fence)
	.bind(state.as_str())
	.bind(error)
	.bind(f64::from(delay))
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"UPDATE edda_ingestion.attempt \
		SET state=$3,error_code=$4,finished_at=clock_timestamp() \
		WHERE job_id=$1 AND fence=$2 AND state='running'",
	)
	.bind(&lease.job_id)
	.bind(lease.fence)
	.bind(if state == StoppedState::WaitingForSource {
		"source_missing"
	} else {
		state.as_str()
	})
	.bind(error)
	.execute(&mut *tx)
	.await?;
	if error == "source_missing" {
		sqlx::query(
			"UPDATE edda_ingestion.source_access \
			SET state='missing',checked_at=clock_timestamp() \
			WHERE source_id=$1",
		)
		.bind(&lease.source_id)
		.execute(&mut *tx)
		.await?;
	}
	edd_catalog::retention::invalidate_guards_in_transaction(&mut tx).await?;
	tx.commit().await?;
	Ok(StoppedWork {
		job_id: lease.job_id.clone(),
		fence: lease.fence,
		state,
		error_code: error.to_owned(),
		backoff_seconds: delay,
	})
}

/// Reports the queue as JSON for the operator.
///
/// `counts` has the number of jobs in each state that occurs. `jobs` has up to `limit` of
/// them, 1 to 100, the last changed first, with for example their tier, attempts and last
/// error. `limits` has the fixed limits of the queue.
///
/// # Errors
///
/// Returns an error if `limit` is not in its range, or the database fails.
pub async fn status(db: &mut PgConnection, limit: u32) -> Result<Value> {
	ensure!((1..=100).contains(&limit), "status limit must be 1..100");
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	let counts = sqlx::query(
		"SELECT state,count(*) AS count FROM edda_ingestion.work \
		GROUP BY state ORDER BY state",
	)
	.fetch_all(&mut *tx)
	.await?;
	let jobs = sqlx::query(
		"SELECT id,state,tier,priority,attempts,fence,source_id,last_error,receipt,\
		lease_until::text AS lease_until,retry_deadline::text AS retry_deadline \
		FROM edda_ingestion.work ORDER BY updated_at DESC,id \
		LIMIT $1",
	)
	.bind(i64::from(limit))
	.fetch_all(&mut *tx)
	.await?;
	let jobs = jobs
		.into_iter()
		.map(|r| {
			json!({
				"job_id":r.get::<String, _>("id"),
				"state":r.get::<String, _>("state"),
				"tier":r.get::<String, _>("tier"),
				"priority":r.get::<i32, _>("priority"),
				"attempts":r.get::<i32, _>("attempts"),
				"fence":r.get::<i64, _>("fence"),
				"source_id":r.get::<Option<String>, _>("source_id"),
				"error_code":r.get::<Option<String>, _>("last_error"),
				"lease_until":r.get::<Option<String>, _>("lease_until"),
				"retry_deadline":r.get::<String, _>("retry_deadline"),
				"checkpoint":r.get::<Option<Value>, _>("receipt")
			})
		})
		.collect::<Vec<_>>();
	let counts = counts
		.into_iter()
		.map(|r| (r.get::<String, _>("state"), json!(r.get::<i64, _>("count"))))
		.collect::<serde_json::Map<_, _>>();
	tx.commit().await?;
	Ok(json!({
		"counts":counts,
		"jobs":jobs,
		"limits":{
			"source_bytes":67_108_864,
			"source_systems":64,
			"source_bodies":100_000,
			"active_leases":2,
			"work_history":8192,
			"max_attempts":5
		},
		"scope":"operator_only"
	}))
}

/// Does at most one job from claim to end, with a lease of 120 seconds.
///
/// See [`run_one_with_lease`].
///
/// # Errors
/// Returns an error if a job cannot be claimed or its outcome cannot be recorded.
pub async fn run_one(db: &mut PgConnection, worker: &str) -> Result<WorkOutcome> {
	run_one_with_lease(db, worker, 120).await
}
/// Does at most one job from claim to end.
///
/// It claims a job as [`claim`] does, reads the files of its source again, and merges them
/// with [`finish`], for which it allows 30 seconds. If one of these fails, it calls [`retry`]
/// with one of these codes:
///
/// - `source_missing`: the files can't be read, or are not the registered ones any more.
/// - `merge_or_source_verification_failed`: the merge failed.
/// - `merge_deadline_exceeded`: the merge took too long.
///
/// The lease is not extended, so `lease_seconds` has to be enough for the reading and the
/// merge. If the caller drops the future or crashes, the transaction rolls back, and the job
/// can be claimed again when the lease has run out.
///
/// # Errors
///
/// Returns an error if the claim fails, or the end of the attempt can't be recorded. That is
/// also so if the lease ran out meanwhile. The next claim then takes the job back. Any other
/// attempt that fails is no error, but [`WorkOutcome::Stopped`].
pub async fn run_one_with_lease(
	db: &mut PgConnection,
	worker: &str,
	lease_seconds: u32,
) -> Result<WorkOutcome> {
	let lease = match claim_outcome(db, worker, lease_seconds).await? {
		ClaimOutcome::Leased(lease) => lease,
		ClaimOutcome::Idle => return Ok(WorkOutcome::Idle),
		ClaimOutcome::ResourcePaused(reason) => return Ok(WorkOutcome::ResourcePaused(reason)),
	};
	let directory: String = sqlx::query_scalar(
		"SELECT directory FROM edda_ingestion.source_access \
		WHERE source_id=$1 AND state='available'",
	)
	.bind(&lease.source_id)
	.fetch_one(&mut *db)
	.await?;
	let expected = lease.source_id.clone();
	let verified = tokio::task::spawn_blocking(move || {
		edd_prepared_source::PreparedSource::inspect(Path::new(&directory))
			.is_ok_and(|s| s.id() == expected)
	})
	.await?;
	let error = if verified {
		match tokio::time::timeout(std::time::Duration::from_secs(30), finish(db, &lease)).await {
			Ok(Ok(receipt)) => return Ok(WorkOutcome::Complete(receipt)),
			Ok(Err(_)) => "merge_or_source_verification_failed",
			Err(_) => "merge_deadline_exceeded",
		}
	} else {
		"source_missing"
	};
	Ok(WorkOutcome::Stopped(retry(db, &lease, error).await?))
}

pub(crate) async fn choose_source(db: &mut PgConnection, id: &str) -> Result<Option<String>> {
	Ok(
		sqlx::query_scalar("SELECT edda_ingestion.choose_source($1)")
			.bind(id)
			.fetch_one(db)
			.await?,
	)
}
