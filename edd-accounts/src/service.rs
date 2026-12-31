//! What the API needs from accounts: who is asking, and the routes to sign in.
use crate::{
	ceremony::{Ceremonies, Ceremony},
	config::Config,
	database::{
		Database, Link, NewPasskey, NewSession, PasskeyRow, Purpose, SESSION_SECONDS, SessionInfo,
		SessionRow,
	},
	device::Devices,
	failure::Failure,
	live::{Guard, Live},
	mail::Mailer,
	permission::{Operation, Resource},
	relying_party::{RelyingParty, Sites},
	secret::{Token, TokenHash},
};
use anyhow::Result;
use axum::{
	http::{HeaderMap, Method, header},
	response::{IntoResponse, Response},
};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::watch;
use uuid::Uuid;
use webauthn_rs::prelude::{PublicKeyCredential, RegisterPublicKeyCredential};

mod collectors;
mod links;

pub use collectors::{AddedCommander, Collector, Decision, Report};

/// `__Host-` makes browsers refuse the cookie unless it is secure, and never
/// send it to another host.
const COOKIE: &str = "__Host-eddington_session";
const MAX_DEVICE: usize = 200;

/// The accounts of one API: people, passkeys, sessions and paired collectors.
///
/// A clone refers to the same accounts. Open them once in a process, because the codes of
/// collectors that wait to be paired, and sign-ins that have begun, are only in memory.
/// The [crate page](crate) shows the use.
#[derive(Clone)]
pub struct Accounts(Arc<Inner>);

struct Inner {
	database: Database,
	sites: Sites,
	mailer: Option<Mailer>,
	ceremonies: Ceremonies,
	devices: Devices,
	live: Live,
}

impl std::fmt::Debug for Accounts {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Accounts")
			.field("domains", &self.0.sites.domains)
			.finish_non_exhaustive()
	}
}

/// Somebody who is signed in, from [`Accounts::authorize`].
///
/// It has the rights that the account had when the request came. Ask for a new one with
/// each request.
#[derive(Clone, Debug)]
pub struct Session {
	row: SessionRow,
	guard: Guard,
}

impl Session {
	/// Whether the user may do something.
	///
	/// Administrators may do everything, except read or change the bookmarks, colony
	/// plans and stances of somebody else. An ordinary user may read
	/// [`Resource::Dashboard`], and read and change what has the ID of their own account.
	#[must_use]
	pub fn can(&self, operation: Operation, resource: Resource) -> bool {
		self.row.account.can(operation, resource)
	}

	pub(crate) fn require(&self, operation: Operation, resource: Resource) -> Result<(), Failure> {
		if self.can(operation, resource) {
			Ok(())
		} else {
			Err(Failure::AdminRequired)
		}
	}

	/// The ID of the user's account. Another sign-in of the same user has the same ID.
	#[must_use]
	pub fn account(&self) -> Uuid {
		self.row.account.id
	}

	/// Tells when the session ends, for an answer that outlives the request.
	#[must_use]
	pub fn guard(&self) -> Guard {
		self.guard.clone()
	}
}

/// A question for the browser, and the ID to answer it with.
pub(crate) struct Question {
	pub(crate) ceremony: Uuid,
	pub(crate) options: Value,
}

/// The main site, for a user who is on an earlier one.
#[derive(serde::Serialize)]
pub(crate) struct Moved {
	origin: String,
	/// The user already has a passkey there.
	is_ready: bool,
}

/// What the account page shows.
pub(crate) struct Overview {
	pub(crate) moved: Option<Moved>,
	pub(crate) session: SessionRow,
	pub(crate) passkeys: Vec<PasskeyRow>,
	pub(crate) sessions: Vec<SessionInfo>,
}

impl Accounts {
	/// Connects to the database of the accounts, and checks that
	/// [`install`](crate::install) has prepared it.
	///
	/// # Errors
	/// Returns an error if the settings are invalid, or if the database can't be reached
	/// or has a schema that this version can't use.
	pub async fn open(config: &Config) -> Result<Self> {
		let accounts = Self::unchecked(config)?;
		accounts.0.database.check().await?;
		Ok(accounts)
	}

	/// Without asking the database whether it has the right schema.
	pub(crate) fn unchecked(config: &Config) -> Result<Self> {
		config.validate()?;
		let sites = Sites::new(config)?;
		let mailer = config
			.mail
			.as_ref()
			.map(|mail| Mailer::new(mail, sites.main.origin().host_str().unwrap_or_default()))
			.transpose()?;
		let database = Database::new(config)?;
		Ok(Self(Arc::new(Inner {
			database,
			sites,
			mailer,
			ceremonies: Ceremonies::default(),
			devices: Devices::default(),
			live: Live::default(),
		})))
	}

