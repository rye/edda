//! Creating the `edd_account` schema.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

/// In order. An applied file is never edited.
const MIGRATIONS: [(i32, &str); 4] = [
	(87, include_str!("../../../migrations/0087_accounts.sql")),
	(
		88,
		include_str!("../../../migrations/0088_account_mail.sql"),
	),
	(
		89,
		include_str!("../../../migrations/0089_account_move.sql"),
	),
	(
		91,
		include_str!("../../../migrations/0091_collector_pairing.sql"),
	),
];
const LOCK: i64 = 0x0061_6363_6f75_6e74;

fn digest(sql: &str) -> String {
	Sha256::digest(sql)
		.iter()
		.fold(String::with_capacity(64), |mut text, byte| {
			use std::fmt::Write as _;
			let _ = write!(text, "{byte:02x}");
			text
		})
}

async fn applied(db: &mut PgConnection) -> Result<Vec<(i32, String)>, sqlx::Error> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edd_account.migration') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	if !exists {
		return Ok(Vec::new());
	}
	sqlx::query_as("SELECT version, sha256 FROM edd_account.migration ORDER BY version")
		.fetch_all(db)
		.await
}

fn matches(applied: &[(i32, String)]) -> bool {
	applied
		.iter()
		.zip(MIGRATIONS)
		.all(|((version, sha256), (expected, sql))| *version == expected && *sha256 == digest(sql))
}

/// Whether the database has exactly the schema that this program uses.
pub(crate) async fn is_installed(db: &mut PgConnection) -> Result<bool, sqlx::Error> {
	let applied = applied(db).await?;
	Ok(applied.len() == MIGRATIONS.len() && matches(&applied))
}

/// Creates or updates the schema, and lets the API's login use it. The caller
/// owns the schema. The login can't create administrators or change the tables.
///
/// # Errors
/// Returns an error and changes nothing if the login doesn't exist, or if the
/// database was set up by another version.
pub async fn install(db: &mut PgConnection, login: &str) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(LOCK)
		.execute(&mut *tx)
		.await?;
	let done = applied(&mut tx).await?;
	ensure!(
		done.len() <= MIGRATIONS.len() && matches(&done),
		"the accounts schema was set up by a different version of this program"
	);
	for (version, sql) in &MIGRATIONS[done.len()..] {
		sqlx::raw_sql(*sql)
			.execute(&mut *tx)
			.await
			.with_context(|| format!("accounts migration {version} failed"))?;
		sqlx::query("INSERT INTO edd_account.migration(version, sha256) VALUES ($1, $2)")
			.bind(version)
			.bind(digest(sql))
			.execute(&mut *tx)
			.await?;
	}
	// PostgreSQL quotes the name, which can't be a bound parameter in a grant.
	let role: Option<(String, bool)> = sqlx::query_as(
		"SELECT quote_ident(r.rolname), pg_has_role(r.oid, n.nspowner, 'MEMBER')
		FROM pg_roles r, pg_namespace n WHERE r.rolname = $1 AND n.nspname = 'edd_account'",
	)
	.bind(login)
	.fetch_optional(&mut *tx)
	.await?;
	let (role, is_owner) = role.context("the login in the accounts settings doesn't exist")?;
	ensure!(
		!is_owner,
		"the login in the accounts settings owns the accounts or is a superuser: \
		give the API a login of its own"
	);
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"REVOKE ALL ON ALL TABLES IN SCHEMA edd_account FROM {role};
		GRANT USAGE ON SCHEMA edd_account TO {role};
		GRANT SELECT ON ALL TABLES IN SCHEMA edd_account TO {role};
		GRANT INSERT, UPDATE, DELETE ON edd_account.passkey, edd_account.session TO {role};
		GRANT INSERT, UPDATE, DELETE ON edd_account.link TO {role};
		GRANT INSERT, UPDATE ON edd_account.collector, edd_account.collector_commander TO {role};
		GRANT INSERT ON edd_account.event TO {role};
		-- Only an operator makes someone an administrator.
		GRANT INSERT (email, name) ON edd_account.account TO {role};
		GRANT UPDATE (email, email_verified_at) ON edd_account.account TO {role};"
	)))
	.execute(&mut *tx)
	.await
	.context("cannot grant access to the accounts login")?;
	tx.commit().await?;
	Ok(())
}
