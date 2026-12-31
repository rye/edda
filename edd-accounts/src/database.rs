//! Everything here that talks to PostgreSQL.
use crate::{
	config::Config,
	failure::Failure,
	permission::{Operation, Resource},
	secret::TokenHash,
};
use anyhow::{Context, Result, ensure};
use edd_pg_session::safe_cause;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, Postgres, Transaction, postgres::PgPoolOptions, types::Json};
use std::{fmt::Write as _, time::Duration};
use uuid::Uuid;
use webauthn_rs::prelude::{AuthenticationResult, Passkey};

pub(crate) mod bookmarks;
mod collectors;
pub(crate) mod colony_plans;
mod schema;
mod stances;
pub(crate) type Connection = sqlx::PgConnection;
pub(crate) use collectors::{Added, CollectorRow, NewCollector, PairedCollector};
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
	/// The domain of its passkey.
	pub(crate) domain: String,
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
	pub(crate) domain: String,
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

/// What a link is for. A link works for nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum Purpose {
	/// Printed for an operator, who passes it on.
	Enroll,
	Invite,
	Recover,
	ChangeEmail,
	/// Takes a signed-in user from an earlier domain to the main one.
	Move,
}

impl Purpose {
	fn lifetime(self) -> &'static str {
		match self {
			Self::Invite => "3 days",
			Self::Enroll | Self::ChangeEmail => "1 day",
			Self::Recover => "15 minutes",
			Self::Move => "1 minute",
		}
	}

	pub(crate) fn enrolls(self) -> bool {
		self != Self::ChangeEmail
	}
}

/// What administrators and operators do to an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PersonChange {
	/// Also ends the sessions and unused links.
	Disable,
	Enable,
	MakeAdmin,
	RemoveAdmin,
	/// Ends the sessions and whatever links they asked for.
	SignOut,
}

/// One change to an account.
#[derive(Debug, Serialize, FromRow)]
pub(crate) struct EventRow {
	pub(crate) at: String,
	pub(crate) account: String,
	pub(crate) actor: String,
	pub(crate) kind: String,
	pub(crate) detail: Option<String>,
}

/// An unused link, and the account it is for.
#[derive(Debug, FromRow)]
pub(crate) struct Link {
	pub(crate) purpose: Purpose,
	/// The address it was sent to.
	pub(crate) sent_to: Option<String>,
	#[sqlx(flatten)]
	pub(crate) account: Account,
}

/// A link to store.
pub(crate) struct NewLink<'a> {
	pub(crate) purpose: Purpose,
	pub(crate) token: TokenHash,
	/// The address it is sent to.
	pub(crate) email: Option<&'a str>,
}

/// What using an enrollment link did.
pub(crate) struct Enrolled {
	pub(crate) account: Account,
	/// The account had no passkey before.
	pub(crate) is_first: bool,
	/// A new session has started. A move doesn't start one.
	pub(crate) signed_in: bool,
	/// Sessions that ended.
	pub(crate) ended: Vec<Uuid>,
}

/// An account, as administrators see it.
#[derive(Debug, Serialize, FromRow)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is a column of the list"
)]
pub(crate) struct Person {
	pub(crate) id: Uuid,
	pub(crate) email: String,
	pub(crate) name: String,
	is_admin: bool,
	pub(crate) is_disabled: bool,
	is_verified: bool,
	pub(crate) passkeys: i64,
	/// Some passkey is for the main domain.
	is_ready: bool,
	/// When an unused link to join or to recover the account expires.
	link_expires_at_unix: Option<i64>,
}

const PERSON: &str =
	"SELECT a.id, a.email, a.name, a.is_admin, a.disabled_at IS NOT NULL AS is_disabled,
		a.email_verified_at IS NOT NULL AS is_verified,
		(SELECT count(*) FROM edd_account.passkey p WHERE p.account_id = a.id) AS passkeys,
		EXISTS(SELECT FROM edd_account.passkey p WHERE p.account_id = a.id AND p.domain = $1) AS is_ready,
		(SELECT max(extract(epoch FROM l.expires_at)::bigint) FROM edd_account.link l
			WHERE l.account_id = a.id AND l.purpose IN ('enroll', 'invite', 'recover') AND l.expires_at > now())
			AS link_expires_at_unix
	FROM edd_account.account a";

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
	eprintln!(
		"warning: cannot use the accounts database: {}",
		safe_cause(&error.into())
	);
	Failure::Unavailable
}

