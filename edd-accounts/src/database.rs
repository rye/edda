//! Everything here that talks to PostgreSQL.
use crate::{config::Config, failure::Failure, secret::TokenHash};
use anyhow::{Context, Result, ensure};
use edd_pg_session::safe_cause;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Serialize;
use sqlx::{FromRow, PgPool, Postgres, Transaction, postgres::PgPoolOptions, types::Json};
use std::{fmt::Write as _, time::Duration};
use uuid::Uuid;
use webauthn_rs::prelude::{AuthenticationResult, Passkey};

mod schema;
pub(crate) type Connection = sqlx::PgConnection;
pub use schema::install;
pub(crate) use schema::is_installed;

/// A session ends this long after its last request, or after it started.
const IDLE: &str = "14 days";
pub(crate) const SESSION_SECONDS: u32 = 90 * 24 * 60 * 60;
/// How long a passkey check covers sensitive changes.
const RECENT: &str = "5 minutes";
const MAX_PASSKEYS: i64 = 32;

#[derive(Clone)]
pub(crate) struct Database(PgPool);

#[derive(Clone, Debug, FromRow)]
pub(crate) struct Account {
	pub(crate) id: Uuid,
	pub(crate) email: String,
	pub(crate) name: String,
	pub(crate) is_admin: bool,
}

#[derive(Clone, Debug, FromRow)]
pub(crate) struct SessionRow {
	#[sqlx(rename = "session_id")]
	pub(crate) id: Uuid,
	/// A passkey was checked within the last few minutes.
	pub(crate) is_recent: bool,
	is_stale: bool,
	#[sqlx(flatten)]
	pub(crate) account: Account,
}

#[derive(Debug, Serialize, FromRow)]
pub(crate) struct PasskeyRow {
	id: Uuid,
	name: String,
	domain: String,
	created_at_unix: i64,
	last_used_at_unix: Option<i64>,
}

#[derive(Debug, Serialize, FromRow)]
pub(crate) struct SessionInfo {
	id: Uuid,
	device: String,
	created_at_unix: i64,
	last_seen_at_unix: i64,
}

/// An account, as `eddington accounts list` shows it.
#[derive(Debug, FromRow)]
pub(crate) struct AccountRow {
	#[sqlx(flatten)]
	pub(crate) account: Account,
	pub(crate) is_disabled: bool,
	pub(crate) passkeys: i64,
	pub(crate) sessions: i64,
}

/// A passkey that a browser has just registered.
pub(crate) struct NewPasskey<'a> {
	pub(crate) domain: &'a str,
	pub(crate) name: &'a str,
	pub(crate) passkey: &'a Passkey,
}

/// A session to start for a passkey that has just been checked.
pub(crate) struct NewSession<'a> {
	pub(crate) token: TokenHash,
	pub(crate) device: &'a str,
}

/// Logs the kind of failure without values or credentials.
fn unavailable(error: sqlx::Error) -> Failure {
	eprintln!("account_database_error cause={}", safe_cause(&error.into()));
	Failure::Unavailable
}

impl Database {
	/// It connects when first used.
	pub(crate) fn new(config: &Config) -> Result<Self> {
		let encode = |text: &str| utf8_percent_encode(text, NON_ALPHANUMERIC).to_string();
		let mut url = format!(
			"postgres:///?user={}&dbname={}",
			encode(&config.user),
			encode(&config.database)
		);
		if let Some(host) = &config.host {
			write!(url, "&host={}", encode(host))?;
		}
		if let Some(port) = config.port {
			write!(url, "&port={port}")?;
		}
		let options = edd_pg_session::connect_options(Some(&url))
			.map_err(|_withheld| anyhow::anyhow!("invalid accounts database options"))?
			.application_name("edd-accounts")
			.options([
				("statement_timeout", "5000"),
				("lock_timeout", "2000"),
				("idle_in_transaction_session_timeout", "10000"),
				("search_path", "pg_catalog,pg_temp"),
			]);
		Ok(Self(
			PgPoolOptions::new()
				.max_connections(4)
				.acquire_timeout(Duration::from_secs(3))
				.connect_lazy_with(options),
		))
	}

