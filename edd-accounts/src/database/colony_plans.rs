//! Plans for colonies. Each statement names the account whose plans it reads or changes.
use super::{Database, unavailable};
use crate::{
	colony_plans::{MOST_COLONY_PLANS, Saved},
	failure::Failure,
};
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction, types::Json};
use uuid::Uuid;

/// A colony plan as its owner sees it, to send to the browser as JSON.
///
/// It has the `plan`, and its `revision` for the next
/// [`ColonyPlanChange`](crate::ColonyPlanChange).
#[derive(Debug, PartialEq, Eq, Serialize, FromRow)]
pub struct ColonyPlan {
	revision: Uuid,
	#[sqlx(rename = "content")]
	plan: Json<serde_json::Value>,
}

async fn kept(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
	plan: &str,
) -> Result<Option<ColonyPlan>, Failure> {
	sqlx::query_as(
		"SELECT revision, content FROM edd_account.colony_plan \
		WHERE account_id = $1 AND plan_id = $2",
	)
	.bind(account)
	.bind(plan)
	.fetch_optional(&mut **tx)
	.await
	.map_err(unavailable)
}

impl Database {
	pub(crate) async fn colony_plans(&self, account: Uuid) -> Result<Vec<ColonyPlan>, Failure> {
		sqlx::query_as(
			"SELECT revision, content FROM edd_account.colony_plan WHERE account_id = $1
			ORDER BY content->>'updated_at' DESC, plan_id",
		)
		.bind(account)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	/// Keeps a plan in place of the revision `was`, or as a new one if there is none.
	pub(crate) async fn save_colony_plan(
		&self,
		account: Uuid,
		plan: &str,
		was: Option<Uuid>,
		revision: Uuid,
		content: serde_json::Value,
	) -> Result<Saved, Failure> {
		let mut tx = self.own(account).await?;
		let now = kept(&mut tx, account, plan).await?;
		let there = now.as_ref().map(|now| now.revision);
		// The same request again, because its answer was lost.
		if there == Some(revision) {
			return Ok(Saved::Yes);
		}
		if there != was {
			return Ok(Saved::ChangedElsewhere(now));
		}
		if there.is_none() {
			let count: i64 = sqlx::query_scalar(
				"SELECT count(*) FROM edd_account.colony_plan WHERE account_id = $1",
			)
			.bind(account)
			.fetch_one(&mut *tx)
			.await
			.map_err(unavailable)?;
			if usize::try_from(count).is_ok_and(|count| count >= MOST_COLONY_PLANS) {
				return Err(Failure::TooManyColonyPlans);
			}
		}
		sqlx::query(
			"INSERT INTO edd_account.colony_plan(account_id, plan_id, revision, content)
			VALUES ($1, $2, $3, $4)
			ON CONFLICT (account_id, plan_id) DO UPDATE
			SET revision = excluded.revision, content = excluded.content",
		)
		.bind(account)
		.bind(plan)
		.bind(revision)
		.bind(Json(content))
		.execute(&mut *tx)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(Saved::Yes)
	}

	/// Removes the revision `was` of a plan. One that is not there is removed already.
	pub(crate) async fn remove_colony_plan(
		&self,
		account: Uuid,
		plan: &str,
		was: Uuid,
	) -> Result<Saved, Failure> {
		let mut tx = self.own(account).await?;
		let now = kept(&mut tx, account, plan).await?;
		if now.as_ref().is_some_and(|now| now.revision != was) {
			return Ok(Saved::ChangedElsewhere(now));
		}
		sqlx::query("DELETE FROM edd_account.colony_plan WHERE account_id = $1 AND plan_id = $2")
			.bind(account)
			.bind(plan)
			.execute(&mut *tx)
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(Saved::Yes)
	}
}