/// The connection of the API's login.
fn options(config: &Config) -> Result<sqlx::postgres::PgConnectOptions> {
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
	Ok(edd_pg_session::connect_options(Some(&url))
		.map_err(|_withheld| anyhow::anyhow!("invalid accounts database options"))?
		.application_name("edd-accounts")
		.options([
			// The login may also be the one that searches the galaxy, which only reads.
			("default_transaction_read_only", "off"),
			("statement_timeout", "5000"),
			("lock_timeout", "2000"),
			("idle_in_transaction_session_timeout", "10000"),
			("search_path", "pg_catalog,pg_temp"),
		]))
}

impl Database {
	/// It connects when first used.
	pub(crate) fn new(config: &Config) -> Result<Self> {
		Ok(Self(
			PgPoolOptions::new()
				.max_connections(4)
				.acquire_timeout(Duration::from_secs(3))
				.connect_lazy_with(options(config)?),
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
			"the accounts schema is missing or out of date: run `eddington accounts install`. \
			If a newer version made a breaking change to it, update this program"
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
				p.domain, a.id, a.email, a.name, a.is_admin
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
	sqlx::query(
		"DELETE FROM edd_account.session WHERE expires_at < now() \
		OR last_seen_at < now() - $1::text::interval",
	)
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

/// Locks the account, so that changes to it happen one after another. Other rows
/// can still refer to it.
async fn lock_account(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
) -> Result<Option<Account>, sqlx::Error> {
	sqlx::query_as(
		"SELECT id, email, name, is_admin FROM edd_account.account
		WHERE id = $1 AND disabled_at IS NULL FOR NO KEY UPDATE",
	)
	.bind(account)
	.fetch_optional(&mut **tx)
	.await
}

/// An account that the signed-in user may change, and whether it is disabled. Both
/// accounts are locked, always in the same order.
async fn lock_person(
	tx: &mut Transaction<'_, Postgres>,
	session: &SessionRow,
	id: Uuid,
	resource: Resource,
) -> Result<(Account, bool), Failure> {
	#[derive(FromRow)]
	struct Row {
		#[sqlx(flatten)]
		account: Account,
		is_disabled: bool,
	}
	let rows: Vec<Row> = sqlx::query_as(
		"SELECT id, email, name, is_admin, disabled_at IS NOT NULL AS is_disabled
		FROM edd_account.account WHERE id IN ($1, $2) ORDER BY id FOR NO KEY UPDATE",
	)
	.bind(id)
	.bind(session.account.id)
	.fetch_all(&mut **tx)
	.await
	.map_err(unavailable)?;
	check_session(tx, session).await?;
	let actor = rows
		.iter()
		.find(|row| row.account.id == session.account.id && !row.is_disabled)
		.ok_or(Failure::SignedOut)?;
	if !actor.account.can(Operation::Change, resource) {
		return Err(Failure::AdminRequired);
	}
	rows.into_iter()
		.find(|row| row.account.id == id)
		.map(|row| (row.account, row.is_disabled))
		.ok_or(Failure::NotFound)
}

/// Makes a change and records it. Returns the sessions that ended.
async fn change_person(
	tx: &mut Transaction<'_, Postgres>,
	id: Uuid,
	change: PersonChange,
	actor: Option<Uuid>,
) -> Result<Vec<Uuid>, sqlx::Error> {
	let (set, kind) = match change {
		PersonChange::Disable => ("disabled_at = coalesce(disabled_at, now())", "disabled"),
		PersonChange::Enable => ("disabled_at = NULL", "enabled"),
		PersonChange::MakeAdmin => ("is_admin = true", "admin_made"),
		PersonChange::RemoveAdmin => ("is_admin = false", "admin_removed"),
		// Locks the account, so that nobody signs in meanwhile.
		PersonChange::SignOut => ("disabled_at = disabled_at", "signed_out"),
	};
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"UPDATE edd_account.account SET {set} WHERE id = $1"
	)))
	.bind(id)
	.execute(&mut **tx)
	.await?;
	record(tx, id, actor, kind, None).await?;
	if !matches!(change, PersonChange::Disable | PersonChange::SignOut) {
		return Ok(Vec::new());
	}
	sqlx::query("DELETE FROM edd_account.link WHERE account_id = $1")
		.bind(id)
		.execute(&mut **tx)
		.await?;
	sqlx::query_scalar("DELETE FROM edd_account.session WHERE account_id = $1 RETURNING id")
		.bind(id)
		.fetch_all(&mut **tx)
		.await
}

/// The latest changes to accounts, newest first.
async fn history(db: impl sqlx::PgExecutor<'_>) -> Result<Vec<EventRow>, sqlx::Error> {
	sqlx::query_as(
		"SELECT to_char(e.at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS at,
			a.email AS account, coalesce(actor.email, 'operator') AS actor, e.kind, e.detail
		FROM edd_account.event e JOIN edd_account.account a ON a.id = e.account_id
		LEFT JOIN edd_account.account actor ON actor.id = e.actor_id
		ORDER BY e.id DESC LIMIT 200",
	)
	.fetch_all(db)
	.await
}

/// Uses up a link of any purpose, and locks its account. Accounts are always
/// locked before their links.
async fn use_link(tx: &mut Transaction<'_, Postgres>, token: TokenHash) -> Result<Link, Failure> {
	let account: Option<Uuid> =
		sqlx::query_scalar("SELECT account_id FROM edd_account.link WHERE token_hash = $1")
			.bind(token.as_bytes())
			.fetch_optional(&mut **tx)
			.await
			.map_err(unavailable)?;
	let account = lock_account(tx, account.ok_or(Failure::LinkInvalid)?)
		.await
		.map_err(unavailable)?
		.ok_or(Failure::LinkInvalid)?;
	let used: Option<(Purpose, Option<String>)> = sqlx::query_as(
		"DELETE FROM edd_account.link WHERE token_hash = $1 AND expires_at > now()
		RETURNING purpose, email",
	)
	.bind(token.as_bytes())
	.fetch_optional(&mut **tx)
	.await
	.map_err(unavailable)?;
	let (purpose, sent_to) = used.ok_or(Failure::LinkInvalid)?;
	Ok(Link {
		purpose,
		sent_to,
		account,
	})
}

async fn drop_links(tx: &mut Transaction<'_, Postgres>, account: Uuid) -> Result<(), Failure> {
	sqlx::query("DELETE FROM edd_account.link WHERE account_id = $1")
		.bind(account)
		.execute(&mut **tx)
		.await
		.map(|_result| ())
		.map_err(unavailable)
}

/// The session may have ended while a message was sent or the account was locked.
async fn check_session(
	tx: &mut Transaction<'_, Postgres>,
	session: &SessionRow,
) -> Result<(), Failure> {
	let lives: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT FROM edd_account.session WHERE id = $1)")
			.bind(session.id)
			.fetch_one(&mut **tx)
			.await
			.map_err(unavailable)?;
	if lives {
		Ok(())
	} else {
		Err(Failure::SignedOut)
	}
}