	/// # Errors
	/// Returns an error if the schema is missing or from another version.
	pub(crate) async fn check(&self) -> Result<()> {
		let mut db = self
			.0
			.acquire()
			.await
			.map_err(|error| anyhow::anyhow!(safe_cause(&error.into())))
			.context("cannot connect to the accounts database")?;
		ensure!(
			is_installed(&mut db)
				.await
				.context("cannot read the accounts schema")?,
			"the accounts schema is missing or out of date: run `eddington accounts install`"
		);
		Ok(())
	}

	/// The session of a token on one of the current domains.
	pub(crate) async fn session(
		&self,
		token: TokenHash,
		domains: &[String],
	) -> Result<Option<SessionRow>, Failure> {
		let row: Option<SessionRow> = sqlx::query_as(
			"SELECT s.id AS session_id, s.verified_at > now() - $3::text::interval AS is_recent,
				s.last_seen_at < now() - interval '1 minute' AS is_stale,
				a.id, a.email, a.name, a.is_admin
			FROM edd_account.session s
			JOIN edd_account.account a ON a.id = s.account_id
			JOIN edd_account.passkey p ON p.id = s.passkey_id
			WHERE s.token_hash = $1 AND p.domain = ANY($2) AND a.disabled_at IS NULL
				AND s.expires_at > now() AND s.last_seen_at > now() - $4::text::interval",
		)
		.bind(token.as_bytes())
		.bind(domains)
		.bind(RECENT)
		.bind(IDLE)
		.fetch_optional(&self.0)
		.await
		.map_err(unavailable)?;
		if let Some(row) = &row
			&& row.is_stale
		{
			sqlx::query("UPDATE edd_account.session SET last_seen_at = now() WHERE id = $1")
				.bind(row.id)
				.execute(&self.0)
				.await
				.map_err(unavailable)?;
		}
		Ok(row)
	}
}

/// Starts a session. The caller has just checked `passkey`.
async fn start_session(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
	passkey: Uuid,
	session: &NewSession<'_>,
) -> Result<(), sqlx::Error> {
	sqlx::query("DELETE FROM edd_account.session WHERE expires_at < now() OR last_seen_at < now() - $1::text::interval")
		.bind(IDLE)
		.execute(&mut **tx)
		.await?;
	sqlx::query(
		"INSERT INTO edd_account.session(token_hash, account_id, passkey_id, device, expires_at)
		VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
	)
	.bind(session.token.as_bytes())
	.bind(account)
	.bind(passkey)
	.bind(session.device)
	.bind(f64::from(SESSION_SECONDS))
	.execute(&mut **tx)
	.await?;
	Ok(())
}

/// Locks the account, so that changes to its passkeys happen one after another.
async fn lock_account(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
) -> Result<Option<Account>, sqlx::Error> {
	sqlx::query_as(
		"SELECT id, email, name, is_admin FROM edd_account.account
		WHERE id = $1 AND disabled_at IS NULL FOR UPDATE",
	)
	.bind(account)
	.fetch_optional(&mut **tx)
	.await
}

async fn insert_passkey(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
	new: &NewPasskey<'_>,
) -> Result<Uuid, Failure> {
	let count: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edd_account.passkey WHERE account_id = $1")
			.bind(account)
			.fetch_one(&mut **tx)
			.await
			.map_err(unavailable)?;
	if count >= MAX_PASSKEYS {
		return Err(Failure::Invalid);
	}
	sqlx::query_scalar(
		"INSERT INTO edd_account.passkey(account_id, domain, credential_id, name, credential)
		VALUES ($1, $2, $3, $4, $5) ON CONFLICT (credential_id) DO NOTHING RETURNING id",
	)
	.bind(account)
	.bind(new.domain)
	.bind(new.passkey.cred_id().as_slice())
	.bind(new.name)
	.bind(Json(new.passkey))
	.fetch_optional(&mut **tx)
	.await
	.map_err(unavailable)?
	.ok_or(Failure::AlreadyRegistered)
}

