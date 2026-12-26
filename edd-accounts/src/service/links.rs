//! Links and notices that go out by email.
use super::{Accounts, Session, new_token, require_recent};
use crate::{
	database::{Account, EventRow, Link, NewLink, Person, PersonChange, Purpose},
	failure::Failure,
	mail::{Mailer, Text},
	permission::{Operation, Resource},
	secret::{Token, TokenHash, link_url},
};
use uuid::Uuid;

impl Accounts {
	/// Whether the settings have a mail server.
	pub(crate) fn has_mail(&self) -> bool {
		self.0.mailer.is_some()
	}

	fn mailer(&self) -> Result<&Mailer, Failure> {
		self.0.mailer.as_ref().ok_or(Failure::MailOff)
	}

	pub(crate) async fn people(&self, session: &Session) -> Result<Vec<Person>, Failure> {
		session.require(Operation::Read, Resource::People)?;
		let inner = &self.0;
		inner.database.people(inner.sites.main.domain()).await
	}

	/// The domain that people are moving to, if they are.
	pub(crate) fn moving_to(&self) -> Option<&str> {
		let sites = &self.0.sites;
		(!sites.earlier.is_empty()).then(|| sites.main.domain())
	}

	/// The address where a user of an earlier domain adds a passkey for the main
	/// one. Its code must be opened within one minute, and signs
	/// nobody in.
	pub(crate) async fn start_move(&self, session: &Session) -> Result<String, Failure> {
		require_recent(session)?;
		let inner = &self.0;
		if session.row.domain == inner.sites.main.domain() {
			return Err(Failure::NotFound);
		}
		let token = new_token()?;
		let link = NewLink {
			purpose: Purpose::Move,
			token: token.hash(),
			email: None,
		};
		let account = session.row.account.id;
		inner
			.database
			.add_link(account, &link, &session.row)
			.await?;
		Ok(link_url(inner.sites.main.origin(), "/enroll", &token))
	}

	/// The latest changes to accounts, newest first.
	pub(crate) async fn history(&self, session: &Session) -> Result<Vec<EventRow>, Failure> {
		session.require(Operation::Read, Resource::People)?;
		self.0.database.history().await
	}

	/// Changes what someone may do, or signs them out.
	pub(crate) async fn change_person(
		&self,
		session: &Session,
		id: Uuid,
		change: PersonChange,
	) -> Result<(), Failure> {
		session.require(Operation::Change, Resource::People)?;
		require_recent(session)?;
		let inner = &self.0;
		let ended = inner
			.database
			.change_person(id, change, &session.row)
			.await?;
		inner.live.end(ended);
		Ok(())
	}

	/// A link for the administrator to pass on, because the server can't send it.
	fn unsent(&self, token: &Token) -> String {
		link_url(self.0.sites.main.origin(), "/enroll", token)
	}

	/// Creates an account and sends its invite. The message goes first, so that a
	/// failure leaves no account behind. Without a mail server, returns the link.
	pub(crate) async fn invite(
		&self,
		session: &Session,
		email: &str,
		name: &str,
	) -> Result<Option<String>, Failure> {
		session.require(Operation::Change, Resource::People)?;
		require_recent(session)?;
		let inner = &self.0;
		if inner.database.is_taken(email).await? {
			return Err(Failure::AddressTaken);
		}
		let token = new_token()?;
		let link = NewLink {
			purpose: self.purpose(Purpose::Invite),
			token: token.hash(),
			email: self.has_mail().then_some(email),
		};
		if let Some(mailer) = &inner.mailer {
			let message = self.message(Purpose::Invite, name, &token);
			mailer.send(name, email, message).await?;
		}
		inner
			.database
			.invite(email, name, &link, &session.row)
			.await?;
		Ok((!self.has_mail()).then(|| self.unsent(&token)))
	}

	/// A link that isn't sent has a purpose of its own, and confirms no address.
	fn purpose(&self, sent: Purpose) -> Purpose {
		if self.has_mail() {
			sent
		} else {
			Purpose::Enroll
		}
	}