/// Stores a link for an account that the caller has locked or just created.
async fn put_link(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
	link: &NewLink<'_>,
	actor: Option<Uuid>,
) -> Result<(), sqlx::Error> {
	sqlx::query(
		"INSERT INTO edd_account.link(account_id, purpose, token_hash, email, expires_at)
		VALUES ($1, $2, $3, $4, now() + $5::text::interval)
		ON CONFLICT (account_id, purpose) DO UPDATE SET token_hash = excluded.token_hash,
			email = excluded.email, created_at = now(), expires_at = excluded.expires_at",
	)
	.bind(account)
	.bind(link.purpose)
	.bind(link.token.as_bytes())
	.bind(link.email)
	.bind(link.purpose.lifetime())
	.execute(&mut **tx)
	.await?;
	let kind = match link.purpose {
		Purpose::Enroll => "link_printed",
		Purpose::Invite => "invite_sent",
		Purpose::Recover => "recovery_sent",
		// Recorded before the message went out.
		Purpose::ChangeEmail => return Ok(()),
		Purpose::Move => "move_started",
	};
	record(tx, account, actor, kind, link.email).await
}

/// Adds to the account's history. Without an actor, an operator did it.
async fn record(
	tx: &mut Transaction<'_, Postgres>,
	account: Uuid,
	actor: Option<Uuid>,
	kind: &str,
	detail: Option<&str>,
) -> Result<(), sqlx::Error> {
	sqlx::query(
		"INSERT INTO edd_account.event(account_id, actor_id, kind, detail) \
		VALUES ($1, $2, $3, $4)",
	)
	.bind(account)
	.bind(actor)
	.bind(kind)
	.bind(detail)
	.execute(&mut **tx)
	.await?;
	Ok(())
}