	pub(crate) fn database(&self) -> &Database {
		&self.0.database
	}

	/// Ends [`Guard`]s whose session has ended without this process, until shutdown.
	///
	/// It asks the database every ten seconds. If that fails six times in a row, it ends
	/// all guards, because nobody knows whether their sessions still hold. It returns
	/// when `shutdown` becomes `true` or its sender is dropped.
	pub async fn watch(self, shutdown: watch::Receiver<bool>) {
		let inner = &self.0;
		inner
			.live
			.watch(&inner.database, &inner.sites.domains, shutdown)
			.await;
	}

	/// Finds out who sent a request, from its session cookie.
	///
	/// It does not check what they may do. That is up to [`Session::can`].
	///
	/// # Errors
	/// Returns the answer to send, as it would come from a [`Failure`]. For example, its
	/// status is 401 if nobody is signed in, 403 if the request comes from another site,
	/// and 503 if the database is unavailable.
	#[expect(
		clippy::result_large_err,
		reason = "the error is the response, and is sent at once"
	)]
	pub async fn authorize(
		&self,
		method: &Method,
		headers: &HeaderMap,
	) -> Result<Session, Response> {
		self.session(method, headers)
			.await
			.map_err(IntoResponse::into_response)
	}

	/// Whether an account may do something now, for work that goes on without a session.
	///
	/// The answer is `false` for an account that is disabled or does not exist.
	///
	/// # Errors
	/// Returns [`Failure::Unavailable`] if the database is unavailable. Don't go on with
	/// the work then.
	pub async fn may(
		&self,
		account: Uuid,
		operation: Operation,
		resource: Resource,
	) -> Result<bool, Failure> {
		let account = self.0.database.enabled_account(account).await?;
		Ok(account.is_some_and(|account| account.can(operation, resource)))
	}

	pub(crate) async fn session(
		&self,
		method: &Method,
		headers: &HeaderMap,
	) -> Result<Session, Failure> {
		let inner = &self.0;
		let site = inner.sites.asking(method, headers)?;
		let token = cookie(headers).ok_or(Failure::SignedOut)?;
		let row = inner
			.database
			.session(token, &inner.sites.domains)
			.await?
			// A session belongs to the site of its passkey.
			.filter(|row| site.is_none_or(|site| site.domain() == row.domain))
			.ok_or(Failure::SignedOut)?;
		let guard = inner.live.guard(row.id);
		Ok(Session { row, guard })
	}

	/// Refuses requests from other sites.
	pub(crate) fn permits(&self, method: &Method, headers: &HeaderMap) -> Result<(), Failure> {
		self.0.sites.asking(method, headers).map(|_site| ())
	}

	pub(crate) fn start_sign_in(&self, headers: &HeaderMap) -> Result<Question, Failure> {
		let (options, state) = self.0.sites.changing(headers)?.start_sign_in()?;
		Ok(self.ask(options, Ceremony::SignIn(state)))
	}

	/// The new session's token, for the cookie.
	pub(crate) async fn finish_sign_in(
		&self,
		ceremony: Uuid,
		credential: &PublicKeyCredential,
		headers: &HeaderMap,
	) -> Result<Token, Failure> {
		let inner = &self.0;
		let Some(Ceremony::SignIn(state)) = inner.ceremonies.take(ceremony) else {
			return Err(Failure::Refused);
		};
		let site = inner.sites.changing(headers)?;
		let (account, id) = site.identify(credential)?;
		// An unknown passkey gets the same answer as a wrong signature.
		let passkey = inner
			.database
			.passkey(account, id, site.domain())
			.await?
			.ok_or(Failure::Refused)?;
		let result = site.finish_sign_in(credential, state, &passkey)?;
		let token = new_token()?;
		inner
			.database
			.sign_in(
				account,
				&result,
				&NewSession {
					token: token.hash(),
					device: &device(headers),
				},
			)
			.await?;
		Ok(token)
	}

	/// The question for a link's new passkey. The link stays usable.
	pub(crate) async fn start_enrollment(
		&self,
		link: &str,
		name: String,
		headers: &HeaderMap,
	) -> Result<Question, Failure> {
		let site = self.main_site(headers)?;
		let Link {
			purpose, account, ..
		} = self.link(link).await?;
		if !purpose.enrolls() {
			return Err(Failure::LinkInvalid);
		}
		let link = TokenHash::of(link).ok_or(Failure::LinkInvalid)?;
		if purpose == Purpose::Move {
			self.0.database.start_move(link).await?;
		}
		let known = self.known(account.id, site).await?;
		let (options, state) =
			site.start_registration(account.id, &account.email, &account.name, known)?;
		Ok(self.ask(options, Ceremony::Enroll { link, name, state }))
	}

	/// New passkeys from links are for the main domain only.
	fn main_site(&self, headers: &HeaderMap) -> Result<&RelyingParty, Failure> {
		let sites = &self.0.sites;
		let site = sites.changing(headers)?;
		if site.domain() == sites.main.domain() {
			Ok(site)
		} else {
			Err(Failure::WrongOrigin)
		}
	}

	/// The new session's token, except after a move.
	pub(crate) async fn finish_enrollment(
		&self,
		ceremony: Uuid,
		credential: &RegisterPublicKeyCredential,
		headers: &HeaderMap,
	) -> Result<Option<Token>, Failure> {
		let inner = &self.0;
		let site = self.main_site(headers)?;
		let Some(Ceremony::Enroll { link, name, state }) = inner.ceremonies.take(ceremony) else {
			return Err(Failure::Refused);
		};
		let passkey = site.finish_registration(credential, &state)?;
		let token = new_token()?;
		let enrolled = inner
			.database
			.enroll(
				link,
				&NewPasskey {
					domain: site.domain(),
					name: &name,
					passkey: &passkey,
				},
				&NewSession {
					token: token.hash(),
					device: &device(headers),
				},
			)
			.await?;
		inner.live.end(enrolled.ended);
		if !enrolled.signed_in {
			self.notify(
				&enrolled.account,
				format!(
					"The passkey \"{name}\" was added for the new sign-in address, {}.",
					site.origin()
				),
			);
			return Ok(None);
		}
		if !enrolled.is_first {
			self.notify(
				&enrolled.account,
				format!(
					"Someone used a link to add the passkey \"{name}\". Every other browser was signed out."
				),
			);
		}
		Ok(Some(token))
	}

	pub(crate) async fn start_check(&self, session: &Session) -> Result<Question, Failure> {
		let inner = &self.0;
		let site = inner.sites.of(&session.row.domain)?;
		let passkeys = inner
			.database
			.passkeys(session.row.account.id, site.domain())
			.await?;
		let (options, state) = site.start_check(&passkeys)?;
		Ok(self.ask(
			options,
			Ceremony::Verify {
				session: session.row.id,
				state,
			},
		))
	}

	pub(crate) async fn finish_check(
		&self,
		session: &Session,
		ceremony: Uuid,
		credential: &PublicKeyCredential,
	) -> Result<(), Failure> {
		let inner = &self.0;
		let state = match inner.ceremonies.take(ceremony) {
			Some(Ceremony::Verify { session: id, state }) if id == session.row.id => state,
			_ => return Err(Failure::Refused),
		};
		let result = inner
			.sites
			.of(&session.row.domain)?
			.finish_check(credential, &state)?;
		inner.database.verified(&session.row, &result).await
	}

	pub(crate) async fn start_passkey(
		&self,
		session: &Session,
		name: String,
	) -> Result<Question, Failure> {
		require_recent(session)?;
		let account = &session.row.account;
		let site = self.0.sites.of(&session.row.domain)?;
		let known = self.known(account.id, site).await?;
		let (options, state) =
			site.start_registration(account.id, &account.email, &account.name, known)?;
		Ok(self.ask(
			options,
			Ceremony::AddPasskey {
				session: session.row.id,
				name,
				state,
			},
		))
	}

	pub(crate) async fn finish_passkey(
		&self,
		session: &Session,
		ceremony: Uuid,
		credential: &RegisterPublicKeyCredential,
	) -> Result<Uuid, Failure> {
		let inner = &self.0;
		let (name, state) = match inner.ceremonies.take(ceremony) {
			Some(Ceremony::AddPasskey {
				session: id,
				name,
				state,
			}) if id == session.row.id => (name, state),
			_ => return Err(Failure::Refused),
		};
		let site = inner.sites.of(&session.row.domain)?;
		let passkey = site.finish_registration(credential, &state)?;
		let id = inner
			.database
			.add_passkey(
				&session.row,
				&NewPasskey {
					domain: site.domain(),
					name: &name,
					passkey: &passkey,
				},
			)
			.await?;
		self.notify(
			&session.row.account,
			format!("The passkey \"{name}\" was added."),
		);
		Ok(id)
	}

	pub(crate) async fn remove_passkey(
		&self,
		session: &Session,
		passkey: Uuid,
	) -> Result<(), Failure> {
		require_recent(session)?;
		let inner = &self.0;
		let (name, ended) = inner
			.database
			.remove_passkey(&session.row, passkey, &inner.sites.domains)
			.await?;
		inner.live.end(ended);
		self.notify(
			&session.row.account,
			format!("The passkey \"{name}\" was removed."),
		);
		Ok(())
	}

	pub(crate) async fn overview(&self, session: Session) -> Result<Overview, Failure> {
		let account = session.row.account.id;
		let main = &self.0.sites.main;
		let passkeys = self.0.database.passkey_list(account).await?;
		let moved = (session.row.domain != main.domain()).then(|| Moved {
			origin: main.origin().origin().ascii_serialization(),
			is_ready: passkeys.iter().any(|key| key.domain == main.domain()),
		});
		Ok(Overview {
			passkeys,
			moved,
			sessions: self
				.0
				.database
				.session_list(account, &self.0.sites.domains)
				.await?,
			session: session.row,
		})
	}

	/// Ends one of the user's sessions, or the one that asks.
	pub(crate) async fn end_session(
		&self,
		session: &Session,
		other: Option<Uuid>,
	) -> Result<(), Failure> {
		let id = other.unwrap_or(session.row.id);
		if !self
			.0
			.database
			.end_session(session.row.account.id, id)
			.await?
		{
			return Err(Failure::NotFound);
		}
		self.0.live.end([id]);
		Ok(())
	}

	fn ask(&self, options: Value, ceremony: Ceremony) -> Question {
		Question {
			ceremony: self.0.ceremonies.start(ceremony),
			options,
		}
	}

	/// So that an authenticator doesn't register the same account twice.
	async fn known(
		&self,
		account: Uuid,
		site: &RelyingParty,
	) -> Result<Vec<webauthn_rs::prelude::CredentialID>, Failure> {
		let passkeys = self.0.database.passkeys(account, site.domain()).await?;
		Ok(passkeys.iter().map(|key| key.cred_id().clone()).collect())
	}
}

