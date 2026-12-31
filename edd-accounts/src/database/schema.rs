//! Creating the `edd_account` schema.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

struct Migration {
	version: i32,
	sql: &'static str,
	/// The program before this migration can't use the schema after it. To avoid that,
	/// add what the new program needs, and remove the old part in a later release.
	is_breaking: bool,
}

const fn compatible(version: i32, sql: &'static str) -> Migration {
	Migration {
		version,
		sql,
		is_breaking: false,
	}
}

/// In order. An applied file is never edited.
const MIGRATIONS: [Migration; 8] = [
	compatible(87, include_str!("../../../migrations/0087_accounts.sql")),
	compatible(
		88,
		include_str!("../../../migrations/0088_account_mail.sql"),
	),
	compatible(
		89,
		include_str!("../../../migrations/0089_account_move.sql"),
	),
	compatible(
		91,
		include_str!("../../../migrations/0091_collector_pairing.sql"),
	),
	compatible(
		92,
		include_str!("../../../migrations/0092_account_migrations.sql"),
	),
	compatible(95, include_str!("../../../migrations/0095_bookmarks.sql")),
	compatible(
		97,
		include_str!("../../../migrations/0097_colony_plans.sql"),
	),
	compatible(100, include_str!("../../../migrations/0100_stances.sql")),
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

#[derive(sqlx::FromRow)]
struct Applied {
	version: i32,
	sha256: String,
	is_breaking: bool,
}

async fn applied(db: &mut PgConnection) -> Result<Vec<Applied>, sqlx::Error> {
	let exists: bool =
		sqlx::query_scalar("SELECT to_regclass('edd_account.migration') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	if !exists {
		return Ok(Vec::new());
	}
	// The first versions of the table have no such column.
	sqlx::query_as(
		"SELECT version, sha256,
			coalesce((to_jsonb(m)->>'is_breaking')::boolean, false) AS is_breaking
		FROM edd_account.migration m ORDER BY version",
	)
	.fetch_all(db)
	.await
}

/// Whether both lists agree as far as the shorter one goes.
fn matches(applied: &[Applied]) -> bool {
	applied
		.iter()
		.zip(&MIGRATIONS)
		.all(|(row, known)| row.version == known.version && row.sha256 == digest(known.sql))
}

/// Whether this program can use the schema: it has every migration that the program
/// knows, and none of the newer ones is breaking.
pub(crate) async fn is_installed(db: &mut PgConnection) -> Result<bool, sqlx::Error> {
	let applied = applied(db).await?;
	Ok(matches(&applied)
		&& applied
			.get(MIGRATIONS.len()..)
			.is_some_and(|newer| newer.iter().all(|row| !row.is_breaking)))
}

/// Creates or updates the schema of the accounts, and lets the API's login use it.
///
/// `db` is connected as the owner of the database, and `login` is the name of another
/// login: the one that the API uses. That one can use the tables, but can't change their
/// structure. It can add to the history of the accounts, but not change it. It is safe to
/// call this again. It does everything or nothing.
///
/// The schema can be in the same database as Eddington's other data. Back it up with
/// `pg_dump --schema=edd_account`.
///
/// An API can keep running meanwhile. Only if its version can't use the new schema, its
/// requests can fail, and [`Accounts::open`](crate::Accounts::open) refuses the schema at
/// its next start. Update the API then.
///
/// # Errors
/// Returns an error and changes nothing if the login doesn't exist, owns the schema or is
/// a superuser, if the schema was set up by a newer or a different version, or if a
/// statement fails. A statement can fail because a running API keeps a table busy for more
/// than two seconds. Then try again.
pub async fn install(db: &mut PgConnection, login: &str) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(LOCK)
		.execute(&mut *tx)
		.await?;
	// Requests to a running API would queue behind a statement that waits for a table.
	sqlx::raw_sql("SET LOCAL lock_timeout = '2s'")
		.execute(&mut *tx)
		.await?;
	let done = applied(&mut tx).await?;
	ensure!(
		done.len() <= MIGRATIONS.len() && matches(&done),
		"the accounts schema was set up by a newer or different version of this program"
	);
	let new = &MIGRATIONS[done.len()..];
	for Migration { version, sql, .. } in new {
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
	// Afterwards, because the column came with one of them.
	sqlx::query("UPDATE edd_account.migration SET is_breaking = true WHERE version = ANY($1)")
		.bind(
			new.iter()
				.filter(|migration| migration.is_breaking)
				.map(|migration| migration.version)
				.collect::<Vec<_>>(),
		)
		.execute(&mut *tx)
		.await?;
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
		GRANT INSERT, UPDATE, DELETE ON edd_account.link, edd_account.bookmark TO {role};
		GRANT INSERT, UPDATE, DELETE ON edd_account.colony_plan TO {role};
		GRANT INSERT, DELETE ON edd_account.stance TO {role};
		GRANT INSERT, UPDATE ON edd_account.collector, edd_account.collector_commander TO {role};
		GRANT INSERT ON edd_account.event TO {role};
		GRANT INSERT (email, name, is_admin) ON edd_account.account TO {role};
		GRANT UPDATE (email, email_verified_at, is_admin, disabled_at)
			ON edd_account.account TO {role};"
	)))
	.execute(&mut *tx)
	.await
	.context("cannot grant access to the accounts login")?;
	tx.commit().await?;
	Ok(())
}
