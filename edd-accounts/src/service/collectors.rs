//! Pairing collectors, and the commanders that they report.
use super::{Accounts, Session, new_token, require_recent};
use crate::{
	database::{Added, CollectorRow, NewCollector, PairedCollector},
	device::{Refusal, Started},
	failure::Failure,
	permission::{Operation, Resource},
	secret::{Token, TokenHash},
};
use axum::http::{HeaderMap, header};
use uuid::Uuid;

/// A collector with a valid credential.
#[derive(Clone, Debug)]
pub struct Collector(PairedCollector);

impl Collector {
	/// What it calls itself in its uploads.
	#[must_use]
	pub fn name(&self) -> &str {
		&self.0.name
	}

	/// Whether it may upload for this commander.
	#[must_use]
	pub fn reports(&self, commander: &str) -> bool {
		self.0.commanders.iter().any(|own| own == commander)
	}
}

/// A commander that a collector's journal names.
#[derive(Clone, Debug)]
pub struct Report {
	frontier_id: String,
	name: String,
}

impl Report {
	/// `None` if the journal could not have said this.
	#[must_use]
	pub fn new(frontier_id: String, name: String) -> Option<Self> {
		let is_id = (1..=32).contains(&frontier_id.len())
			&& frontier_id.bytes().all(|b| b.is_ascii_alphanumeric());
		let is_name =
			(1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control);
		(is_id && is_name).then_some(Self { frontier_id, name })
	}

	#[must_use]
	pub fn name(&self) -> &str {
		&self.name
	}
}

/// What to do with the events of a reported commander.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
	/// They belong to the commander with this ID.
	Linked(String),
	/// A person accepted the commander. The API has to give it an ID.
	Accepted,
	/// Nobody has answered yet.
	Waiting,
	Declined,
}

/// A commander that the API keeps because a person accepted it.
#[derive(Clone, Debug)]
pub struct AddedCommander {
	pub commander: String,
	pub name: String,
	/// The name of the collector that uploads for it.
	pub collector: String,
}

impl Accounts {
	/// The collector that sent these headers.
	///
	/// # Errors
	/// Returns the answer to send if the credential is wrong or was revoked, or if
	/// the database is unavailable.
	pub async fn collector(&self, headers: &HeaderMap) -> Result<Collector, Failure> {
		let mut sent = headers.get_all(header::AUTHORIZATION).iter();
		let token = sent
			.next()
			.filter(|_| sent.next().is_none())
			.and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
			.and_then(TokenHash::of)
			.ok_or(Failure::CollectorRefused)?;
		let found = self.0.database.collector(token).await?;
		found.map(Collector).ok_or(Failure::CollectorRefused)
	}

	/// Notes a commander that a collector found, and says what to do with its events.
	///
	/// # Errors
	/// Returns an error if the collector would have more than 64 commanders, or if the
	/// database is unavailable.
	pub async fn report_commander(
		&self,
		collector: &Collector,
		report: &Report,
	) -> Result<Decision, Failure> {
		let known = self
			.0
			.database
			.report_commander(collector.0.id, &report.frontier_id, &report.name)
			.await?;
		Ok(match (known.commander, known.is_accepted) {
			(Some(commander), _) => Decision::Linked(commander),
			(None, Some(true)) => Decision::Accepted,
			(None, Some(false)) => Decision::Declined,
			(None, None) => Decision::Waiting,
		})
	}

	/// Sends the events of a reported commander to the one with this ID. `is_added`
	/// says that the API has it only because of this. Returns false if the ID belongs
	/// to another collector.
	///
	/// # Errors
	/// Returns an error if the database is unavailable.
	pub async fn link_commander(
		&self,
		collector: &Collector,
		report: &Report,
		commander: &str,
		is_added: bool,
	) -> Result<bool, Failure> {
		self.0
			.database
			.link_commander(collector.0.id, &report.frontier_id, commander, is_added)
			.await
	}