fn require_recent(session: &Session) -> Result<(), Failure> {
	if session.row.is_recent {
		Ok(())
	} else {
		Err(Failure::VerifyAgain)
	}
}

fn new_token() -> Result<Token, Failure> {
	Token::new().map_err(|error| {
		eprintln!("warning: cannot create a secret for an account: {error}");
		Failure::Unavailable
	})
}

/// The session token, if exactly one was sent.
fn cookie(headers: &HeaderMap) -> Option<TokenHash> {
	let mut found = headers
		.get_all(header::COOKIE)
		.iter()
		.filter_map(|value| value.to_str().ok())
		.flat_map(|value| value.split(';'))
		.filter_map(|pair| pair.trim().split_once('='))
		.filter(|(name, _)| *name == COOKIE)
		.map(|(_, value)| value);
	let value = found.next()?;
	found
		.next()
		.is_none()
		.then(|| TokenHash::of(value))
		.flatten()
}

/// `Lax` lets a link from an email open the dashboard signed in.
pub(crate) fn set_cookie(token: Option<&Token>) -> String {
	let (value, age) = token.map_or(("", 0), |token| (token.expose(), SESSION_SECONDS));
	format!("{COOKIE}={value}; Path=/; Max-Age={age}; Secure; HttpOnly; SameSite=Lax")
}

