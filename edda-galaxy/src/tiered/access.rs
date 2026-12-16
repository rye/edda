//! Explicit operator grants. No role creation, credentials, SET ROLE or activation.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "nested proofs share the parent storage interfaces and fixture imports"
	)
)]
use super::*;

/// # Errors
/// Returns an error if the role fails the reader checks or a database command fails.
pub async fn grant_query_reader(db: &mut PgConnection, role: &str) -> Result<()> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let safe: bool = sqlx::query_scalar("WITH RECURSIVE reachable(oid) AS (SELECT oid FROM pg_roles WHERE rolname=$1 UNION SELECT m.roleid FROM pg_auth_members m JOIN reachable r ON m.member=r.oid) SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1) AND NOT EXISTS(SELECT 1 FROM reachable r JOIN pg_roles p ON p.oid=r.oid WHERE p.rolsuper OR p.rolcreatedb OR p.rolcreaterole OR p.rolreplication OR p.rolbypassrls OR p.rolname LIKE 'pg\\_%' ESCAPE '\\')")
		.bind(role).fetch_one(&mut *db).await?;
	ensure!(
		safe,
		"query reader must be an existing restricted role with no administrative memberships"
	);
	let quoted = format!("\"{}\"", role.replace('"', "\"\""));
	let mut tx = db.begin().await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"GRANT USAGE ON SCHEMA edda_galaxy,edda_galaxy_v1,edda_market TO {quoted};
		 GRANT SELECT ON edda_galaxy.migration TO {quoted};
		 GRANT SELECT ON ALL TABLES IN SCHEMA edda_galaxy_v1 TO {quoted};
		 GRANT SELECT ON edda_market.current,edda_market.retained_history,edda_market.head,edda_market.position,edda_market.identity,edda_market.access,edda_market.station_context,edda_market.control TO {quoted};
		 GRANT EXECUTE ON FUNCTION edda_market.effective_now(),edda_market.age_cutoff() TO {quoted};
		 GRANT UPDATE(last_access) ON edda_market.access TO {quoted};
		 GRANT UPDATE(clock_high_water) ON edda_market.control TO {quoted};"
	))).execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(())
}

mod import_writer;
pub use import_writer::{audit_import_writer, grant_import_writer};
