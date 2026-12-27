//! Bookmarks. Each statement names the account whose bookmarks it reads or changes.
use super::{Database, lock_account, unavailable};
use crate::{
	bookmarks::{BookmarkEdit, MOST_BOOKMARKS},
	failure::Failure,
};
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction, types::Json};
use uuid::Uuid;

const BOOKMARK: &str = "b.place, b.name, b.system_address, b.system_name, b.position, b.title,
	b.note, b.color, b.tags, extract(epoch FROM b.added_at)::bigint AS added_at_unix";

/// A bookmark, as its owner sees it.
#[derive(Debug, Serialize, FromRow)]
pub struct Bookmark {
	place: String,
	name: String,
	system_address: Option<String>,
	system_name: Option<String>,
	position: Option<Vec<f64>>,
	title: String,
	note: String,
	color: String,
	tags: Vec<String>,
	added_at_unix: i64,
}

/// The table refuses what no single request shows, such as one tag too many.
fn refused(error: sqlx::Error) -> Failure {
	match error.as_database_error() {
		Some(cause) if cause.is_check_violation() => Failure::Invalid,
		_ => unavailable(error),
	}
}

impl Database {
	/// Changes to one account's bookmarks happen one after another.
	async fn own(&self, account: Uuid) -> Result<Transaction<'_, Postgres>, Failure> {
		let mut tx = self.0.begin().await.map_err(unavailable)?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		Ok(tx)
	}

	pub(crate) async fn bookmarks(&self, account: Uuid) -> Result<Vec<Bookmark>, Failure> {
		sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT {BOOKMARK} FROM edd_account.bookmark b WHERE account_id = $1
			ORDER BY b.added_at DESC, b.place"
		)))
		.bind(account)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	pub(crate) async fn add_bookmarks(
		&self,
		account: Uuid,
		places: &[&str],
		new: serde_json::Value,
	) -> Result<Vec<Bookmark>, Failure> {
		let mut tx = self.own(account).await?;
		sqlx::query(
			"INSERT INTO edd_account.bookmark(account_id, place, name, system_address, system_name,
				position, title, note, color, tags, added_at)
			SELECT $1, place, name, system_address, system_name, position, title, note, color, tags,
				least(now(), coalesce(to_timestamp(added_at_unix), now()))
			FROM jsonb_to_recordset($2) AS new(place text, name text, system_address text,
				system_name text, position double precision[], title text, note text, color text,
				tags text[], added_at_unix bigint)
			ON CONFLICT DO NOTHING",
		)
		.bind(account)
		.bind(Json(new))
		.execute(&mut *tx)
		.await
		.map_err(refused)?;
		let count: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edd_account.bookmark WHERE account_id = $1")
				.bind(account)
				.fetch_one(&mut *tx)
				.await
				.map_err(unavailable)?;
		if usize::try_from(count).is_ok_and(|count| count > MOST_BOOKMARKS) {
			return Err(Failure::TooManyBookmarks);
		}
		let kept = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT {BOOKMARK} FROM edd_account.bookmark b WHERE account_id = $1 AND place = ANY($2)"
		)))
		.bind(account)
		.bind(places)
		.fetch_all(&mut *tx)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(kept)
	}

	pub(crate) async fn change_bookmarks(
		&self,
		account: Uuid,
		edit: &BookmarkEdit,
	) -> Result<Vec<Bookmark>, Failure> {
		let mut tx = self.own(account).await?;
		let changed = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"UPDATE edd_account.bookmark b SET title = coalesce($3, title), note = coalesce($4, note),
				color = coalesce($5, color),
				tags = ARRAY(SELECT tag FROM (
						SELECT DISTINCT ON (lower(tag)) tag, at
						FROM unnest(b.tags || $6::text[]) WITH ORDINALITY AS t(tag, at)
						WHERE lower(tag) <> ALL(SELECT lower(gone) FROM unnest($7::text[]) AS gone)
						ORDER BY lower(tag), at) AS kept
					ORDER BY at)
			WHERE account_id = $1 AND place = ANY($2) RETURNING {BOOKMARK}"
		)))
		.bind(account)
		.bind(&edit.places)
		.bind(&edit.title)
		.bind(&edit.note)
		.bind(edit.color)
		.bind(&edit.add_tags)
		.bind(&edit.remove_tags)
		.fetch_all(&mut *tx)
		.await
		.map_err(refused)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(changed)
	}

	pub(crate) async fn remove_bookmarks(
		&self,
		account: Uuid,
		places: &[String],
	) -> Result<(), Failure> {
		let mut tx = self.own(account).await?;
		sqlx::query("DELETE FROM edd_account.bookmark WHERE account_id = $1 AND place = ANY($2)")
			.bind(account)
			.bind(places)
			.execute(&mut *tx)
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}
}
