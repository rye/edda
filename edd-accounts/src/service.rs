//! What the API needs from accounts: who is asking, and the routes to sign in.
use crate::{
	ceremony::{Ceremonies, Ceremony},
	config::Config,
	database::{
		Database, Link, NewPasskey, NewSession, PasskeyRow, SESSION_SECONDS, SessionInfo,
		SessionRow,
	},
	failure::Failure,
	live::{Guard, Live},
	mail::Mailer,
	relying_party::RelyingParty,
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
use url::Url;
use uuid::Uuid;
use webauthn_rs::prelude::{PublicKeyCredential, RegisterPublicKeyCredential};

mod links;

/// `__Host-` makes browsers refuse the cookie unless it is secure, and never
/// send it to another host.
const COOKIE: &str = "__Host-eddington_session";
const MAX_DEVICE: usize = 200;

/// Accounts, passkeys and sessions of one API.
#[derive(Clone)]
pub struct Accounts(Arc<Inner>);

struct Inner {
	database: Database,
	party: RelyingParty,
	/// The sign-in page, for links.
	origin: Url,
	mailer: Option<Mailer>,
	/// Every domain whose passkeys count.
	domains: Vec<String>,
	ceremonies: Ceremonies,
	live: Live,
}

impl std::fmt::Debug for Accounts {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Accounts")
			.field("domains", &self.0.domains)
			.finish_non_exhaustive()
	}
}

/// A signed-in user.
#[derive(Clone, Debug)]
pub struct Session {
	row: SessionRow,
	guard: Guard,
}

impl Session {
	#[must_use]
	pub fn is_admin(&self) -> bool {
		self.row.account.is_admin
	}

	/// For anything that outlives the request, such as an event stream.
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

/// What the account page shows.
pub(crate) struct Overview {
	pub(crate) session: SessionRow,
	pub(crate) passkeys: Vec<PasskeyRow>,
	pub(crate) sessions: Vec<SessionInfo>,
}

impl Accounts {
	/// # Errors
	/// Returns an error if the settings are invalid, or if the accounts database
	/// can't be reached or has another schema.
	pub async fn open(config: &Config) -> Result<Self> {
		let accounts = Self::unchecked(config)?;
		accounts.0.database.check().await?;
		Ok(accounts)
	}

	/// Without asking the database whether it has the right schema.
	pub(crate) fn unchecked(config: &Config) -> Result<Self> {
		config.validate()?;
		let origin = config.sign_in_origin()?;
		let party = RelyingParty::new(&config.domain, origin.clone())?;
		let mailer = config
			.mail
			.as_ref()
			.map(|mail| Mailer::new(mail, origin.host_str().unwrap_or_default()))
			.transpose()?;
		let database = Database::new(config)?;
		Ok(Self(Arc::new(Inner {
			domains: vec![party.domain().to_owned()],
			database,
			party,
			origin,
			mailer,
			ceremonies: Ceremonies::default(),
			live: Live::default(),
		})))
	}

	/// Ends event streams whose session another process has ended. Runs until shutdown.
	pub async fn watch(self, shutdown: watch::Receiver<bool>) {
		let inner = &self.0;
		inner
			.live
			.watch(&inner.database, &inner.domains, shutdown)
			.await;
	}

	/// The user behind a browser request.
	///
	/// # Errors
	/// Returns the answer to send if nobody is signed in, if the request comes
	/// from another site, or if the database is unavailable.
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

	pub(crate) async fn session(
		&self,
		method: &Method,
		headers: &HeaderMap,
	) -> Result<Session, Failure> {
		if !self.permits(method, headers) {
			return Err(Failure::WrongOrigin);
		}
		let token = cookie(headers).ok_or(Failure::SignedOut)?;
		let inner = &self.0;
		let row = inner
			.database
			.session(token, &inner.domains)
			.await?
			.ok_or(Failure::SignedOut)?;
		let guard = inner.live.guard(row.id);
		Ok(Session { row, guard })
	}

	pub(crate) fn permits(&self, method: &Method, headers: &HeaderMap) -> bool {
		self.0.party.permits(method, headers)
	}

	pub(crate) fn start_sign_in(&self) -> Result<Question, Failure> {
		let (options, state) = self.0.party.start_sign_in()?;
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
		let (account, id) = inner.party.identify(credential)?;
		// An unknown passkey gets the same answer as a wrong signature.
		let passkey = inner
			.database
			.passkey(account, id, inner.party.domain())
			.await?
			.ok_or(Failure::Refused)?;
		let result = inner.party.finish_sign_in(credential, state, &passkey)?;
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
	) -> Result<Question, Failure> {
		let inner = &self.0;
		let Link {
			purpose, account, ..
		} = self.link(link).await?;
		if !purpose.enrolls() {
			return Err(Failure::LinkInvalid);
		}
		let link = TokenHash::of(link).ok_or(Failure::LinkInvalid)?;
		let known = self.known(account.id).await?;
		let (options, state) =
			inner
				.party
				.start_registration(account.id, &account.email, &account.name, known)?;
		Ok(self.ask(options, Ceremony::Enroll { link, name, state }))
	}

	pub(crate) async fn finish_enrollment(
		&self,
		ceremony: Uuid,
		credential: &RegisterPublicKeyCredential,
		headers: &HeaderMap,
	) -> Result<Token, Failure> {
		let inner = &self.0;
		let Some(Ceremony::Enroll { link, name, state }) = inner.ceremonies.take(ceremony) else {
			return Err(Failure::Refused);
		};
		let passkey = inner.party.finish_registration(credential, &state)?;
		let token = new_token()?;
		let enrolled = inner
			.database
			.enroll(
				link,
				&NewPasskey {
					domain: inner.party.domain(),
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
		if !enrolled.is_first {
			self.notify(
				&enrolled.account,
				format!(
					"Someone used a link to add the passkey \"{name}\". Every other browser was signed out."
				),
			);
		}
		Ok(token)
	}

	pub(crate) async fn start_check(&self, session: &Session) -> Result<Question, Failure> {
		let inner = &self.0;
		let passkeys = inner
			.database
			.passkeys(session.row.account.id, inner.party.domain())
			.await?;
		let (options, state) = inner.party.start_check(&passkeys)?;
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
		let result = inner.party.finish_check(credential, &state)?;
		inner.database.verified(&session.row, &result).await
	}

	pub(crate) async fn start_passkey(
		&self,
		session: &Session,
		name: String,
	) -> Result<Question, Failure> {
		require_recent(session)?;
		let account = &session.row.account;
		let known = self.known(account.id).await?;
		let (options, state) =
			self.0
				.party
				.start_registration(account.id, &account.email, &account.name, known)?;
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
		let passkey = inner.party.finish_registration(credential, &state)?;
		let id = inner
			.database
			.add_passkey(
				session.row.account.id,
				&NewPasskey {
					domain: inner.party.domain(),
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
			.remove_passkey(session.row.account.id, passkey, &inner.domains)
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
		Ok(Overview {
			passkeys: self.0.database.passkey_list(account).await?,
			sessions: self.0.database.session_list(account).await?,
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
	) -> Result<Vec<webauthn_rs::prelude::CredentialID>, Failure> {
		let passkeys = self
			.0
			.database
			.passkeys(account, self.0.party.domain())
			.await?;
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
		eprintln!("account_token_error reason={error}");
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
