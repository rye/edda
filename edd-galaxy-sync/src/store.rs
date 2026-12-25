//! The typed tables of the `galaxy` schema, which messages, dumps and archives
//! go to.
use anyhow::Result;
use edd_galaxy_store::{install, is_ready};
use serde_json::{Value, json};
use sqlx::PgConnection;

/// Creates both schemas, or brings them up to date with this program.
pub(crate) async fn migrate(db: &mut PgConnection) -> Result<()> {
	edd_galaxy::migrate(db).await?;
	install(db).await
}

/// How far the tables are, if they exist.
pub(crate) async fn status(db: &mut PgConnection) -> Result<Value> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('galaxy.source_position') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	// A newer program may need a change to the schema first.
	let ready = is_ready(db).await?;
	let tables: Option<Value> = if exists {
		// Exact counts would read whole tables.
		sqlx::query_scalar(
			"SELECT jsonb_build_object(
				'messages_through', max(position) FILTER (WHERE source = 'eddn'),
				'messages_at', max(updated_at) FILTER (WHERE source = 'eddn'),
				'dumps', count(*) FILTER (WHERE source LIKE 'spansh %' AND position > 0),
				'dumps_left_out', count(*) FILTER (WHERE source LIKE 'spansh %' AND position = 0),
				'estimated_rows', (SELECT jsonb_object_agg(relname, greatest(reltuples, 0)::bigint)
					FROM pg_class WHERE relnamespace = 'galaxy'::regnamespace
						AND relname IN ('system', 'body', 'station', 'market')),
				'bytes', (SELECT sum(pg_total_relation_size(oid))
					FROM pg_class WHERE relnamespace = 'galaxy'::regnamespace AND relkind = 'r'))
			FROM galaxy.source_position",
		)
		.fetch_one(db)
		.await?
	} else {
		None
	};
	Ok(json!({"galaxy":{"ready":ready,"tables":tables}}))
}
