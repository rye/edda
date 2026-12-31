//! Ensures that a login which answers public questions can do nothing but read.
//!
//! A program that serves many clients should use a login with few rights, so that an
//! error in the program can't change or reveal anything else. [`public_reader_pool`]
//! makes a connection pool for such a login, and checks the rights of each new connection
//! with [`verify_public_reader`]. The MCP server uses it for the material catalog, and
//! the HTTP API for the schema `galaxy`.
//!
//! The check looks at all roles that the login is a member of, also where a membership
//! has no effect at the moment. `docs/READER-SCOPE.md` lists what is refused.
use anyhow::{Context, Result, ensure};
use edd_pg_session::CauseLog;
use sqlx::{
	Connection, PgConnection, PgPool, Row,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{pin::Pin, sync::Arc, time::Duration};

/// The most roles that a login may have.
///
/// The login itself and its indirect memberships count.
/// [`verify_public_reader`] refuses a login with more.
pub const MAX_READER_ROLES: usize = 64;

/// A connection option that ends a transaction in which nothing happens for ten seconds.
///
/// A request that is canceled during `BEGIN` can leave a transaction open on a pooled
/// connection. The time counts only between two statements. It is longer than the API
/// lets a whole reader request take, so a transaction in use does not end.
///
/// [`public_reader_pool`] sets it. For a pool of your own, pass this pair of name and
/// milliseconds to [`PgConnectOptions::options`].
pub const IDLE_TRANSACTION_TIMEOUT: (&str, &str) = ("idle_in_transaction_session_timeout", "10000");

/// A check of the caller's own, for a new connection that has passed the shared one.
///
/// An error refuses the connection.
pub type AdditionalReaderAudit =
	for<'a> fn(&'a mut PgConnection) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

#[derive(Clone, Copy)]
enum ReaderCheck {
	Public,
	Additional(AdditionalReaderAudit),
}

impl ReaderCheck {
	async fn verify(self, db: &mut PgConnection) -> Result<()> {
		match self {
			// READ ONLY does not constrain later SET ROLE capabilities.
			Self::Public => verify_public_reader(db).await,
			Self::Additional(audit) => audit(db).await,
		}
	}
}

fn public_reader_checks(
	additional_audit: Option<AdditionalReaderAudit>,
) -> [Option<ReaderCheck>; 2] {
	[
		Some(ReaderCheck::Public),
		additional_audit.map(ReaderCheck::Additional),
	]
}

/// Makes a pool of read-only connections whose rights are checked.
///
/// It connects when a connection is first needed, and has at most two. A caller waits up
/// to three seconds for one. A statement may take five seconds. `additional_audit` runs
/// after [`verify_public_reader`].
///
/// A refused connection looks to the caller like a pool that is busy, because the pool
/// tries again until the time is up. So the reason goes to standard error, as a warning
/// that starts with `audit_error`.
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
	let checks = public_reader_checks(additional_audit);
	let log = Arc::new(CauseLog::default());
	PgPoolOptions::new()
		.max_connections(2)
		.acquire_timeout(Duration::from_secs(3))
		.after_connect(move |db, _| {
			let log = Arc::clone(&log);
			Box::pin(async move {
				for check in checks.into_iter().flatten() {
					// The pool keeps this error to itself and tries again until its
					// timeout, so a refusal would look like a busy pool.
					if let Err(error) = check.verify(db).await {
						if let Some(cause) = log.failed(&error) {
							eprintln!("warning: {audit_error}: {cause}");
						}
						return Err(sqlx::Error::Protocol(audit_error.into()));
					}
				}
				log.succeeded();
				Ok(())
			})
		})
		.connect_lazy_with(options)
}

/// Checks that the login of a connection can only read public data.
///
/// It refuses for example a superuser, the owner of a table, a login that can write or
/// create something, and one that can use a private schema. It takes at most two seconds.
///
/// The login needs no tables of the material catalog, so this also fits other public
/// schemas.
///
/// # Errors
///
/// Returns an error if the login can do more than it should, or if the check fails or
/// takes too long.
pub async fn verify_public_reader(db: &mut PgConnection) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(2), audit(db))
		.await
		.context("public reader capability audit deadline exceeded")?
}
#[expect(
	clippy::too_many_lines,
	reason = "Role, relation and parameter checks share one restricted read transaction"
)]
async fn audit(db: &mut PgConnection) -> Result<()> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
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
	let role_delegation: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE \
		member::bigint=ANY($1::bigint[]) AND admin_option)",
	)
	.bind(&ids)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		!role_delegation,
		"public reader can delegate role memberships"
	);

	// Check each reachable role explicitly. Effective privilege predicates on
	// only current_user would miss the precise NOINHERIT/SET ROLE case.
	let ddl_or_private_usage: bool = sqlx::query_scalar(OWNS_OR_REACHES_PRIVATE)
		.bind(&names)
		.bind(&ids)
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		!ddl_or_private_usage,
		"public reader has DDL, ownership or private schema capabilities"
	);
	let relation_capability: bool = sqlx::query_scalar(CHANGES_OR_READS_PRIVATE)
		.bind(&names)
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		!relation_capability,
		"public reader has mutation or private relation capabilities"
	);
	let delegation: bool = sqlx::query_scalar(PASSES_RIGHTS_ON)
		.bind(&names)
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		!delegation,
		"public reader has delegating object privileges"
	);
	let routines: bool = sqlx::query_scalar(RUNS_PRIVATE_FUNCTIONS)
		.bind(&names)
		.fetch_one(&mut *tx)
		.await?;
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
		let parameters: bool = sqlx::query_scalar(SETS_SERVER_PARAMETERS)
			.bind(&ids)
			.fetch_one(&mut *tx)
			.await?;
		ensure!(
			!parameters,
			"public reader has privileged or delegating parameter grants"
		);
	}
	tx.commit().await?;
	Ok(())
}