impl Database {
	async fn begin(&self) -> Result<Transaction<'static, Postgres>, Failure> {
		self.0.begin().await.map_err(unavailable)
	}

	/// The passkeys of an account that work on one domain.
	pub(crate) async fn passkeys(
		&self,
		account: Uuid,
		domain: &str,
	) -> Result<Vec<Passkey>, Failure> {
		let rows: Vec<Json<Passkey>> = sqlx::query_scalar(
			"SELECT credential FROM edd_account.passkey
			WHERE account_id = $1 AND domain = $2 ORDER BY created_at, id",
		)
		.bind(account)
		.bind(domain)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)?;
		Ok(rows.into_iter().map(|Json(passkey)| passkey).collect())
	}

	/// The account of an unused link, without using it.
	pub(crate) async fn link(&self, token: TokenHash) -> Result<Option<Account>, Failure> {
		sqlx::query_as(
			"SELECT a.id, a.email, a.name, a.is_admin
			FROM edd_account.link l JOIN edd_account.account a ON a.id = l.account_id
			WHERE l.token_hash = $1 AND l.expires_at > now() AND a.disabled_at IS NULL",
		)
		.bind(token.as_bytes())
		.fetch_optional(&self.0)
		.await
		.map_err(unavailable)
	}

	/// Uses a link: registers its passkey, ends every earlier session of the
	/// account and starts a new one. Returns the sessions that ended.
	pub(crate) async fn enroll(
		&self,
		link: TokenHash,
		new: &NewPasskey<'_>,
		session: &NewSession<'_>,
	) -> Result<Vec<Uuid>, Failure> {
		let mut tx = self.begin().await?;
		let account: Option<Uuid> = sqlx::query_scalar(
			"DELETE FROM edd_account.link WHERE token_hash = $1 AND expires_at > now()
			RETURNING account_id",
		)
		.bind(link.as_bytes())
		.fetch_optional(&mut *tx)
		.await
		.map_err(unavailable)?;
		let account = account.ok_or(Failure::LinkInvalid)?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::LinkInvalid)?;
		let passkey = insert_passkey(&mut tx, account, new).await?;
		let ended = sqlx::query_scalar(
			"DELETE FROM edd_account.session WHERE account_id = $1 RETURNING id",
		)
		.bind(account)
		.fetch_all(&mut *tx)
		.await
		.map_err(unavailable)?;
		start_session(&mut tx, account, passkey, session)
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(ended)
	}

	/// The passkey that an answer names, if the account can sign in with it.
	pub(crate) async fn passkey(
		&self,
		account: Uuid,
		credential: &[u8],
		domain: &str,
	) -> Result<Option<Passkey>, Failure> {
		let row: Option<Json<Passkey>> = sqlx::query_scalar(
			"SELECT p.credential FROM edd_account.passkey p
			JOIN edd_account.account a ON a.id = p.account_id
			WHERE p.account_id = $1 AND p.credential_id = $2 AND p.domain = $3
				AND a.disabled_at IS NULL",
		)
		.bind(account)
		.bind(credential)
		.bind(domain)
		.fetch_optional(&self.0)
		.await
		.map_err(unavailable)?;
		Ok(row.map(|Json(passkey)| passkey))
	}

	/// Records the use of a passkey. Another request may have used it since the
	/// answer was checked, so its signature counter is compared again.
	async fn use_passkey(
		tx: &mut Transaction<'_, Postgres>,
		account: Uuid,
		used: &AuthenticationResult,
	) -> Result<Uuid, Failure> {
		let row: Option<(Uuid, Json<Passkey>)> = sqlx::query_as(
			"SELECT id, credential FROM edd_account.passkey
			WHERE account_id = $1 AND credential_id = $2 FOR UPDATE",
		)
		.bind(account)
		.bind(used.cred_id().as_slice())
		.fetch_optional(&mut **tx)
		.await
		.map_err(unavailable)?;
		let (id, Json(mut passkey)) = row.ok_or(Failure::Refused)?;
		let before = webauthn_rs::prelude::Credential::from(passkey.clone()).counter;
		if before > 0 && used.counter() <= before {
			return Err(Failure::Refused);
		}
		passkey.update_credential(used);
		sqlx::query(
			"UPDATE edd_account.passkey SET credential = $2, last_used_at = now() WHERE id = $1",
		)
		.bind(id)
		.bind(Json(passkey))
		.execute(&mut **tx)
		.await
		.map_err(unavailable)?;
		Ok(id)
	}

	pub(crate) async fn sign_in(
		&self,
		account: Uuid,
		used: &AuthenticationResult,
		session: &NewSession<'_>,
	) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::Refused)?;
		let passkey = Self::use_passkey(&mut tx, account, used).await?;
		start_session(&mut tx, account, passkey, session)
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}

	/// Notes that the signed-in user has just been checked again.
	pub(crate) async fn verified(
		&self,
		session: &SessionRow,
		used: &AuthenticationResult,
	) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		Self::use_passkey(&mut tx, session.account.id, used).await?;
		let updated =
			sqlx::query("UPDATE edd_account.session SET verified_at = now() WHERE id = $1")
				.bind(session.id)
				.execute(&mut *tx)
				.await
				.map_err(unavailable)?;
		if updated.rows_affected() == 0 {
			return Err(Failure::SignedOut);
		}
		tx.commit().await.map_err(unavailable)
	}

	pub(crate) async fn add_passkey(
		&self,
		account: Uuid,
		new: &NewPasskey<'_>,
	) -> Result<Uuid, Failure> {
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		let id = insert_passkey(&mut tx, account, new).await?;
		tx.commit().await.map_err(unavailable)?;
		Ok(id)
	}

	/// Removes a passkey and the sessions it started, which are returned.
	pub(crate) async fn remove_passkey(
		&self,
		account: Uuid,
		passkey: Uuid,
		domains: &[String],
	) -> Result<Vec<Uuid>, Failure> {
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		let ended = sqlx::query_scalar(
			"SELECT id FROM edd_account.session WHERE passkey_id = $1 AND account_id = $2",
		)
		.bind(passkey)
		.bind(account)
		.fetch_all(&mut *tx)
		.await
		.map_err(unavailable)?;
		let removed =
			sqlx::query("DELETE FROM edd_account.passkey WHERE id = $1 AND account_id = $2")
				.bind(passkey)
				.bind(account)
				.execute(&mut *tx)
				.await
				.map_err(unavailable)?;
		if removed.rows_affected() == 0 {
			return Err(Failure::NotFound);
		}
		// One that belongs to a domain no longer in use can't sign anyone in.
		let usable: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT FROM edd_account.passkey WHERE account_id = $1 AND domain = ANY($2))",
		)
		.bind(account)
		.bind(domains)
		.fetch_one(&mut *tx)
		.await
		.map_err(unavailable)?;
		if !usable {
			return Err(Failure::LastPasskey);
		}
		tx.commit().await.map_err(unavailable)?;
		Ok(ended)
	}

	pub(crate) async fn passkey_list(&self, account: Uuid) -> Result<Vec<PasskeyRow>, Failure> {
		sqlx::query_as(
			"SELECT id, name, domain, extract(epoch FROM created_at)::bigint AS created_at_unix,
				extract(epoch FROM last_used_at)::bigint AS last_used_at_unix
			FROM edd_account.passkey WHERE account_id = $1 ORDER BY created_at, id",
		)
		.bind(account)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	pub(crate) async fn session_list(&self, account: Uuid) -> Result<Vec<SessionInfo>, Failure> {
		sqlx::query_as(
			"SELECT id, device, extract(epoch FROM created_at)::bigint AS created_at_unix,
				extract(epoch FROM last_seen_at)::bigint AS last_seen_at_unix
			FROM edd_account.session WHERE account_id = $1 AND expires_at > now()
				AND last_seen_at > now() - $2::text::interval
			ORDER BY last_seen_at DESC, id",
		)
		.bind(account)
		.bind(IDLE)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	/// Ends one session of the account. False if it has no such session.
	pub(crate) async fn end_session(&self, account: Uuid, session: Uuid) -> Result<bool, Failure> {
		sqlx::query("DELETE FROM edd_account.session WHERE id = $1 AND account_id = $2")
			.bind(session)
			.bind(account)
			.execute(&self.0)
			.await
			.map(|result| result.rows_affected() == 1)
			.map_err(unavailable)
	}

	/// Which of these sessions no longer count.
	pub(crate) async fn ended_sessions(
		&self,
		sessions: &[Uuid],
		domains: &[String],
	) -> Result<Vec<Uuid>, Failure> {
		sqlx::query_scalar(
			"SELECT asked.id FROM unnest($1::uuid[]) AS asked(id)
			WHERE NOT EXISTS (
				SELECT FROM edd_account.session s
				JOIN edd_account.account a ON a.id = s.account_id
				JOIN edd_account.passkey p ON p.id = s.passkey_id
				WHERE s.id = asked.id AND s.expires_at > now()
					AND s.last_seen_at > now() - $3::text::interval
					AND a.disabled_at IS NULL AND p.domain = ANY($2)
			)",
		)
		.bind(sessions)
		.bind(domains)
		.bind(IDLE)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}
}

/// What `eddington accounts` does, with the operator's own connection.
pub(crate) mod operator {
	use super::{Account, AccountRow, TokenHash};
	use anyhow::{Context, Result};
	use edd_pg_session::safe_cause;
	use sqlx::PgConnection;
	use uuid::Uuid;

	pub(crate) async fn connect(url: Option<&str>) -> Result<PgConnection> {
		let options = edd_pg_session::connect_options(url)
			.map_err(|_withheld| anyhow::anyhow!("invalid DATABASE_URL"))?
			.application_name("edd-accounts-operator");
		<PgConnection as sqlx::Connection>::connect_with(&options)
			.await
			.map_err(|error| anyhow::anyhow!(safe_cause(&error.into())))
			.context("cannot connect to the accounts database")
	}

	pub(crate) async fn add(
		db: &mut PgConnection,
		email: &str,
		name: &str,
		is_admin: bool,
	) -> Result<Option<Uuid>> {
		Ok(sqlx::query_scalar(
			"INSERT INTO edd_account.account(email, name, is_admin) VALUES ($1, $2, $3)
			ON CONFLICT (lower(email)) DO NOTHING RETURNING id",
		)
		.bind(email)
		.bind(name)
		.bind(is_admin)
		.fetch_optional(db)
		.await?)
	}

	pub(crate) async fn find(db: &mut PgConnection, email: &str) -> Result<Option<Account>> {
		Ok(sqlx::query_as(
			"SELECT id, email, name, is_admin FROM edd_account.account WHERE lower(email) = lower($1)",
		)
		.bind(email)
		.fetch_optional(db)
		.await?)
	}

	pub(crate) async fn create_link(
		db: &mut PgConnection,
		account: Uuid,
		token: TokenHash,
	) -> Result<()> {
		sqlx::query(
			"INSERT INTO edd_account.link(account_id, purpose, token_hash, expires_at)
			VALUES ($1, 'enroll', $2, now() + interval '1 day')
			ON CONFLICT (account_id, purpose) DO UPDATE SET token_hash = excluded.token_hash,
				created_at = now(), expires_at = excluded.expires_at",
		)
		.bind(account)
		.bind(token.as_bytes())
		.execute(db)
		.await?;
		Ok(())
	}

	pub(crate) async fn list(db: &mut PgConnection) -> Result<Vec<AccountRow>> {
		Ok(sqlx::query_as(
			"SELECT id, email, name, is_admin, disabled_at IS NOT NULL AS is_disabled,
				(SELECT count(*) FROM edd_account.passkey p WHERE p.account_id = a.id) AS passkeys,
				(SELECT count(*) FROM edd_account.session s
					WHERE s.account_id = a.id AND s.expires_at > now()) AS sessions
			FROM edd_account.account a ORDER BY created_at, id",
		)
		.fetch_all(db)
		.await?)
	}

	/// Disabling an account also ends its sessions and unused links.
	pub(crate) async fn set_disabled(
		db: &mut PgConnection,
		account: Uuid,
		disabled: bool,
	) -> Result<()> {
		let mut tx = sqlx::Connection::begin(db).await?;
		if disabled {
			// Before the account, which is the order in which a link is used.
			sqlx::query("DELETE FROM edd_account.link WHERE account_id = $1")
				.bind(account)
				.execute(&mut *tx)
				.await?;
		}
		sqlx::query(
			"UPDATE edd_account.account SET disabled_at = CASE WHEN $2 THEN now() END WHERE id = $1",
		)
		.bind(account)
		.bind(disabled)
		.execute(&mut *tx)
		.await?;
		if disabled {
			sqlx::query("DELETE FROM edd_account.session WHERE account_id = $1")
				.bind(account)
				.execute(&mut *tx)
				.await?;
		}
		tx.commit().await?;
		Ok(())
	}

	pub(crate) async fn end_sessions(db: &mut PgConnection, account: Uuid) -> Result<u64> {
		Ok(
			sqlx::query("DELETE FROM edd_account.session WHERE account_id = $1")
				.bind(account)
				.execute(db)
				.await?
				.rows_affected(),
		)
	}
}