async fn has_passkey(tx: &mut Transaction<'_, Postgres>, account: Uuid) -> Result<bool, Failure> {
	sqlx::query_scalar("SELECT EXISTS(SELECT FROM edd_account.passkey WHERE account_id = $1)")
		.bind(account)
		.fetch_one(&mut **tx)
		.await
		.map_err(unavailable)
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

	/// Changes to what belongs to one account alone happen one after another.
	async fn own(&self, account: Uuid) -> Result<Transaction<'static, Postgres>, Failure> {
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		Ok(tx)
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

	/// An unused link, which stays usable.
	pub(crate) async fn link(&self, token: TokenHash) -> Result<Option<Link>, Failure> {
		sqlx::query_as(
			"SELECT l.purpose, l.email AS sent_to, a.id, a.email, a.name, a.is_admin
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
	) -> Result<Enrolled, Failure> {
		let mut tx = self.begin().await?;
		let link = use_link(&mut tx, link).await?;
		if !link.purpose.enrolls() {
			return Err(Failure::LinkInvalid);
		}
		let account = link.account;
		let is_first = !has_passkey(&mut tx, account.id).await?;
		let passkey = insert_passkey(&mut tx, account.id, new).await?;
		if link.purpose == Purpose::Move {
			record(
				&mut tx,
				account.id,
				Some(account.id),
				"moved",
				Some(new.name),
			)
			.await
			.map_err(unavailable)?;
			tx.commit().await.map_err(unavailable)?;
			return Ok(Enrolled {
				account,
				is_first,
				signed_in: false,
				ended: Vec::new(),
			});
		}
		let ended = sqlx::query_scalar(
			"DELETE FROM edd_account.session WHERE account_id = $1 RETURNING id",
		)
		.bind(account.id)
		.fetch_all(&mut *tx)
		.await
		.map_err(unavailable)?;
		// Someone else may have asked for the others, such as a change of address.
		drop_links(&mut tx, account.id).await?;
		if link.sent_to.as_ref() == Some(&account.email) {
			sqlx::query(
				"UPDATE edd_account.account SET email_verified_at = coalesce(email_verified_at, now())
				WHERE id = $1",
			)
			.bind(account.id)
			.execute(&mut *tx)
			.await
			.map_err(unavailable)?;
		}
		start_session(&mut tx, account.id, passkey, session)
			.await
			.map_err(unavailable)?;
		let kind = if is_first { "enrolled" } else { "recovered" };
		record(&mut tx, account.id, Some(account.id), kind, Some(new.name))
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(Enrolled {
			account,
			is_first,
			signed_in: true,
			ended,
		})
	}

	/// Once the user has confirmed a move, the passkey prompt gets the usual time.
	/// This can't be repeated to keep the code alive.
	pub(crate) async fn start_move(&self, link: TokenHash) -> Result<(), Failure> {
		let started = sqlx::query(
			"UPDATE edd_account.link SET expires_at = created_at + interval '6 minutes'
			WHERE token_hash = $1 AND purpose = 'move' AND expires_at > now()",
		)
		.bind(link.as_bytes())
		.execute(&self.0)
		.await
		.map_err(unavailable)?;
		if started.rows_affected() == 1 {
			Ok(())
		} else {
			Err(Failure::LinkInvalid)
		}
	}

	pub(crate) async fn enabled_account(&self, id: Uuid) -> Result<Option<Account>, Failure> {
		sqlx::query_as(
			"SELECT id, email, name, is_admin FROM edd_account.account
			WHERE id = $1 AND disabled_at IS NULL",
		)
		.bind(id)
		.fetch_optional(&self.0)
		.await
		.map_err(unavailable)
	}

	pub(crate) async fn people(&self, domain: &str) -> Result<Vec<Person>, Failure> {
		sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"{PERSON} ORDER BY lower(a.name), a.id"
		)))
		.bind(domain)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	pub(crate) async fn person(&self, id: Uuid, domain: &str) -> Result<Option<Person>, Failure> {
		sqlx::query_as(sqlx::AssertSqlSafe(format!("{PERSON} WHERE a.id = $2")))
			.bind(domain)
			.bind(id)
			.fetch_optional(&self.0)
			.await
			.map_err(unavailable)
	}

	pub(crate) async fn is_taken(&self, email: &str) -> Result<bool, Failure> {
		sqlx::query_scalar(
			"SELECT EXISTS(SELECT FROM edd_account.account WHERE lower(email) = \
			lower($1))",
		)
		.bind(email)
		.fetch_one(&self.0)
		.await
		.map_err(unavailable)
	}

	pub(crate) async fn history(&self) -> Result<Vec<EventRow>, Failure> {
		history(&self.0).await.map_err(unavailable)
	}

	/// Changes someone else's account. Returns the sessions that ended.
	pub(crate) async fn change_person(
		&self,
		id: Uuid,
		change: PersonChange,
		session: &SessionRow,
	) -> Result<Vec<Uuid>, Failure> {
		// So at least one administrator always remains.
		if id == session.account.id {
			return Err(Failure::OwnAccount);
		}
		let mut tx = self.begin().await?;
		lock_person(&mut tx, session, id, Resource::People).await?;
		let ended = change_person(&mut tx, id, change, Some(session.account.id))
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(ended)
	}

	/// Creates an account with its first link.
	pub(crate) async fn invite(
		&self,
		email: &str,
		name: &str,
		link: &NewLink<'_>,
		session: &SessionRow,
	) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		lock_person(&mut tx, session, session.account.id, Resource::People).await?;
		let account: Option<Uuid> = sqlx::query_scalar(
			"INSERT INTO edd_account.account(email, name) VALUES ($1, $2)
			ON CONFLICT (lower(email)) DO NOTHING RETURNING id",
		)
		.bind(email)
		.bind(name)
		.fetch_optional(&mut *tx)
		.await
		.map_err(unavailable)?;
		let account = account.ok_or(Failure::AddressTaken)?;
		put_link(&mut tx, account, link, Some(session.account.id))
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}

	/// Stores a link for an account. It replaces an unused one for the same purpose.
	pub(crate) async fn add_link(
		&self,
		account: Uuid,
		link: &NewLink<'_>,
		session: &SessionRow,
	) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		let resource = Resource::Account(account);
		let (current, is_disabled) = lock_person(&mut tx, session, account, resource).await?;
		if is_disabled {
			return Err(Failure::NotFound);
		}
		// The address may have changed since the message was written.
		if matches!(link.purpose, Purpose::Invite | Purpose::Recover)
			&& link.email != Some(current.email.as_str())
		{
			return Err(Failure::NotFound);
		}
		// The person may have joined meanwhile, and an invite works for too long
		// to recover an account. Trying again sends the right link.
		if link.purpose == Purpose::Invite && has_passkey(&mut tx, account).await? {
			return Err(Failure::Unavailable);
		}
		put_link(&mut tx, account, link, Some(session.account.id))
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}

	/// Counts a message to an address that the account doesn't have yet, before it
	/// goes out. Nobody can use the server to flood other people's mailboxes.
	pub(crate) async fn ask_email(&self, account: Uuid, email: &str) -> Result<(), Failure> {
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		let allowed: bool = sqlx::query_scalar(
			"SELECT count(*) < 5 AND count(*) FILTER (WHERE at > now() - interval '1 minute') = 0
			FROM edd_account.event
			WHERE account_id = $1 AND kind = 'email_change_asked' AND at > now() - interval '1 day'",
		)
		.bind(account)
		.fetch_one(&mut *tx)
		.await
		.map_err(unavailable)?;
		if !allowed {
			return Err(Failure::TooSoon);
		}
		record(
			&mut tx,
			account,
			Some(account),
			"email_change_asked",
			Some(email),
		)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)
	}

	/// Uses a link to confirm a new address. Returns the account as it was, and
	/// the new address.
	pub(crate) async fn change_email(&self, link: TokenHash) -> Result<(Account, String), Failure> {
		let mut tx = self.begin().await?;
		let link = use_link(&mut tx, link).await?;
		let (Purpose::ChangeEmail, Some(email)) = (link.purpose, link.sent_to) else {
			return Err(Failure::LinkInvalid);
		};
		let id = link.account.id;
		sqlx::query(
			"UPDATE edd_account.account \
			SET email = $2, email_verified_at = now() WHERE id = $1",
		)
		.bind(id)
		.bind(&email)
		.execute(&mut *tx)
		.await
		.map_err(|error| {
			if error
				.as_database_error()
				.is_some_and(sqlx::error::DatabaseError::is_unique_violation)
			{
				Failure::AddressTaken
			} else {
				unavailable(error)
			}
		})?;
		// Whoever reads the old address must not get in with an earlier link.
		drop_links(&mut tx, id).await?;
		let change = format!("{} to {email}", link.account.email);
		let change = if change.chars().count() <= 254 {
			change
		} else {
			email.clone()
		};
		record(&mut tx, id, Some(id), "email_changed", Some(&change))
			.await
			.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok((link.account, email))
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
			"UPDATE edd_account.passkey \
			SET credential = $2, last_used_at = now() WHERE id = $1",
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
		session: &SessionRow,
		new: &NewPasskey<'_>,
	) -> Result<Uuid, Failure> {
		let account = session.account.id;
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		check_session(&mut tx, session).await?;
		let id = insert_passkey(&mut tx, account, new).await?;
		record(
			&mut tx,
			account,
			Some(account),
			"passkey_added",
			Some(new.name),
		)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(id)
	}

	/// Removes a passkey and the sessions it started. Returns its name and those sessions.
	pub(crate) async fn remove_passkey(
		&self,
		session: &SessionRow,
		passkey: Uuid,
		domains: &[String],
	) -> Result<(String, Vec<Uuid>), Failure> {
		let account = session.account.id;
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		check_session(&mut tx, session).await?;
		let ended = sqlx::query_scalar(
			"SELECT id FROM edd_account.session WHERE passkey_id = $1 AND account_id = $2",
		)
		.bind(passkey)
		.bind(account)
		.fetch_all(&mut *tx)
		.await
		.map_err(unavailable)?;
		let name: Option<String> = sqlx::query_scalar(
			"DELETE FROM edd_account.passkey WHERE id = $1 \
			AND account_id = $2 RETURNING name",
		)
		.bind(passkey)
		.bind(account)
		.fetch_optional(&mut *tx)
		.await
		.map_err(unavailable)?;
		let name = name.ok_or(Failure::NotFound)?;
		// One that belongs to a domain no longer in use can't sign anyone in.
		let usable: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT FROM edd_account.passkey WHERE account_id = $1 AND \
			domain = ANY($2))",
		)
		.bind(account)
		.bind(domains)
		.fetch_one(&mut *tx)
		.await
		.map_err(unavailable)?;
		if !usable {
			return Err(Failure::LastPasskey);
		}
		// Whoever used that passkey may have asked for a link.
		drop_links(&mut tx, account).await?;
		record(
			&mut tx,
			account,
			Some(account),
			"passkey_removed",
			Some(&name),
		)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok((name, ended))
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

	pub(crate) async fn session_list(
		&self,
		account: Uuid,
		domains: &[String],
	) -> Result<Vec<SessionInfo>, Failure> {
		sqlx::query_as(
			"SELECT s.id, s.device, extract(epoch FROM s.created_at)::bigint AS created_at_unix,
				extract(epoch FROM s.last_seen_at)::bigint AS last_seen_at_unix
			FROM edd_account.session s JOIN edd_account.passkey p ON p.id = s.passkey_id
			WHERE s.account_id = $1 AND s.expires_at > now()
				AND s.last_seen_at > now() - $2::text::interval AND p.domain = ANY($3)
			ORDER BY s.last_seen_at DESC, s.id",
		)
		.bind(account)
		.bind(IDLE)
		.bind(domains)
		.fetch_all(&self.0)
		.await
		.map_err(unavailable)
	}

	/// Ends one session of the account, and the links that it may have asked for.
	/// False if the account has no such session.
	pub(crate) async fn end_session(&self, account: Uuid, session: Uuid) -> Result<bool, Failure> {
		let mut tx = self.begin().await?;
		lock_account(&mut tx, account)
			.await
			.map_err(unavailable)?
			.ok_or(Failure::SignedOut)?;
		let ended =
			sqlx::query("DELETE FROM edd_account.session WHERE id = $1 AND account_id = $2")
				.bind(session)
				.bind(account)
				.execute(&mut *tx)
				.await
				.map_err(unavailable)?
				.rows_affected();
		sqlx::query(
			"DELETE FROM edd_account.link
			WHERE account_id = $1 AND purpose IN ('move', 'change_email')",
		)
		.bind(account)
		.execute(&mut *tx)
		.await
		.map_err(unavailable)?;
		tx.commit().await.map_err(unavailable)?;
		Ok(ended == 1)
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

/// What `eddington accounts` does. It needs no session, because whoever can connect
/// with the API's login or as the owner can do all of it anyway.
pub(crate) mod operator {
	use super::{
		Account, AccountRow, EventRow, NewLink, PersonChange, Purpose, TokenHash, lock_account,
		put_link,
	};
	use crate::config::Config;
	use anyhow::{Context, Result};
	use edd_pg_session::safe_cause;
	use sqlx::{PgConnection, postgres::PgConnectOptions};
	use uuid::Uuid;

	async fn open(options: PgConnectOptions) -> Result<PgConnection> {
		let options = options.application_name("edd-accounts-operator");
		<PgConnection as sqlx::Connection>::connect_with(&options)
			.await
			.map_err(|error| anyhow::anyhow!(safe_cause(&error.into())))
			.context("cannot connect to the accounts database")
	}

	/// Connects with the operator's own URL.
	pub(crate) async fn connect(url: &str) -> Result<PgConnection> {
		let options = edd_pg_session::connect_options(Some(url))
			.map_err(|_withheld| anyhow::anyhow!("invalid DATABASE_URL"))?;
		open(options).await
	}

	/// Connects as the API does.
	pub(crate) async fn connect_as_api(config: &Config) -> Result<PgConnection> {
		open(super::options(config)?).await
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
			"SELECT id, email, name, is_admin FROM edd_account.account \
			WHERE lower(email) = lower($1)",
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
		let mut tx = sqlx::Connection::begin(db).await?;
		lock_account(&mut tx, account)
			.await?
			.context("the account is disabled: enable it first")?;
		let link = NewLink {
			purpose: Purpose::Enroll,
			token,
			email: None,
		};
		put_link(&mut tx, account, &link, None).await?;
		tx.commit().await?;
		Ok(())
	}

	pub(crate) async fn history(db: &mut PgConnection) -> Result<Vec<EventRow>> {
		Ok(super::history(db).await?)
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

	/// Returns how many sessions ended.
	pub(crate) async fn change(
		db: &mut PgConnection,
		account: Uuid,
		change: PersonChange,
	) -> Result<usize> {
		let mut tx = sqlx::Connection::begin(db).await?;
		let ended = super::change_person(&mut tx, account, change, None).await?;
		tx.commit().await?;
		Ok(ended.len())
	}
}