/// Whether a role may create something, owns something, or can use a private schema.
const OWNS_OR_REACHES_PRIVATE: &str = "
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 WHERE pg_catalog.has_database_privilege(s.role_name,pg_catalog.current_database(),'CREATE')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace n
  WHERE n.nspname NOT IN('pg_catalog','information_schema')
    AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$'
    AND (pg_catalog.has_schema_privilege(s.role_name,n.oid,'CREATE')
     OR (n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander','edd_account')
         AND pg_catalog.has_schema_privilege(s.role_name,n.oid,'USAGE')))))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_database WHERE datdba::bigint=ANY($2::bigint[]))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_tablespace WHERE spcowner::bigint=ANY($2::bigint[]))
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspowner::bigint=ANY($2::bigint[]) AND nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
   WHERE c.relowner::bigint=ANY($2::bigint[]) AND n.nspname NOT IN('pg_catalog','information_schema') AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
 OR EXISTS(SELECT 1 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
   WHERE p.proowner::bigint=ANY($2::bigint[]) AND n.nspname NOT IN('pg_catalog','information_schema') AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
";
/// Whether a role may change a table or sequence, or read a private one.
const CHANGES_OR_READS_PRIVATE: &str = "
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 JOIN pg_catalog.pg_class c ON true JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
 WHERE n.nspname NOT IN('pg_catalog','information_schema') AND n.nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$'
 AND CASE WHEN c.relkind IN('r','p','v','m','f') THEN (
   pg_catalog.has_table_privilege(s.role_name,c.oid,'INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER')
   OR pg_catalog.has_any_column_privilege(s.role_name,c.oid,'INSERT,REFERENCES')
   OR EXISTS(SELECT 1 FROM pg_catalog.pg_attribute a WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    AND pg_catalog.has_column_privilege(s.role_name,c.oid,a.attnum,'UPDATE'))
   OR ((n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander','edd_account')
        OR (n.nspname='edda_catalog' AND c.relname='source_sphere'))
       AND pg_catalog.has_any_column_privilege(s.role_name,c.oid,'SELECT')))
 WHEN c.relkind='S' THEN (pg_catalog.has_sequence_privilege(s.role_name,c.oid,'USAGE,UPDATE')
   OR (n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander','edd_account')
       AND pg_catalog.has_sequence_privilege(s.role_name,c.oid,'SELECT')))
 ELSE false END)
";
/// Whether a role may grant others what it has.
const PASSES_RIGHTS_ON: &str = "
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
";
/// Whether a role may call a private function, or a public one that runs with its owner's rights.
const RUNS_PRIVATE_FUNCTIONS: &str = "
SELECT EXISTS(SELECT 1 FROM pg_catalog.unnest($1::text[]) s(role_name)
 JOIN pg_catalog.pg_proc p ON true JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
 WHERE (n.nspname IN('edda_retention','edda_ingestion','edda_cache','edda_runtime','edda_private','edda_commander','edd_account')
   OR (n.nspname IN('public','edda_catalog','edda_read') AND p.prosecdef))
 AND pg_catalog.has_function_privilege(s.role_name,p.oid,'EXECUTE'))
";
/// Whether a role may change a server parameter that users normally cannot, or grant that.
const SETS_SERVER_PARAMETERS: &str = "
SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_parameter_acl p
CROSS JOIN LATERAL pg_catalog.aclexplode(p.paracl) a
LEFT JOIN pg_catalog.pg_settings s ON pg_catalog.lower(s.name)=pg_catalog.lower(p.parname)
WHERE (a.grantee=0 OR a.grantee::bigint=ANY($1::bigint[]))
AND (a.privilege_type='ALTER SYSTEM' OR (a.privilege_type='SET' AND s.context IS DISTINCT FROM 'user') OR a.is_grantable))
";

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn public_reader_after_connect_checks_always_start_with_public_audit() {
		assert!(matches!(
			public_reader_checks(None),
			[Some(ReaderCheck::Public), None]
		));
		let additional: AdditionalReaderAudit = |_| Box::pin(async { Ok(()) });
		assert!(matches!(
			public_reader_checks(Some(additional)),
			[Some(ReaderCheck::Public), Some(ReaderCheck::Additional(_))]
		));
	}
}
