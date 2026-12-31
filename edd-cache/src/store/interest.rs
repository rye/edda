//! Private coarse-interest reconciliation.
use super::{
	CoarseInterest, Connection, Deserialize, PgConnection, Policy, Result, Row, Serialize, Value,
	ensure, json, lock,
};
/// Hands a new interest of the commander to the cache.
///
/// The JSON answer says whether something changed. An interest that is older than the stored one
/// is ignored. An interest of another generation is only noted, and the answer has the status
/// `reconciliation_required`. The old one stays in use until [`reconcile_interest`] accepts a
/// new one.
///
/// # Errors
/// Returns an error if interest validation or the database update fails. This includes an
/// interest of the same generation that has no position although the stored one has, or that
/// has the same revision as the stored one but another position or other times.
pub async fn update_interest(db: &mut PgConnection, interest: &CoarseInterest) -> Result<Value> {
	interest.validate()?;
	Ok(sqlx::query_scalar("SELECT edda_cache.accept_interest($1)")
		.bind(serde_json::to_value(interest)?)
		.fetch_one(db)
		.await?)
}

/// An operator's decision to accept an interest of another generation.
///
/// The operator reads the new interest and the current revisions first and names them here. If
/// one of them has changed in the meantime, the request is refused.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterestReconciliation {
	/// The new interest, as the API server reported it. A known position cannot become unknown.
	pub projection: CoarseInterest,
	/// The revision of the policy, as [`status`](crate::status) shows it.
	pub expected_policy_revision: i64,
	/// The controller's revision of the stored interest, as [`status`](crate::status) shows it.
	pub expected_interest_revision: i64,
	/// The generation that is stored now: 64 hex digits.
	pub previous_generation: String,
	/// The generation to accept. It is the `source_generation` of
	/// [`projection`](Self::projection).
	pub adopted_generation: String,
	/// Who decided this: a code of 1 to 128 ASCII letters, digits and characters of `_.-`.
	pub actor: String,
	/// Why: a code of 1 to 64 characters from the same set.
	pub reason: String,
}
impl InterestReconciliation {
	/// Checks that the projection, the revisions and the generations fit together.
	///
	/// # Errors
	/// Returns an error if the projection, revisions, generation witnesses, actor, or reason are invalid.
	pub fn validate(&self) -> Result<()> {
		self.projection.validate()?;
		let digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
		let code = |s: &str, max: usize| {
			!s.is_empty()
				&& s.len() <= max
				&& s.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
		};
		ensure!(
			self.expected_policy_revision > 0 && self.expected_interest_revision > 0,
			"reconciliation requires positive expected revisions"
		);
		ensure!(
			digest(&self.previous_generation)
				&& digest(&self.adopted_generation)
				&& self.previous_generation != self.adopted_generation
				&& self.projection.source_generation == self.adopted_generation,
			"reconciliation generations do not match reviewed projection"
		);
		ensure!(
			code(&self.actor, 128) && code(&self.reason, 64),
			"reconciliation actor/reason require bounded codes"
		);
		Ok(())
	}
}
/// Accepts an interest of another generation, after an operator has reviewed it.
///
/// The decision goes into a history together with the old and the new interest. Background work
/// and eviction are possible again afterwards.
///
/// # Errors
/// Returns an error for an invalid reconciliation request or if the database refuses the
/// update.
pub async fn reconcile_interest(
	db: &mut PgConnection,
	request: &InterestReconciliation,
) -> Result<Value> {
	request.validate()?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let result = sqlx::query_scalar("SELECT edda_cache.reconcile_interest($1,$2,$3,$4,$5,$6,$7)")
		.bind(serde_json::to_value(&request.projection)?)
		.bind(request.expected_policy_revision)
		.bind(request.expected_interest_revision)
		.bind(&request.previous_generation)
		.bind(&request.adopted_generation)
		.bind(&request.actor)
		.bind(&request.reason)
		.fetch_one(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(result)
}
/// Lists the last decisions about generations as JSON, newest first, without positions.
///
/// `limit` is 1 to 100.
///
/// # Errors
/// Returns an error if the history limit is invalid or the history query fails.
pub async fn interest_reconciliations(db: &mut PgConnection, limit: u32) -> Result<Value> {
	ensure!((1..=100).contains(&limit), "audit limit must be 1..100");
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	let rows = sqlx::query(
		"SELECT id,commander_id,policy_revision,previous_interest_revision,\
		adopted_interest_revision,previous_projection->>'source_generation' \
		AS previous_generation,adopted_projection->>'source_generation' \
		AS adopted_generation,actor,reason,operator_login,reconciled_at::text \
		AS reconciled_at FROM edda_cache.interest_reconciliation \
		ORDER BY id DESC LIMIT $1",
	)
	.bind(i64::from(limit) + 1)
	.fetch_all(&mut *tx)
	.await?;
	let has_more = rows.len() > limit as usize;
	let history = rows
		.into_iter()
		.take(limit as usize)
		.map(|r| {
			json!({
				"audit_id":r.get::<i64, _>("id"),
				"commander_id":r.get::<String, _>("commander_id"),
				"policy_revision":r.get::<i64, _>("policy_revision"),
				"previous_interest_revision":r.get::<i64, _>("previous_interest_revision"),
				"adopted_interest_revision":r.get::<i64, _>("adopted_interest_revision"),
				"previous_generation":r.get::<String, _>("previous_generation"),
				"adopted_generation":r.get::<String, _>("adopted_generation"),
				"actor":r.get::<String, _>("actor"),
				"reason":r.get::<String, _>("reason"),
				"operator_login":r.get::<String, _>("operator_login"),
				"reconciled_at":r.get::<String, _>("reconciled_at")
			})
		})
		.collect::<Vec<_>>();
	tx.commit().await?;
	Ok(
		json!({"history":history,"has_more":has_more,"limit":limit,"capacity":4096,"privacy":"projection coordinates and source times retained privately; omitted from \
			operator history output"}),
	)
}
pub(super) async fn interest(
	db: &mut PgConnection,
	policy: &Policy,
) -> Result<Option<CoarseInterest>> {
	let value: Option<Value> =
		sqlx::query_scalar("SELECT projection FROM edda_cache.interest WHERE commander_id=$1")
			.bind(policy.commander_id.as_str())
			.fetch_optional(db)
			.await?;
	value
		.map(serde_json::from_value)
		.transpose()
		.map_err(Into::into)
}
pub(super) fn stale(value: &CoarseInterest, policy: &Policy) -> bool {
	value.transport_gap
		|| value
			.observed_at
			.as_deref()
			.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
			.is_none_or(|time| {
				let age = chrono::Utc::now().signed_duration_since(time);
				age.num_seconds() < 0 || age.num_seconds() > i64::from(policy.stale_after_seconds)
			})
}
