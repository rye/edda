//! Bounded controller ticks and operator status.
use super::{
	BTreeMap, Connection, Deserialize, DetailTier, PIN_SCORE, PgConnection, Policy, Protection,
	Result, Row, Serialize, SystemAddress, SystemId, Value, cache_data, ensure, expire, interest,
	interest_score, json, lock, read_policy, reconcile_demand, refresh_protection, stale,
};
use edd_ingestion::ResourceAdmission;
use sqlx::types::Json;
use std::cmp::Reverse;

/// Why a [`tick`] did no background work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pause {
	/// An operator must review a new generation of the commander's interest, and accept it with
	/// [`reconcile_interest`](crate::reconcile_interest).
	ReconciliationRequired,
	/// Resources do not allow new work. Active demands wait too.
	ResourceDeferred,
}

/// What one [`tick`] did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tick {
	/// Whether resources allowed new work. If not, all active demands wait.
	pub resources: ResourceAdmission,
	/// Why there was no background work, or `None` if it was allowed. In JSON this is `status`.
	#[serde(rename = "status", skip_serializing_if = "Option::is_none")]
	pub pause: Option<Pause>,
	/// How many demands were marked as ended. One tick marks at most 256.
	pub expired_demands: u64,
	/// How many active demands were checked. One tick checks at most 32, and the ones that have
	/// waited longest come first.
	pub checked_demands: usize,
	/// How many active demands have to wait because resources do not allow work.
	pub deferred_demands: u64,
	/// How many jobs there are for pinned systems and systems around the commander.
	pub background_jobs: u64,
	/// How many systems around the commander miss details. There can be more. `None` during a
	/// [pause](Self::pause).
	#[serde(skip_serializing_if = "Option::is_none")]
	pub protected_gaps_lower_bound: Option<usize>,
	/// Whether the commander's interest is stale. `None` during a [pause](Self::pause) or if no
	/// interest is known.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub interest_stale: Option<bool>,
	/// The protection after this tick.
	pub protection: Protection,
}

/// One pass of the controller: expires old demands, checks the active ones, and picks
/// the background work.
///
/// Call it at regular intervals. Background work is requested for one minute at a time, so it
/// ends if the calls stop. At the end the tick renews the protection.
///
/// # Errors
/// Returns an error if the database transaction, resource checks, or work reconciliation
/// fails.
///
/// It also returns one if the commander's position is not known, because the protection cannot be
/// renewed then. The other work of the tick is already saved in that case. This is normal in a new
/// installation until the first interest with a position arrives. The error comes from the
/// database, with the text `confirmed commander interest unavailable`.
pub async fn tick(db: &mut PgConnection) -> Result<Tick> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let (policy, _) = read_policy(&mut tx).await?;
	let expired_demands = expire(&mut tx).await?;
	let pending: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_cache.interest WHERE commander_id=$1 AND \
		pending_generation IS NOT NULL)",
	)
	.bind(policy.commander_id.as_str())
	.fetch_one(&mut *tx)
	.await?;
	let resources = crate::resources::gate(&mut tx, 0).await?;
	let (checked_demands, deferred_demands) = if resources.allowed {
		(reconcile_demands(&mut tx).await?, 0)
	} else {
		(0, defer_demands(&mut tx).await?)
	};
	let pause = if pending {
		Some(Pause::ReconciliationRequired)
	} else if resources.allowed {
		None
	} else {
		Some(Pause::ResourceDeferred)
	};
	let background = if pause.is_none() {
		Background::choose(&mut tx, &policy).await?
	} else {
		// Withdraw old background interests; explicit bounded demands remain
		// independent of the private generation under operator review.
		Background::default()
	};
	let background_jobs = set_background_work(&mut tx, &background.systems).await?;
	tx.commit().await?;
	Ok(Tick {
		resources,
		pause,
		expired_demands,
		checked_demands,
		deferred_demands,
		background_jobs,
		protected_gaps_lower_bound: pause.is_none().then_some(background.gaps),
		interest_stale: background.interest_stale,
		protection: refresh_protection(db).await?,
	})
}

