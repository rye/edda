//! Public-reader startup capability audit. No runtime-role binding dependency,
//! migrations, SET ROLE or mutation. Membership is checked conservatively even
//! where NOINHERIT/SET options would currently hide a capability.
use anyhow::{Context, Result, ensure};
use sqlx::{
	Connection, PgConnection, PgPool, Row,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{future::Future, pin::Pin, time::Duration};

pub const MAX_READER_ROLES: usize = 64;

/// Ends a transaction that a request left open on a pooled connection, which a
/// request canceled during `BEGIN` can do. It counts only the time between two
/// statements, and is longer than the API lets a whole reader request take, so
/// it does not end a transaction that is in use.
pub const IDLE_TRANSACTION_TIMEOUT: (&str, &str) = ("idle_in_transaction_session_timeout", "10000");

pub type AdditionalReaderAudit =
	for<'a> fn(
		&'a mut PgConnection,
	) -> Pin<Box<dyn Future<Output = Result<(), sqlx::Error>> + Send + 'a>>;

#[derive(Clone, Copy)]
enum ReaderCheck {
	Public(&'static str),
	Additional(AdditionalReaderAudit),
}

impl ReaderCheck {
	async fn verify(self, db: &mut PgConnection) -> Result<(), sqlx::Error> {
		match self {
			// READ ONLY does not constrain later SET ROLE capabilities.
			Self::Public(error) => verify_public_reader(db)
				.await
				.map_err(|_| sqlx::Error::Protocol(error.into())),
			Self::Additional(audit) => audit(db).await,
		}
	}
}

fn public_reader_checks(
	audit_error: &'static str,
	additional_audit: Option<AdditionalReaderAudit>,
) -> [Option<ReaderCheck>; 2] {
	[
		Some(ReaderCheck::Public(audit_error)),
		additional_audit.map(ReaderCheck::Additional),
	]
}

/// Connect lazily with the public-reader limits and mandatory capability audit.
/// An adapter may add a narrower audit after the shared check succeeds.
#[must_use]
pub fn public_reader_pool(
	options: PgConnectOptions,
	audit_error: &'static str,
	additional_audit: Option<AdditionalReaderAudit>,
) -> PgPool {
	let options = options.options([
		("default_transaction_read_only", "on"),
		("statement_timeout", "5000"),
		IDLE_TRANSACTION_TIMEOUT,
		("search_path", "pg_catalog,public"),
	]);
	let checks = public_reader_checks(audit_error, additional_audit);
	PgPoolOptions::new()
		.max_connections(2)
		.acquire_timeout(Duration::from_secs(3))
		.after_connect(move |db, _| {
			Box::pin(async move {
				for check in checks.into_iter().flatten() {
					check.verify(db).await?;
				}
				Ok(())
			})
		})
		.connect_lazy_with(options)
}

/// Bounded startup audit of current/session identities and their complete
/// transitive membership closure. Login attributes are deliberately permitted:
/// the historical reader itself is LOGIN and may be inherited by another login.
///
/// # Errors
///
/// Returns an error if the capability audit fails, times out, or finds privileges outside the
/// reader's expected scope.
pub async fn verify_public_reader(db: &mut PgConnection) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(2), audit(db, false))
		.await
		.context("public reader capability audit deadline exceeded")?
}
/// Dedicated tiered-query role: the same closure/ownership/private-data audit,
/// plus exactly two bookkeeping UPDATE columns and an explicit read allowlist.
/// The legacy read-only audit is unchanged. This does not provision any grants.
///
/// # Errors
///
/// Returns an error if the capability audit fails, times out, or finds privileges outside the
/// reader's expected scope.
pub async fn verify_market_query_reader(db: &mut PgConnection) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(2), audit(db, true))
		.await
		.context("market query capability audit deadline exceeded")?
}
#[expect(
	clippy::too_many_lines,
	reason = "Role, relation and parameter checks share one restricted read transaction"
)]
async fn audit(db: &mut PgConnection, market: bool) -> Result<()> {
	edda_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='1500ms'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='250ms'")
		.execute(&mut *tx)
		.await?;
	let rows = sqlx::query(
		r"
WITH RECURSIVE reachable(oid) AS (
 SELECT oid FROM pg_catalog.pg_roles WHERE rolname IN(current_user,session_user)
 UNION
 SELECT m.roleid FROM pg_catalog.pg_auth_members m JOIN reachable r ON m.member=r.oid
)
SELECT r.oid::bigint AS role_id,r.rolname,
 (r.rolsuper OR r.rolcreatedb OR r.rolcreaterole OR r.rolreplication OR r.rolbypassrls
  OR r.rolname LIKE 'pg\_%' ESCAPE '\') AS elevated
FROM reachable q JOIN pg_catalog.pg_roles r ON r.oid=q.oid
ORDER BY r.oid LIMIT 65
",
	)
	.fetch_all(&mut *tx)
	.await?;
	ensure!(
		!rows.is_empty() && rows.len() <= MAX_READER_ROLES,
		"public reader role closure exceeds its finite audit bound"
	);
	ensure!(
		!rows.iter().any(|r| r.get::<bool, _>("elevated")),
		"public reader can reach an administrative or predefined role"
	);
	let names = rows
		.iter()
		.map(|r| r.get::<String, _>("rolname"))
		.collect::<Vec<_>>();
	let ids = rows
		.iter()
		.map(|r| r.get::<i64, _>("role_id"))
		.collect::<Vec<_>>();
	let wrong_mode: bool = sqlx::query_scalar(
		"SELECT pg_catalog.current_setting('session_replication_role')<>'origin'",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(!wrong_mode, "public reader requires origin session mode");
	if market {
		let temp_bound: bool = sqlx::query_scalar("SELECT coalesce((SELECT setting::bigint BETWEEN 0 AND 65536 FROM pg_catalog.pg_settings WHERE name='temp_file_limit' AND unit='kB'),false)")
			.fetch_one(&mut *tx).await?;
		ensure!(
			temp_bound,
			"tiered query requires an operator-set temp_file_limit of at most 64 MiB"
		);
	}
	let role_delegation:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE member::bigint=ANY($1::bigint[]) AND admin_option)").bind(&ids).fetch_one(&mut *tx).await?;
	ensure!(
		!role_delegation,
		"public reader can delegate role memberships"
	);

	// Check each reachable role explicitly. Effective privilege predicates on
	// only current_user would miss the precise NOINHERIT/SET ROLE case.
	let ddl_or_private_usage:bool=sqlx::query_scalar(r"
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 WHERE pg_catalog.has_database_privilege(s.role_name,pg_catalog.current_database(),'CREATE')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n
  WHERE n.nspname NOT IN('pg_catalog','information_schema')
    AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$'
    AND (pg_catalog.has_schema_privilege(s.role_name,n.oid,'CREATE')
     OR (n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander')
         AND pg_catalog.has_schema_privilege(s.role_name,n.oid,'USAGE')))))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_database WHERE datdba::bigint=ANY($2::bigint[]))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_tablespace WHERE spcowner::bigint=ANY($2::bigint[]))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspowner::bigint=ANY($2::bigint[]) AND nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
   WHERE c.relowner::bigint=ANY($2::bigint[]) AND n.nspname NOT IN('pg_catalog','information_schema') AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
   WHERE p.proowner::bigint=ANY($2::bigint[]) AND n.nspname NOT IN('pg_catalog','information_schema') AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
