//! Collectors that people approved, and the commanders that they report.
use super::{Account, Database, SessionRow, check_session, lock_account, record, unavailable};
use crate::{
	failure::Failure,
	permission::{Operation, Resource},
	secret::TokenHash,
};
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction, types::Json};
use uuid::Uuid;

/// A collector that asks to be paired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewCollector {
	/// Tells it from other collectors with the same name.
	pub(crate) installation: Uuid,
	pub(crate) name: String,
}

/// The holder of a valid credential.
#[derive(Clone, Debug, FromRow)]
pub(crate) struct PairedCollector {
	pub(crate) id: Uuid,
	pub(crate) name: String,
	/// The API's IDs of its commanders.
	pub(crate) commanders: Vec<String>,
	is_stale: bool,
}

/// What is known of a commander that a collector reported.
#[derive(Debug, FromRow)]
pub(crate) struct Reported {
	pub(crate) commander: Option<String>,
	pub(crate) is_accepted: Option<bool>,
}

/// A commander that is here because someone accepted it.
#[derive(Clone, Debug, FromRow)]
pub(crate) struct Added {
	pub(crate) commander: String,
	pub(crate) name: String,
	pub(crate) collector: String,
}

/// A collector, as its users see it.
#[derive(Debug, Serialize, FromRow)]
pub(crate) struct CollectorRow {
	id: Uuid,
	name: String,
	approved_by: String,
	approved_at_unix: i64,
	last_used_at_unix: Option<i64>,
	is_revoked: bool,
	commanders: Json<serde_json::Value>,
}

const LIST: &str = "SELECT c.id, c.name, a.name AS approved_by,
		extract(epoch FROM c.approved_at)::bigint AS approved_at_unix,
		extract(epoch FROM c.last_used_at)::bigint AS last_used_at_unix,
		c.token_hash IS NULL AS is_revoked,
		(SELECT coalesce(json_agg(json_build_object('frontier_id', m.frontier_id,
				'name', m.name, 'commander', m.commander, 'is_accepted', m.is_accepted)
				ORDER BY m.reported_at, m.frontier_id), '[]'::json)
			FROM edd_account.collector_commander m WHERE m.collector_id = c.id) AS commanders
	FROM edd_account.collector c JOIN edd_account.account a ON a.id = c.approved_by
	WHERE $1 IS NULL OR c.approved_by = $1 ORDER BY c.approved_at DESC, c.id";

/// The user, whose rights may have changed since the request arrived.
async fn lock_user(
	tx: &mut Transaction<'_, Postgres>,
	session: &SessionRow,
) -> Result<Account, Failure> {
	let account = lock_account(tx, session.account.id)
		.await
		.map_err(unavailable)?
		.ok_or(Failure::SignedOut)?;
	check_session(tx, session).await?;
	Ok(account)
}

/// A collector that the user may change, and who approved it. Others get the same answer
/// as for one that doesn't exist.
async fn lock_collector(
	tx: &mut Transaction<'_, Postgres>,
	account: &Account,
	collector: Uuid,
) -> Result<Uuid, Failure> {
	let owner: Option<Uuid> = sqlx::query_scalar(
		"SELECT approved_by FROM edd_account.collector WHERE id = $1 FOR UPDATE",
	)
	.bind(collector)
	.fetch_optional(&mut **tx)
	.await
	.map_err(unavailable)?;
	owner
		.filter(|owner| account.can(Operation::Change, Resource::Collector(*owner)))
		.ok_or(Failure::NotFound)
}

