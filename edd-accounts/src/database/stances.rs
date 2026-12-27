//! Whom commanders support or oppose. Each statement names the account whose list it is.
//!
//! As for bookmarks, everything is checked before it gets here, because PostgreSQL logs the whole
//! row when a check of the table refuses it.
use super::{Database, lock_account, unavailable};
use crate::{failure::Failure, stances::Stance};
use sqlx::{PgExecutor, types::Json};
use uuid::Uuid;

async fn read(
	db: impl PgExecutor<'_>,
	account: Uuid,
	commander: &str,
) -> Result<Vec<Stance>, Failure> {
	let list: Vec<Json<Stance>> = sqlx::query_scalar(
		"SELECT jsonb_build_object('kind', kind, 'name', name, 'stance', stance)
		FROM edd_account.stance WHERE account_id = $1 AND commander = $2
		ORDER BY array_position(ARRAY['power', 'superpower', 'faction'], kind), name COLLATE \"C\"",
	)
	.bind(account)
	.bind(commander)
	.fetch_all(db)
	.await
	.map_err(unavailable)?;
	Ok(list.into_iter().map(|Json(one)| one).collect())
}

impl Database {
	pub(crate) async fn stances(
		&self,
		account: Uuid,
		commander: &str,
	) -> Result<Vec<Stance>, Failure> {
		read(&self.0, account, commander).await
	}

	/// Replaces the list with what `change` makes of it. The changes of one account happen one
	/// after another.
	pub(crate) async fn change_stances(
		&self,
		account: Uuid,
		commander: &str,
		change: impl FnOnce(Vec<Stance>) -> Result<Vec<Stance>, Failure>,
	) -> Result<Vec<Stance>, Failure> {
		let mut tx = self.0.begin().await.map_err(unavailable)?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		let list = change(read(&mut *tx, account, commander).await?)?;
		sqlx::query("DELETE FROM edd_account.stance WHERE account_id = $1 AND commander = $2")
			.bind(account)
			.bind(commander)
			.execute(&mut *tx)
			.await
			.map_err(unavailable)?;
		sqlx::query(
			"INSERT INTO edd_account.stance(account_id, commander, kind, name, stance)
			SELECT $1, $2, kind, name, stance
			FROM jsonb_to_recordset($3) AS new(kind text, name text, stance text)",
		)
		.bind(account)
		.bind(commander)
		.bind(Json(&list))
		.execute(&mut *tx)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(list)
	}
}