	/// Sends someone a new link: to join if they never did, or else to recover
	/// the account. Without a mail server, returns it.
	pub(crate) async fn send_link(
		&self,
		session: &Session,
		id: Uuid,
	) -> Result<Option<String>, Failure> {
		session.require(Operation::Change, Resource::People)?;
		require_recent(session)?;
		let inner = &self.0;
		let person = inner
			.database
			.person(id, inner.sites.main.domain())
			.await?
			.filter(|person| !person.is_disabled)
			.ok_or(Failure::NotFound)?;
		let purpose = if person.passkeys == 0 {
			Purpose::Invite
		} else {
			Purpose::Recover
		};
		let token = new_token()?;
		if let Some(mailer) = &inner.mailer {
			let message = self.message(purpose, &person.name, &token);
			mailer.send(&person.name, &person.email, message).await?;
		}
		let link = NewLink {
			purpose: self.purpose(purpose),
			token: token.hash(),
			email: self.has_mail().then_some(person.email.as_str()),
		};
		inner.database.add_link(id, &link, &session.row).await?;
		Ok((!self.has_mail()).then(|| self.unsent(&token)))
	}

	/// Asks the holder of a new address to confirm it.
	pub(crate) async fn ask_email(&self, session: &Session, email: &str) -> Result<(), Failure> {
		require_recent(session)?;
		let mailer = self.mailer()?;
		let inner = &self.0;
		if inner.database.is_taken(email).await? {
			return Err(Failure::AddressTaken);
		}
		let account = &session.row.account;
		inner.database.ask_email(account.id, email).await?;
		let token = new_token()?;
		let message = self.message(Purpose::ChangeEmail, &account.name, &token);
		mailer.send(&account.name, email, message).await?;
		let link = NewLink {
			purpose: Purpose::ChangeEmail,
			token: token.hash(),
			email: Some(email),
		};
		inner
			.database
			.add_link(account.id, &link, &session.row)
			.await
	}

	/// What a link is for. It stays usable, because mail scanners open links too.
	pub(crate) async fn link(&self, link: &str) -> Result<Link, Failure> {
		let link = TokenHash::of(link).ok_or(Failure::LinkInvalid)?;
		self.0
			.database
			.link(link)
			.await?
			.ok_or(Failure::LinkInvalid)
	}

	/// Uses a link to confirm a new address. It signs nobody in.
	pub(crate) async fn change_email(&self, link: &str) -> Result<(), Failure> {
		let link = TokenHash::of(link).ok_or(Failure::LinkInvalid)?;
		let (before, email) = self.0.database.change_email(link).await?;
		self.notify(
			&before,
			format!(
				"The address of your account is now {email}. Messages about the account no longer come here."
			),
		);
		Ok(())
	}

	fn message(&self, purpose: Purpose, name: &str, token: &Token) -> Text {
		let (subject, page, text, end) = match purpose {
			// Only an invite is ever sent. The others are shown at once.
			Purpose::Enroll | Purpose::Move | Purpose::Invite => (
				"Join Eddington",
				"/enroll",
				"You have been invited to Eddington. Open this link to create your passkey:",
				"It works once, for three days.",
			),
			Purpose::Recover => (
				"Get back into your Eddington account",
				"/enroll",
				"An administrator sent you this link to create a new passkey for your account:",
				"It works once, for 15 minutes. If you didn't ask for it, tell your administrator.",
			),
			Purpose::ChangeEmail => (
				"Confirm your new address for Eddington",
				"/confirm",
				"Someone wants to use this address for their Eddington account. If it was you, open this link:",
				"It works once, for one day. If it wasn't you, ignore this message.",
			),
		};
		let link = link_url(self.0.sites.main.origin(), page, token);
		Text {
			subject,
			body: format!(
				"Hello {name},\n\n{text}\n\n{link}\n\n{end} Whoever has the link can use it, so don't forward it.\n"
			),
		}
	}

	/// Tells the owner of an account about a change that has already happened.
	/// A failure is only logged.
	pub(super) fn notify(&self, account: &Account, change: String) {
		if !self.has_mail() {
			return;
		}
		let accounts = self.clone();
		let (name, email) = (account.name.clone(), account.email.clone());
		tokio::spawn(async move {
			let Some(mailer) = &accounts.0.mailer else {
				return;
			};
			let page = accounts.0.sites.main.origin().join("/account");
			let page = page.map_or_else(|_| String::new(), String::from);
			let text = Text {
				subject: "Your Eddington account has changed",
				body: format!(
					"Hello {name},\n\n{change}\n\nIf this wasn't you, tell your administrator at once. You can check your account here:\n\n{page}\n"
				),
			};
			// Already logged, and the change stands.
			let _failed = mailer.send(&name, &email, text).await;
		});
	}
}