async fn defer_demands(db: &mut PgConnection) -> Result<u64> {
	Ok(sqlx::query(
		"UPDATE edda_cache.demand \
		SET phase='budget_deferred',checked_at=clock_timestamp() \
		WHERE state='active' AND expires_at>clock_timestamp()",
	)
	.execute(db)
	.await?
	.rows_affected())
}

/// Checks the active demands that have waited longest, and returns how many.
async fn reconcile_demands(db: &mut PgConnection) -> Result<usize> {
	let ids: Vec<String> = sqlx::query_scalar(
		"SELECT id FROM edda_cache.demand WHERE state='active' \
		AND expires_at>clock_timestamp() ORDER BY checked_at,id \
		LIMIT 32",
	)
	.fetch_all(&mut *db)
	.await?;
	for id in &ids {
		reconcile_demand(db, id).await?;
	}
	Ok(ids.len())
}

/// Replaces the background work, and returns the number of jobs.
async fn set_background_work(db: &mut PgConnection, systems: &[SystemAddress]) -> Result<u64> {
	#[derive(Deserialize)]
	struct Receipt {
		count: u64,
	}
	let Json(Receipt { count }) =
		sqlx::query_scalar("SELECT edda_cache.set_background_work(($1::text[])::numeric[])")
			.bind(systems.iter().map(ToString::to_string).collect::<Vec<_>>())
			.fetch_one(db)
			.await?;
	Ok(count)
}

/// Work without a demand: pinned systems, and gaps around the commander. It has its own
/// fixed reservation inside the global budget. No new public identity is inferred from
/// a private center.
#[derive(Default)]
struct Background {
	/// The most important first, as many as the policy has slots.
	systems: Vec<SystemAddress>,
	/// Systems around the commander that miss details. There can be more.
	gaps: usize,
	/// Absent without a known interest.
	interest_stale: Option<bool>,
}
impl Background {
	async fn choose(db: &mut PgConnection, policy: &Policy) -> Result<Self> {
		let mut scores = pinned_systems(db, policy).await?;
		let mut gaps = 0;
		let mut interest_stale = None;
		if let Some(value) = interest(db, policy).await? {
			let is_stale = stale(&value, policy);
			interest_stale = Some(is_stale);
			if let Some(center) = value.confirmed_position {
				let found = cache_data::Neighborhood {
					center,
					radius_ly: policy.protected_radius_ly,
					tier: DetailTier::BodyMaterials,
					minimum_normalizer_revision: policy.minimum_normalizer_revision,
					max_systems: policy.max_scope_systems,
				}
				.read_gaps(db)
				.await?;
				// Priority admission may be partial; guard projection never is.
				gaps = usize::from(found.truncated);
				for system in found.systems.into_iter().filter(|system| system.needs_work) {
					gaps += 1;
					scores.entry(system.address).or_insert_with(|| {
						interest_score(
							system.position.map(|position| position.distance_ly(center)),
							is_stale,
							policy.protected_radius_ly,
						)
					});
				}
			}
		}
		let mut ranked = scores.into_iter().collect::<Vec<_>>();
		ranked.sort_by_key(|(address, score)| (Reverse(*score), *address));
		ranked.truncate(policy.background_job_slots as usize);
		Ok(Self {
			systems: ranked.into_iter().map(|(address, _)| address).collect(),
			gaps,
			interest_stale,
		})
	}
}

