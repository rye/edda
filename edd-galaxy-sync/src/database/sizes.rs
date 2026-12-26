use super::Connection;
use anyhow::Result;

/// Bytes of one table.
#[derive(sqlx::FromRow)]
pub(crate) struct Relation {
	pub(crate) name: String,
	/// The table alone.
	pub(crate) main: i64,
	/// With its TOAST table and maps.
	pub(crate) table: i64,
	pub(crate) indexes: i64,
}

/// The tables of both schemas, by name.
pub(crate) async fn relations(db: &mut Connection) -> Result<Vec<Relation>> {
	Ok(sqlx::query_as(
		r#"SELECT n.nspname||'.'||c.relname AS name,
			pg_relation_size(c.oid)::bigint AS main,
			pg_table_size(c.oid)::bigint AS "table",
			pg_indexes_size(c.oid)::bigint AS indexes
		FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
		WHERE n.nspname IN ('galaxy','edda_galaxy') AND c.relkind IN ('r','m')
		ORDER BY n.nspname,c.relname"#,
	)
	.fetch_all(db)
	.await?)
}

pub(crate) async fn database(db: &mut Connection) -> Result<i64> {
	Ok(
		sqlx::query_scalar("SELECT pg_database_size(current_database())")
			.fetch_one(db)
			.await?,
	)
}

/// The same, but gives up after 200 milliseconds, as does everything after it on this
/// connection.
pub(crate) async fn database_soon(db: &mut Connection) -> Result<i64> {
	sqlx::query("SET statement_timeout = '200ms'")
		.execute(&mut *db)
		.await?;
	database(db).await
}