").bind(&names).bind(&ids).fetch_one(&mut *tx).await?;
	ensure!(
		!ddl_or_private_usage,
		"public reader has DDL, ownership or private schema capabilities"
	);
	let relation_capability:bool=sqlx::query_scalar(r"
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 JOIN pg_catalog.pg_class c ON true JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
 WHERE n.nspname NOT IN('pg_catalog','information_schema') AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$'
 AND CASE WHEN c.relkind IN('r','p','v','m','f') THEN (
   pg_catalog.has_table_privilege(s.role_name,c.oid,'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER')
   OR pg_catalog.has_any_column_privilege(s.role_name,c.oid,'INSERT,REFERENCES')
   OR EXISTS(SELECT 1 FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    AND pg_catalog.has_column_privilege(s.role_name,c.oid,a.attnum,'UPDATE')
    AND NOT($2 AND n.nspname='edda_market' AND
     ((c.relname='access' AND a.attname='last_access') OR (c.relname='control' AND a.attname='clock_high_water'))))
   OR ($2 AND pg_catalog.has_any_column_privilege(s.role_name,c.oid,'SELECT') AND NOT(
    n.nspname IN('edda_galaxy_v1','galaxy') OR (n.nspname='edda_galaxy' AND c.relname='migration') OR
    (n.nspname='edda_market' AND c.relname IN('current','retained_history','head','position','identity','access','station_context','control'))))
   OR ((n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander')
        OR (n.nspname='edda_catalog' AND c.relname='source_sphere'))
       AND pg_catalog.has_any_column_privilege(s.role_name,c.oid,'SELECT')))
 WHEN c.relkind='S' THEN (pg_catalog.has_sequence_privilege(s.role_name,c.oid,'USAGE,UPDATE')
   OR (n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander')
       AND pg_catalog.has_sequence_privilege(s.role_name,c.oid,'SELECT')))
 ELSE false END)