	/// The commanders to open besides those in the settings.
	///
	/// # Errors
	/// Returns an error if the database is unavailable.
	pub async fn added_commanders(&self) -> Result<Vec<AddedCommander>, Failure> {
		let added = self.0.database.added_commanders().await?;
		let open = |added: Added| AddedCommander {
			commander: added.commander,
			name: added.name,
			collector: added.collector,
		};
		Ok(added.into_iter().map(open).collect())
	}

	/// The page where a person enters the code of a collector.
	pub(crate) fn pairing_page(&self) -> String {
		self.page("/pair")
	}

	/// The page where a person accepts new commanders.
	#[must_use]
	pub fn account_page(&self) -> String {
		self.page("/account")
	}

	fn page(&self, path: &str) -> String {
		let mut page = self.0.sites.main.origin().clone();
		page.set_path(path);
		page.into()
	}

	/// `None` if too many collectors wait already.
	pub(crate) fn start_pairing(
		&self,
		collector: NewCollector,
	) -> Result<Option<Started>, Failure> {
		self.0.devices.start(collector).map_err(|error| {
			eprintln!("account_token_error reason={error}");
			Failure::Unavailable
		})
	}

	/// The credential of an approved collector, which is given out once.
	pub(crate) async fn finish_pairing(
		&self,
		device: TokenHash,
	) -> Result<Result<Token, Refusal>, Failure> {
		let inner = &self.0;
		let approved = match inner.devices.poll(device) {
			Ok(approved) => approved,
			Err(refusal) => return Ok(Err(refusal)),
		};
		let token = new_token()?;
		let collector = approved.collector();
		let stored = inner.database.pair(collector, token.hash(), approved.by);
		match stored.await {
			Ok(account) => {
				let name = &collector.name;
				self.notify(
					&account,
					format!(
						"The collector {name} can now upload game events, because you approved it."
					),
				);
				Ok(Ok(token))
			}
			Err(Failure::Unavailable) => {
				inner.devices.put_back(approved);
				Err(Failure::Unavailable)
			}
			Err(failure) => Err(failure),
		}
	}

	/// Whether the collector was paired before. Only the same user or an administrator
	/// may do so again, because its commanders stay linked.
	async fn check_earlier(
		&self,
		session: &Session,
		collector: &NewCollector,
	) -> Result<bool, Failure> {
		let account = &session.row.account;
		match self.0.database.paired_by(collector.installation).await? {
			None => Ok(false),
			Some(by) if account.can(Operation::Change, Resource::Collector(by)) => Ok(true),
			Some(_) => Err(Failure::AdminRequired),
		}
	}

	/// The name of the collector that shows a code, and whether it was paired before.
	pub(crate) async fn waiting_collector(
		&self,
		session: &Session,
		code: &str,
	) -> Result<(String, bool), Failure> {
		let collector = self.0.devices.look(session.row.account.id, code)?;
		let is_known = self.check_earlier(session, &collector).await?;
		Ok((collector.name, is_known))
	}

	pub(crate) async fn answer_collector(
		&self,
		session: &Session,
		code: &str,
		approve: bool,
	) -> Result<(), Failure> {
		let (devices, account) = (&self.0.devices, session.row.account.id);
		if approve {
			require_recent(session)?;
			let collector = devices.look(account, code)?;
			self.check_earlier(session, &collector).await?;
		}
		devices.answer(account, code, approve)
	}

	/// The collectors that the user may manage.
	pub(crate) async fn collectors(&self, session: &Session) -> Result<Vec<CollectorRow>, Failure> {
		let account = &session.row.account;
		let sees_all = account.can(Operation::Read, Resource::Collectors);
		let own = (!sees_all).then_some(account.id);
		self.0.database.collectors(own).await
	}

	pub(crate) async fn answer_commander(
		&self,
		session: &Session,
		collector: Uuid,
		frontier_id: &str,
		accept: bool,
	) -> Result<(), Failure> {
		require_recent(session)?;
		self.0
			.database
			.answer_commander(&session.row, collector, frontier_id, accept)
			.await
	}

	pub(crate) async fn revoke_collector(
		&self,
		session: &Session,
		collector: Uuid,
	) -> Result<(), Failure> {
		require_recent(session)?;
		self.0
			.database
			.revoke_collector(&session.row, collector)
			.await
	}
}