/// The browser's own description, which helps a user to recognize a session.
fn device(headers: &HeaderMap) -> String {
	headers
		.get(header::USER_AGENT)
		.and_then(|value| value.to_str().ok())
		.unwrap_or("Unknown device")
		.chars()
		.filter(|ch| !ch.is_control())
		.take(MAX_DEVICE)
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_session_cookie_counts_only_when_it_is_sent_once() {
		let token = Token::new().unwrap();
		let value = token.expose();
		let read = |cookies: &[String]| {
			let mut headers = HeaderMap::new();
			for text in cookies {
				headers.append(header::COOKIE, text.parse().unwrap());
			}
			cookie(&headers)
		};
		let own = format!("{COOKIE}={value}");
		assert_eq!(read(std::slice::from_ref(&own)), Some(token.hash()));
		assert_eq!(
			read(&[format!("theme=dark; {own}; other=1")]),
			Some(token.hash())
		);
		for bad in [
			vec![],
			vec![format!("eddington_session={value}")],
			vec![format!("{COOKIE}=")],
			vec![format!("{own}; {own}")],
			vec![own.clone(), own.clone()],
		] {
			assert_eq!(read(&bad), None, "{} cookies", bad.len());
		}
		let set = set_cookie(Some(&token));
		assert!(set.starts_with(&own));
		for part in ["Path=/", "Secure", "HttpOnly", "SameSite=Lax"] {
			assert!(set.split("; ").any(|other| other == part), "{part}");
		}
		assert!(set_cookie(None).contains("Max-Age=0"));
	}
}