impl Database {
	/// Stores the credential of an approved collector. Any earlier one stops working.
	/// Returns the account that approved it.
	pub(crate) async fn pair(
		&self,
		collector: &NewCollector,
		token: TokenHash,
		by: Uuid,
	) -> Result<Account, Failure> {
		let mut tx = self.begin().await?;
		// The account may have been disabled since.
		let account = lock_account(&mut tx, by)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::CollectorRefused)?;
		let owner: Option<Uuid> = sqlx::query_scalar(
			"SELECT approved_by FROM edd_account.collector \
			WHERE installation = $1 FOR UPDATE",
		)
		.bind(collector.installation)
		.fetch_optional(&mut *tx)
		.await
		.map_err(unavailable)?;
		let owner = owner.unwrap_or(by);
		if !account.can(Operation::Change, Resource::Collector(owner)) {
			return Err(Failure::CollectorRefused);
		}
		// Someone else may have paired it for the first time just now.
		let stored = sqlx::query(
			"INSERT INTO edd_account.collector AS c (installation, name, token_hash, approved_by)
			VALUES ($1, $2, $3, $4) ON CONFLICT (installation) DO UPDATE SET name = excluded.name,
				token_hash = excluded.token_hash, approved_by = excluded.approved_by,
				approved_at = now(), last_used_at = NULL
				WHERE c.approved_by = $5",
		)
		.bind(collector.installation)
		.bind(&collector.name)
		.bind(token.as_bytes())
		.bind(by)
		.bind(owner)
		.execute(&mut *tx)
		.await
		.map_err(unavailable)?;
		if stored.rows_affected() == 0 {
			return Err(Failure::CollectorRefused);
		}
		record(
			&mut tx,
			by,
			Some(by),
			"collector_paired",
			Some(&collector.name),
		)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(account)
	}

	/// The collector that a credential belongs to, while its approver has access.
	pub(crate) async fn collector(
		&self,
		token: TokenHash,
	) -> Result<Option<PairedCollector>, Failure> {
		let row: Option<PairedCollector> = sqlx::query_as(
			"SELECT c.id, c.name, array(SELECT m.commander FROM edd_account.collector_commander m
					WHERE m.collector_id = c.id AND m.commander IS NOT NULL) AS commanders,
				c.last_used_at IS NULL OR c.last_used_at < now() - interval '1 minute' AS is_stale
			FROM edd_account.collector c JOIN edd_account.account a ON a.id = c.approved_by
			WHERE c.token_hash = $1 AND a.disabled_at IS NULL",
		)
		.bind(token.as_bytes())
		.fetch_optional(&self.0)
		.await
		.map_err(unavailable)?;
		if let Some(row) = &row
			&& row.is_stale
		{
			sqlx::query("UPDATE edd_account.collector SET last_used_at = now() WHERE id = $1")
				.bind(row.id)
				.execute(&self.0)
				.await
				.map_err(unavailable)?;
		}
		Ok(row)
	}

	/// Who approved this collector before.
	pub(crate) async fn paired_by(&self, installation: Uuid) -> Result<Option<Uuid>, Failure> {
		sqlx::query_scalar("SELECT approved_by FROM edd_account.collector WHERE installation = $1")
			.bind(installation)
			.fetch_optional(&self.0)
			.await
			.map_err(unavailable)
	}

	/// The collectors that an account approved, or all of them.
	pub(crate) async fn collectors(
		&self,
		account: Option<Uuid>,
	) -> Result<Vec<CollectorRow>, Failure> {
		sqlx::query_as(LIST)
			.bind(account)
			.fetch_all(&self.0)
			.await
			.map_err(unavailable)
	}

	/// Notes that a collector's journal names a commander. No collector has more than 64.
	pub(crate) async fn report_commander(
		&self,
		collector: Uuid,
		frontier_id: &str,
		name: &str,
	) -> Result<Reported, Failure> {
		sqlx::query_as(
			"INSERT INTO edd_account.collector_commander AS m (collector_id, frontier_id, name)
			SELECT $1, $2, $3 WHERE (SELECT count(*) FROM edd_account.collector_commander
				WHERE collector_id = $1 AND frontier_id <> $2) < 64
			ON CONFLICT (collector_id, frontier_id) DO UPDATE SET name = excluded.name
			RETURNING m.commander, m.is_accepted",
		)
		.bind(collector)
		.bind(frontier_id)
		.bind(name)
		.fetch_optional(&self.0)
		.await
		.map_err(unavailable)?
		.ok_or(Failure::TooManyCommanders)
	}

	/// Says which commander of the API gets the events. Returns false if that one
	/// belongs to another collector.
	pub(crate) async fn link_commander(
		&self,
		collector: Uuid,
		frontier_id: &str,
		commander: &str,
		is_added: bool,
	) -> Result<bool, Failure> {
		let result = sqlx::query(
			"UPDATE edd_account.collector_commander SET commander = $3, is_added = $4
			WHERE collector_id = $1 AND frontier_id = $2 AND commander IS NULL
				AND NOT EXISTS (SELECT FROM edd_account.collector_commander WHERE commander = $3)",
		)
		.bind(collector)
		.bind(frontier_id)
		.bind(commander)
		.bind(is_added)
		.execute(&self.0)
		.await;
		match result {
			Ok(done) => Ok(done.rows_affected() == 1),
			Err(sqlx::Error::Database(error)) if error.is_unique_violation() => Ok(false),
			Err(error) => Err(unavailable(error)),
		}
	}

	/// The commanders that the API keeps because someone accepted them.
	pub(crate) async fn added_commanders(&self) -> Result<Vec<Added>, Failure> {
		sqlx::query_as(
			"SELECT m.commander, m.name, c.name AS collector
			FROM edd_account.collector_commander m
			JOIN edd_account.collector c ON c.id = m.collector_id
			WHERE m.is_added ORDER BY m.reported_at, m.commander",
		)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	/// Accepts or declines a commander, which must be new.
	pub(crate) async fn answer_commander(
		&self,
		session: &SessionRow,
		collector: Uuid,
		frontier_id: &str,
		accept: bool,
	) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		let account = lock_user(&mut tx, session).await?;
		lock_collector(&mut tx, &account, collector).await?;
		let name: String = sqlx::query_scalar(
			"UPDATE edd_account.collector_commander SET is_accepted = $4, answered_by = $3
			WHERE collector_id = $1 AND frontier_id = $2 AND commander IS NULL RETURNING name",
		)
		.bind(collector)
		.bind(frontier_id)
		.bind(account.id)
		.bind(accept)
		.fetch_optional(&mut *tx)
		.await
		.map_err(unavailable)?
		.ok_or(Failure::NotFound)?;
		let kind = if accept {
			"commander_accepted"
		} else {
			"commander_declined"
		};
		record(&mut tx, account.id, Some(account.id), kind, Some(&name))
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}

	/// Ends a collector's credential. Its commanders and their history stay.
	pub(crate) async fn revoke_collector(
		&self,
		session: &SessionRow,
		collector: Uuid,
	) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		let account = lock_user(&mut tx, session).await?;
		let owner = lock_collector(&mut tx, &account, collector).await?;
		let name: String = sqlx::query_scalar(
			"UPDATE edd_account.collector SET token_hash = NULL
			WHERE id = $1 AND token_hash IS NOT NULL RETURNING name",
		)
		.bind(collector)
		.fetch_optional(&mut *tx)
		.await
		.map_err(unavailable)?
		.ok_or(Failure::NotFound)?;
		record(
			&mut tx,
			owner,
			Some(account.id),
			"collector_revoked",
			Some(&name),
		)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}
}
