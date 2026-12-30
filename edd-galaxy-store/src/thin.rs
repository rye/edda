//! Keeping one value a day of old history.
use anyhow::Result;
use sqlx::{Connection, PgConnection};

/// Days for which every change stays.
pub const DAYS_KEPT: i32 = 30;
const TASK: &str = "thin history";

/// Thins the history of the days that ended more than `kept` days ago.
///
/// It skips the days that are already done. Of each remaining day it keeps the last
/// change, which is the value that the next day starts with. Days are in UTC. Returns how
/// many rows it deleted.
///
/// # Errors
/// Returns an error if a statement fails. The days before are done then.
pub async fn thin_history(db: &mut PgConnection, kept: i32) -> Result<u64> {
	// No source reports changes from long before the first load. What is older is
	// the one value that a history starts with.
	let days: Vec<i64> = sqlx::query_scalar(
		"SELECT generate_series(
				coalesce((SELECT max(step) + 1 FROM galaxy.progress WHERE task = $1),
					(SELECT floor(extract(epoch FROM min(applied_at)) / 86400)::bigint - 90 FROM galaxy.migration)),
				floor(extract(epoch FROM now()) / 86400)::bigint - $2 - 1)",
	)
	.bind(TASK)
	.bind(kept.max(1))
	.fetch_all(&mut *db)
	.await?;
	let mut deleted = 0;
	for day in days {
		let mut tx = db.begin().await?;
		for (table, key) in [
			("price_history", "station_id, commodity_id"),
			("influence_history", "system_address, faction_id"),
		] {
			let statement = format!(
				"WITH gone AS (
					SELECT ctid AS place, row_number() OVER (PARTITION BY {key} ORDER BY changed_at DESC) AS newness
					FROM galaxy.{table}
					WHERE changed_at >= to_timestamp($1 * 86400) AND changed_at < to_timestamp(($1 + 1) * 86400)
				)
				DELETE FROM galaxy.{table} WHERE ctid IN (SELECT place FROM gone WHERE newness > 1)"
			);
			deleted += sqlx::query(sqlx::AssertSqlSafe(statement))
				.bind(day)
				.execute(&mut *tx)
				.await?
				.rows_affected();
		}
		sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, $2)")
			.bind(TASK)
			.bind(day)
			.execute(&mut *tx)
			.await?;
		tx.commit().await?;
	}
	Ok(deleted)
}
