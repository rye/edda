//! Policy replacement and frozen-interest invalidation.
use super::{
	Connection, Context, PgConnection, Policy, Result, Row, Value, digest, ensure, json, lock,
	retention,
};
/// Reads the policy of the cache and its revision.
///
/// # Errors
/// Returns an error if the policy is absent, invalid, or unreadable.
pub async fn read_policy(db: &mut PgConnection) -> Result<(Policy, i64)> {
	let row = sqlx::query("SELECT revision,config FROM edda_cache.policy WHERE singleton")
		.fetch_optional(db)
		.await?
		.context(
			"there is no cache policy yet; \"eddington catalog cache configure\" stores one",
		)?;
	let policy: Policy = serde_json::from_value(row.get("config"))?;
	policy.validate()?;
	Ok((policy, row.get("revision")))
}
/// Stores a new policy, if the stored one still has the expected revision.
///
/// Pass `None` for the first policy, and afterwards the revision that [`read_policy`] returns.
/// The commander cannot be changed.
///
/// A new policy ends all active demands, whose senders have to ask again. The protection has to
/// be renewed too, which the next [`tick`](crate::tick) does.
///
/// # Errors
/// Returns an error if the policy is invalid, its revision check fails, or the database
/// refuses the update.
pub async fn configure(
	db: &mut PgConnection,
	policy: &Policy,
	expected_revision: Option<i64>,
) -> Result<Value> {
	policy.validate()?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let old =
		sqlx::query("SELECT revision,config FROM edda_cache.policy WHERE singleton FOR UPDATE")
			.fetch_optional(&mut *tx)
			.await?;
	let revision = if let Some(old) = old {
		let n: i64 = old.get("revision");
		ensure!(
			expected_revision == Some(n),
			"--expected-revision is not the revision of the present cache policy; \"eddington catalog cache status\" shows that"
		);
		let old: Policy = serde_json::from_value(old.get("config"))?;
		ensure!(
			old.commander_id == policy.commander_id,
			"the new cache policy has another commander than the present one, which cannot be changed"
		);
		n + 1
	} else {
		ensure!(
			expected_revision.is_none() || expected_revision == Some(0),
			"there is no cache policy yet, so leave out --expected-revision"
		);
		1
	};
	// Existing demands freeze their policy; replacing configuration expires that
	// intent and withdraws pending priority in the same cross-owner transaction.
	let expired: Vec<String> = sqlx::query_scalar(
		"UPDATE edda_cache.demand \
		SET state='expired',expires_at=least(expires_at,clock_timestamp()) \
		WHERE state='active' RETURNING id",
	)
	.fetch_all(&mut *tx)
	.await?;
	let mut keys = expired
		.iter()
		.map(|id| demand_interest(id))
		.collect::<Vec<_>>();
	keys.push(background_interest(policy));
	edd_ingestion::withdraw_interests(&mut tx, &keys).await?;
	sqlx::query(
		"INSERT INTO edda_cache.policy(singleton,revision,config) \
		VALUES(true,$1,$2) ON CONFLICT(singleton) DO UPDATE \
		SET revision=EXCLUDED.revision,config=EXCLUDED.config,\
		changed_at=clock_timestamp()",
	)
	.bind(revision)
	.bind(serde_json::to_value(policy)?)
	.execute(&mut *tx)
	.await?;
	retention::invalidate_guards_in_transaction(&mut tx).await?;
	tx.commit().await?;
	Ok(json!({
		"policy_revision":revision,
		"policy_version":policy.version,
		"expired_demands":expired.len(),
		"eviction_enabled":policy.allow_eviction
	}))
}
pub(super) fn demand_interest(id: &str) -> String {
	digest(format!("cache-demand:{id}").as_bytes())
}
pub(super) fn background_interest(policy: &Policy) -> String {
	digest(format!("cache-background:{}", policy.commander_id.as_str()).as_bytes())
}
