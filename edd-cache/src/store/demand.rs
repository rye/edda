//! Durable admission, reconciliation and demand history.
use super::{
	AuthScope, Connection, DemandReceipt, DemandRequest, PgConnection, Policy, Refusal, Result,
	Row, Value, cache_data, digest, ensure, json, lock, named, read_policy,
};
use edd_cache_client::{DemandPhase, ReceiptStatus};
use edd_domain::WorkState;
use std::time::Duration;
pub(super) async fn withdraw_demand_interests(db: &mut PgConnection, ids: &[String]) -> Result<()> {
	sqlx::query("SELECT edda_cache.withdraw_demand_interests($1)")
		.bind(ids)
		.execute(db)
		.await?;
	Ok(())
}
pub(super) async fn expire(db: &mut PgConnection) -> Result<u64> {
	let ids: Vec<String> = sqlx::query_scalar(
		"UPDATE edda_cache.demand SET state='expired' \
		WHERE id IN (SELECT id FROM edda_cache.demand WHERE state='active' AND \
		expires_at<=clock_timestamp() ORDER BY expires_at LIMIT 256) \
		RETURNING id",
	)
	.fetch_all(&mut *db)
	.await?;
	withdraw_demand_interests(db, &ids).await?;
	Ok(ids.len() as u64)
}
pub(super) fn request_hash(request: &DemandRequest) -> Result<String> {
	Ok(digest(&serde_json::to_vec(&json!({
		"center":request.center,
		"radius_ly":request.radius_ly,
		"tier":request.tier,
		"query_fingerprint":request.query_fingerprint
	}))?))
}
#[expect(
	clippy::cast_sign_loss,
	reason = "system_count is PostgreSQL cardinality of the stored array"
)]
pub(super) fn receipt(
	row: &sqlx::postgres::PgRow,
	status: ReceiptStatus,
	reason: &str,
) -> Result<DemandReceipt> {
	Ok(DemandReceipt {
		status,
		demand_id: Some(row.get("id")),
		expires_at: Some(row.get("expiry")),
		reason: reason.into(),
		phase: Some(named(row, "phase")?),
		admitted_systems: row.get::<i32, _>("system_count") as u32,
	})
}
pub(super) async fn demand_row(db: &mut PgConnection, id: &str) -> Result<sqlx::postgres::PgRow> {
	Ok(sqlx::query(
		"SELECT *,expires_at::text AS expiry,cardinality(systems) AS system_count \
		FROM edda_cache.demand WHERE id=$1",
	)
	.bind(id)
	.fetch_one(db)
	.await?)
}
pub(super) async fn bind_key(
	db: &mut PgConnection,
	scope: &AuthScope,
	key: &str,
	hash: &str,
	id: &str,
) -> Result<()> {
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand_key")
		.fetch_one(&mut *db)
		.await?;
	let aliases: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand_key WHERE demand_id=$1")
			.bind(id)
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		count < 32768 && aliases < 128,
		"demand idempotency history capacity reached"
	);
	sqlx::query("INSERT INTO edda_cache.demand_key VALUES($1,$2,$3,$4)")
		.bind(scope.principal())
		.bind(key)
		.bind(hash)
		.bind(id)
		.execute(db)
		.await?;
	Ok(())
}
/// Decides about a demand and returns the receipt for its sender.
///
/// A demand is refused if, for example, its radius is over the limit of the policy, its sender
/// asks too often, too many demands are active, or resources do not allow the work. The reason
/// in the receipt says which. A demand that an earlier one of the same sender covers gets the
/// receipt of that one, whose end does not move.
///
/// If the catalog knows no system in the area, the demand is still accepted. It then waits for
/// systems and reserves room for as many as the policy allows.
///
/// A refused request also counts for the number of requests per minute, except if its radius is
/// over the limit. It is not stored as a demand. An error saves nothing.
///
/// # Errors
/// Returns an error for invalid requests or scope, or if the admission transaction fails.
pub async fn admit(
	db: &mut PgConnection,
	scope: &AuthScope,
	request: &DemandRequest,
) -> Result<DemandReceipt> {
	request.validate()?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let receipt = decide(&mut tx, scope, request).await?;
	tx.commit().await?;
	Ok(receipt)
}
/// Runs in the caller's open transaction, which holds the lock.
#[expect(
	clippy::too_many_lines,
	reason = "the demand transaction keeps rate accounting, idempotency, reservations, and publication together"
)]
async fn decide(
	db: &mut PgConnection,
	scope: &AuthScope,
	request: &DemandRequest,
) -> Result<DemandReceipt> {
	let (policy, revision) = read_policy(db).await?;
	ensure!(
		scope.commander() == &policy.commander_id,
		"authenticated scope is not configured commander"
	);
	if request.radius_ly > policy.max_radius_ly {
		return Ok(DemandReceipt::refused(Refusal::Budget, "radius_cap"));
	}
	expire(db).await?;
	let requests: i32 = sqlx::query_scalar("SELECT edda_cache.consume_rate($1)")
		.bind(scope.principal())
		.fetch_one(&mut *db)
		.await?;
	if i64::from(requests) > i64::from(policy.requests_per_minute) {
		return Ok(DemandReceipt::refused(
			Refusal::RateLimited,
			"principal_rate_cap",
		));
	}
	let key = digest(request.idempotency_key.as_bytes());
	let hash = request_hash(request)?;
	let prior = sqlx::query(
		"SELECT d.*,d.expires_at::text AS expiry,cardinality(d.systems) AS system_count,\
		k.request_hash AS key_hash FROM edda_cache.demand_key k \
		JOIN edda_cache.demand d ON d.id=k.demand_id \
		WHERE k.principal_id=$1 AND k.idempotency_hash=$2",
	)
	.bind(scope.principal())
	.bind(&key)
	.fetch_optional(&mut *db)
	.await?;
	if let Some(row) = prior {
		if row.get::<String, _>("key_hash") != hash {
			return Ok(DemandReceipt::refused(
				Refusal::Budget,
				"idempotency_conflict",
			));
		}
		return receipt(
			&row,
			ReceiptStatus::Coalesced,
			if row.get::<String, _>("state") == "active" {
				"existing_intent"
			} else {
				"intent_expired"
			},
		);
	}
	let scopes = sqlx::query(
		"SELECT *,expires_at::text AS expiry,cardinality(systems) AS system_count \
		FROM edda_cache.demand WHERE principal_id=$1 \
		AND state='active' AND expires_at>clock_timestamp() \
		ORDER BY created_at LIMIT 65",
	)
	.bind(scope.principal())
	.fetch_all(&mut *db)
	.await?;
	for row in &scopes {
		let existing: DemandRequest = serde_json::from_value(row.get("request"))?;
		if existing.tier == request.tier
			&& existing.center.distance_ly(request.center) + request.radius_ly <= existing.radius_ly
		{
			let id: String = row.get("id");
			bind_key(db, scope, &key, &hash, &id).await?;
			return receipt(row, ReceiptStatus::Coalesced, "contained_scope");
		}
	}
	if scopes.len() >= policy.max_active_per_principal as usize {
		return Ok(DemandReceipt::refused(
			Refusal::Budget,
			"principal_scope_cap",
		));
	}
	let cooldown: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_cache.demand WHERE principal_id=$1 AND \
		request_hash=$2 AND state='expired' AND expires_at>clock_timestamp()-($3::double \
		precision*interval '1 second'))",
	)
	.bind(scope.principal())
	.bind(&hash)
	.bind(f64::from(policy.cooldown_seconds))
	.fetch_one(&mut *db)
	.await?;
	if cooldown {
		return Ok(DemandReceipt::refused(
			Refusal::RateLimited,
			"scope_cooldown",
		));
	}
	let found = demanded_systems(db, request, &policy).await?;
	if found.truncated {
		return Ok(DemandReceipt::refused(Refusal::Budget, "system_cap"));
	}
	let systems = found.systems;
	let reserved = policy.max_job_bytes
		* if systems.is_empty() {
			u64::from(policy.max_scope_systems)
		} else {
			systems.len() as u64
		};
	let totals = sqlx::query(
		"SELECT count(*) AS count,coalesce(sum(reserved_bytes),0)::bigint AS bytes \
		FROM edda_cache.demand WHERE state='active' \
		AND expires_at>clock_timestamp()",
	)
	.fetch_one(&mut *db)
	.await?;
	let background = policy.max_job_bytes * u64::from(policy.background_job_slots);
	if totals.get::<i64, _>("count") >= i64::from(policy.max_active_global)
		|| u64::try_from(totals.get::<i64, _>("bytes"))? + reserved + background
			> policy.max_reserved_bytes
	{
		return Ok(DemandReceipt::refused(
			Refusal::Budget,
			"global_work_budget",
		));
	}
	let history: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand")
		.fetch_one(&mut *db)
		.await?;
	if history >= 8192 {
		return Ok(DemandReceipt::refused(
			Refusal::Budget,
			"demand_history_capacity",
		));
	}
	let resources = crate::resources::gate(db, reserved).await?;
	if !resources.allowed {
		return Ok(DemandReceipt::refused(Refusal::Budget, &resources.reason));
	}
	let id = uuid::Uuid::new_v4().to_string();
	let generation = edd_catalog::catalog_generation(db).await?;
	let addresses = systems
		.iter()
		.map(|s| s.address.to_string())
		.collect::<Vec<_>>();
	sqlx::query(
		"INSERT INTO edda_cache.demand(id,principal_id,request,request_hash,\
		policy_revision,required_generation,frozen_policy,systems,reserved_bytes,\
		expires_at,state,phase) \
		VALUES($1,$2,$3,$4,$5,$6,$7,($8::text[])::numeric[],$9,\
		clock_timestamp()+($10::double precision*interval '1 second'),'active',$11)",
	)
	.bind(&id)
	.bind(scope.principal())
	.bind(serde_json::to_value(request)?)
	.bind(&hash)
	.bind(revision)
	.bind(generation)
	.bind(serde_json::to_value(&policy)?)
	.bind(addresses)
	.bind(i64::try_from(reserved)?)
	.bind(f64::from(policy.demand_ttl_seconds))
	.bind(
		if systems.is_empty() {
			DemandPhase::WaitingForSource
		} else {
			DemandPhase::Queued
		}
		.as_str(),
	)
	.execute(&mut *db)
	.await?;
	bind_key(db, scope, &key, &hash, &id).await?;
	reconcile_demand(db, &id).await?;
	receipt(
		&demand_row(db, &id).await?,
		ReceiptStatus::Accepted,
		"bounded_intent_admitted",
	)
}
async fn demanded_systems(
	db: &mut PgConnection,
	request: &DemandRequest,
	policy: &Policy,
) -> Result<cache_data::Neighbors> {
	cache_data::Neighborhood {
		center: request.center,
		radius_ly: request.radius_ly,
		tier: request.tier,
		minimum_normalizer_revision: policy.minimum_normalizer_revision,
		max_systems: policy.max_scope_systems,
	}
	.read_systems(db)
	.await
}
pub(super) async fn reconcile_demand(db: &mut PgConnection, id: &str) -> Result<()> {
	let row = demand_row(db, id).await?;
	let policy: Policy = serde_json::from_value(row.get("frozen_policy"))?;
	let request: DemandRequest = serde_json::from_value(row.get("request"))?;
	let mut addresses: Vec<String> =
		sqlx::query_scalar("SELECT systems::text[] FROM edda_cache.demand WHERE id=$1")
			.bind(id)
			.fetch_one(&mut *db)
			.await?;
	if addresses.is_empty() {
		let found = demanded_systems(db, &request, &policy).await?;
		if found.truncated {
			sqlx::query(
				"UPDATE edda_cache.demand \
				SET phase='budget_deferred',checked_at=clock_timestamp() \
				WHERE id=$1",
			)
			.bind(id)
			.execute(db)
			.await?;
			return Ok(());
		}
		addresses = found
			.systems
			.iter()
			.map(|s| s.address.to_string())
			.collect();
		sqlx::query("UPDATE edda_cache.demand SET systems=($2::text[])::numeric[] WHERE id=$1")
			.bind(id)
			.bind(&addresses)
			.execute(&mut *db)
			.await?;
	}
	let mut resource_deferred = false;
	for address in &addresses {
		let result: Value = sqlx::query_scalar(
			"SELECT edda_cache.queue_demand_work(($1::text)::uuid,($2::text)::numeric)",
		)
		.bind(id)
		.bind(address)
		.fetch_one(&mut *db)
		.await?;
		resource_deferred |= result["status"] == "resource_deferred";
	}
	let jobs: Vec<String> = sqlx::query_scalar(
		"SELECT job_id FROM edda_cache.demand_work WHERE demand_id=$1 ORDER BY job_id",
	)
	.bind(id)
	.fetch_all(&mut *db)
	.await?;
	let states = edd_ingestion::work_states(db, &jobs).await?;
	let phase = if resource_deferred {
		DemandPhase::BudgetDeferred
	} else if states.is_empty() {
		DemandPhase::WaitingForSource
	} else if states.iter().all(|state| *state == WorkState::Complete) {
		DemandPhase::Processed
	} else if states.iter().any(|state| state.is_under_way()) {
		DemandPhase::Queued
	} else {
		DemandPhase::WaitingForSource
	};
	sqlx::query("UPDATE edda_cache.demand SET phase=$2,checked_at=clock_timestamp() WHERE id=$1")
		.bind(id)
		.bind(phase.as_str())
		.execute(db)
		.await?;
	Ok(())
}
/// Finds the ended demands that [`prune_demands`] would remove, and returns their ids.
///
/// `older_than` counts from the end of a demand and is one hour to 30 days. `limit` is 1 to 256.
///
/// # Errors
/// Returns an error for invalid pruning bounds or if the database read fails.
pub async fn prunable_demands(
	db: &mut PgConnection,
	older_than: Duration,
	limit: u32,
) -> Result<Vec<String>> {
	check_prune_bounds(older_than, limit)?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	let ids = long_expired(&mut tx, older_than, limit).await?;
	tx.commit().await?;
	Ok(ids)
}
/// Removes demands that ended this long ago, and returns their ids.
///
/// The limits are those of [`prunable_demands`]. Jobs and details stay. The controller keeps at
/// most 8192 demands and refuses new ones when there are that many, so call this from time to
/// time.
///
/// # Errors
/// Returns an error for invalid pruning bounds or if pruning fails in the database.
pub async fn prune_demands(
	db: &mut PgConnection,
	older_than: Duration,
	limit: u32,
) -> Result<Vec<String>> {
	check_prune_bounds(older_than, limit)?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let ids = long_expired(&mut tx, older_than, limit).await?;
	withdraw_demand_interests(&mut tx, &ids).await?;
	sqlx::query("DELETE FROM edda_cache.demand_key WHERE demand_id=ANY($1)")
		.bind(&ids)
		.execute(&mut *tx)
		.await?;
	sqlx::query("DELETE FROM edda_cache.demand_work WHERE demand_id=ANY($1)")
		.bind(&ids)
		.execute(&mut *tx)
		.await?;
	sqlx::query("DELETE FROM edda_cache.demand WHERE id=ANY($1)")
		.bind(&ids)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(ids)
}
fn check_prune_bounds(older_than: Duration, limit: u32) -> Result<()> {
	ensure!(
		(Duration::from_hours(1)..=Duration::from_hours(30 * 24)).contains(&older_than)
			&& (1..=256).contains(&limit),
		"invalid finite demand-history prune bounds"
	);
	Ok(())
}
async fn long_expired(
	db: &mut PgConnection,
	older_than: Duration,
	limit: u32,
) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT id FROM edda_cache.demand WHERE state='expired' \
		AND expires_at<clock_timestamp()-($1::double precision*interval '1 second') \
		ORDER BY expires_at,id LIMIT $2",
	)
	.bind(older_than.as_secs_f64())
	.bind(i64::from(limit))
	.fetch_all(db)
	.await?)
}