").bind(&names).bind(market).fetch_one(&mut *tx).await?;
	ensure!(
		!relation_capability,
		"public reader has mutation or private relation capabilities"
	);
	let delegation:bool=sqlx::query_scalar(r"
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 WHERE pg_catalog.has_database_privilege(s.role_name,pg_catalog.current_database(),'CREATE WITH GRANT OPTION,CONNECT WITH GRANT OPTION,TEMPORARY WITH GRANT OPTION')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$'
    AND pg_catalog.has_schema_privilege(s.role_name,n.oid,'CREATE WITH GRANT OPTION,USAGE WITH GRANT OPTION'))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$' AND
    CASE WHEN c.relkind IN('r','p','v','m','f') THEN (pg_catalog.has_table_privilege(s.role_name,c.oid,'SELECT WITH GRANT OPTION,INSERT WITH GRANT OPTION,UPDATE WITH GRANT OPTION,DELETE WITH GRANT OPTION,TRUNCATE WITH GRANT OPTION,REFERENCES WITH GRANT OPTION,TRIGGER WITH GRANT OPTION')
      OR pg_catalog.has_any_column_privilege(s.role_name,c.oid,'SELECT WITH GRANT OPTION,INSERT WITH GRANT OPTION,UPDATE WITH GRANT OPTION,REFERENCES WITH GRANT OPTION'))
     WHEN c.relkind='S' THEN pg_catalog.has_sequence_privilege(s.role_name,c.oid,'SELECT WITH GRANT OPTION,USAGE WITH GRANT OPTION,UPDATE WITH GRANT OPTION') ELSE false END)
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
    WHERE n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$' AND pg_catalog.has_function_privilege(s.role_name,p.oid,'EXECUTE WITH GRANT OPTION')))
").bind(&names).fetch_one(&mut *tx).await?;
	ensure!(
		!delegation,
		"public reader has delegating object privileges"
	);
	let routines:bool=sqlx::query_scalar(r"
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 JOIN pg_catalog.pg_proc p ON true JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
 WHERE (n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander')
   OR (n.nspname IN('public','edda_catalog','edda_read') AND p.prosecdef)
   OR ($2 AND n.nspname NOT IN('pg_catalog','information_schema') AND p.prosecdef))
 AND pg_catalog.has_function_privilege(s.role_name,p.oid,'EXECUTE'))
").bind(&names).bind(market).fetch_one(&mut *tx).await?;
	ensure!(
		!routines,
		"public reader can execute a private or public definer capability"
	);
	let parameter_acl: bool = sqlx::query_scalar(
		"SELECT pg_catalog.to_regclass('pg_catalog.pg_parameter_acl') IS NOT NULL",
	)
	.fetch_one(&mut *tx)
	.await?;
	if parameter_acl {
		let parameters:bool=sqlx::query_scalar(r"
SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_parameter_acl p
CROSS JOIN LATERAL pg_catalog.aclexplode(p.paracl) a
LEFT JOIN pg_catalog.pg_settings s ON pg_catalog.lower(s.name)=pg_catalog.lower(p.parname)
WHERE (a.grantee=0 OR a.grantee::bigint=ANY($1::bigint[]))
AND (a.privilege_type='ALTER SYSTEM' OR (a.privilege_type='SET' AND s.context IS DISTINCT FROM 'user') OR a.is_grantable))
").bind(&ids).fetch_one(&mut *tx).await?;
		ensure!(
			!parameters,
			"public reader has privileged or delegating parameter grants"
		);
	}
	tx.commit().await?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn public_reader_after_connect_checks_always_start_with_public_audit() {
		assert!(matches!(
			public_reader_checks("catalog audit refused", None),
			[Some(ReaderCheck::Public("catalog audit refused")), None]
		));
		let additional: AdditionalReaderAudit = |_| Box::pin(async { Ok(()) });
		assert!(matches!(
			public_reader_checks("galaxy audit refused", Some(additional)),
			[
				Some(ReaderCheck::Public("galaxy audit refused")),
				Some(ReaderCheck::Additional(_))
			]
		));
	}
}