async fn pinned_systems(
	db: &mut PgConnection,
	policy: &Policy,
) -> Result<BTreeMap<SystemAddress, u32>> {
	let pins: Vec<i64> =
		sqlx::query_scalar("SELECT system_id FROM edda_cache.pin ORDER BY system_id LIMIT 4097")
			.fetch_all(&mut *db)
			.await?;
	ensure!(
		pins.len() <= policy.max_pins as usize,
		"pins exceed policy bound"
	);
	let pins = pins
		.into_iter()
		.map(SystemId::new)
		.collect::<Result<Vec<_>>>()?;
	Ok(cache_data::addresses_for_ids(db, &pins)
		.await?
		.into_iter()
		.map(|address| (address, PIN_SCORE))
		.collect())
}

/// Reports the policy, the demands and the resources of the cache as JSON.
///
/// The field `status` is `unconfigured` without a policy, `reconciliation_required` if an
/// operator has to accept a new generation of the interest, and otherwise `configured`. The
/// report has no positions.
///
/// # Errors
/// Returns an error if the controller status query fails.
pub async fn status(db: &mut PgConnection) -> Result<Value> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	let configured: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_cache.policy WHERE singleton)")
			.fetch_one(&mut *tx)
			.await?;
	if !configured {
		let generation = edd_catalog::catalog_generation(&mut tx).await?;
		tx.commit().await?;
		return Ok(json!({
			"status":"unconfigured",
			"ready":false,
			"eviction_enabled":false,
			"catalog_generation":generation,
			"reason":"finite_cache_policy_required"
		}));
	}
	let (policy, revision) = read_policy(&mut tx).await?;
	let resources = crate::resources::gate(&mut tx, 0).await?;
	let totals = sqlx::query(
		"SELECT count(*) AS history,count(*) FILTER(WHERE state='active' AND \
		expires_at>clock_timestamp()) AS active,coalesce(sum(reserved_bytes) \
		FILTER(WHERE state='active' AND expires_at>clock_timestamp()),0)::bigint \
		AS reserved FROM edda_cache.demand",
	)
	.fetch_one(&mut *tx)
	.await?;
	let pins: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.pin")
		.fetch_one(&mut *tx)
		.await?;
	let value = interest(&mut tx, &policy).await?;
	let interest_revision: Option<i64> =
		sqlx::query_scalar("SELECT revision FROM edda_cache.interest WHERE commander_id=$1")
			.bind(policy.commander_id.as_str())
			.fetch_optional(&mut *tx)
			.await?;
	let pending: Option<Value> = sqlx::query_scalar(
		"SELECT CASE WHEN pending_generation IS NOT NULL THEN \
		jsonb_build_object('source_generation',pending_generation,'source_revision',\
		pending_source_revision::text,'detected_at',pending_detected_at::text) ELSE NULL \
		END FROM edda_cache.interest WHERE commander_id=$1",
	)
	.bind(policy.commander_id.as_str())
	.fetch_optional(&mut *tx)
	.await?
	.flatten();
	let result = json!({
		"status":if pending.is_some(){"reconciliation_required"}else{"configured"},
		"resources":resources,
		"admission_ready":resources.allowed,
		"reconciliation_required":pending.is_some(),
		"pending_generation":pending,
		"policy_version":policy.version,
		"policy_revision":revision,
		"active_demands":totals.get::<i64, _>("active"),
		"demand_history":totals.get::<i64, _>("history"),
		"reserved_demand_bytes":totals.get::<i64, _>("reserved"),
		"reserved_background_bytes":policy.max_job_bytes*u64::from(policy.background_job_slots),
		"pins":pins,
		"interest_known":value.as_ref().is_some_and(|v|v.confirmed_position.is_some()),
		"interest_stale":value.as_ref().map(|v|stale(v,&policy)),
		"interest_revision":interest_revision,
		"interest_source_generation":value.as_ref().map(|v|&v.source_generation),
		"interest_source_revision":value.as_ref().map(|v|v.source_revision),
		"eviction_enabled":policy.allow_eviction,
		"privacy":"operator status excludes private centers and raw event payloads"
	});
	tx.commit().await?;
	Ok(result)
}
