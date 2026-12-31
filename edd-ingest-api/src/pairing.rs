//! Uploads of collectors that a signed-in user approved, and the commanders that
//! they add. Accounts keep the collectors, this module the commanders' journals.
use crate::{
	commanders::{Commanders, Entry},
	config::{CommanderSettings, MAX_COMMANDERS},
	failure::{Failure, FailureKind, fail, unavailable},
	routes::HttpError,
	startup::Opening,
};
use anyhow::{Context, Result};
use axum::{
	Json,
	body::to_bytes,
	extract::Request,
	http::{HeaderMap, HeaderValue, header},
	response::{IntoResponse, Response},
};
use edd_accounts::{Accounts, AddedCommander, Collector, Decision, Report};
use edd_domain::CommanderId;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone)]
pub(crate) struct Pairing(Arc<Inner>);

struct Inner {
	accounts: Accounts,
	commanders: Commanders,
	opening: Opening,
	/// One directory for each added commander.
	root: PathBuf,
	parser: u32,
	/// Held while a commander is added.
	adding: tokio::sync::Mutex<()>,
}

/// Why a request of a collector is refused.
pub(crate) enum Refused {
	Account(edd_accounts::Failure),
	Here(Failure),
}

impl From<edd_accounts::Failure> for Refused {
	fn from(failure: edd_accounts::Failure) -> Self {
		Self::Account(failure)
	}
}

impl From<Failure> for Refused {
	fn from(failure: Failure) -> Self {
		Self::Here(failure)
	}
}

impl IntoResponse for Refused {
	fn into_response(self) -> Response {
		match self {
			Self::Account(failure) => failure.into_response(),
			Self::Here(failure) => HttpError::from(failure).into_response(),
		}
	}
}

/// What a collector says about a commander in its journal files.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Found {
	frontier_id: String,
	name: String,
	/// The stream that its records come in.
	stream_id: String,
}

impl Pairing {
	pub(crate) fn new(
		accounts: Accounts,
		commanders: Commanders,
		opening: Opening,
		root: PathBuf,
		parser: Option<u32>,
	) -> Self {
		Self(Arc::new(Inner {
			accounts,
			commanders,
			opening,
			root,
			parser: parser.unwrap_or(edd_commander_state::MATERIAL_SPEND_PARSER_VERSION),
			adding: tokio::sync::Mutex::default(),
		}))
	}

	/// Opens the commanders that were added before.
	pub(crate) async fn open(&self) -> Result<()> {
		let added = self.0.accounts.added_commanders().await;
		let added = added.map_err(|_logged| anyhow::anyhow!("cannot read the added commanders"))?;
		for commander in added {
			let id = CommanderId::new(commander.commander.clone())?;
			// The settings have it now.
			if self.0.commanders.choose(Some(id.as_str())).is_ok() {
				continue;
			}
			let name = id.as_str().to_owned();
			if let Err(error) = self.0.open(id, commander).await {
				// Its collector's next question tries again.
				eprintln!(
					"warning: commander {name} is unavailable. The API tries again when the collector asks: {}",
					edd_pg_session::safe_cause(&error)
				);
			}
		}
		Ok(())
	}

	/// Opens an added commander whose journal could not be opened earlier.
	pub(crate) async fn reopen(&self, commander: &str) -> Result<(), Refused> {
		self.0.reopen(commander).await
	}

	pub(crate) async fn collector(&self, headers: &HeaderMap) -> Result<Collector, Refused> {
		Ok(self.0.accounts.collector(headers).await?)
	}

	/// Tells a collector where to send the events of a commander.
	pub(crate) async fn report(&self, collector: Collector, request: Request) -> Response {
		let body =
			tokio::time::timeout(Duration::from_secs(5), to_bytes(request.into_body(), 4096));
		let found = match body.await {
			Ok(Ok(bytes)) => serde_json::from_slice::<Found>(&bytes).ok(),
			Ok(Err(_)) | Err(_) => None,
		};
		let asked = found.and_then(|found| {
			let report = Report::new(found.frontier_id, found.name)?;
			(1..=128)
				.contains(&found.stream_id.len())
				.then_some((report, found.stream_id))
		});
		let Some((report, stream)) = asked else {
			return HttpError::from(fail(FailureKind::Invalid, "invalid_commander"))
				.into_response();
		};
		let inner = Arc::clone(&self.0);
		// A commander is added completely even if the collector hangs up.
		let answer =
			tokio::spawn(async move { inner.answer(&collector, &report, &stream).await }).await;
		let mut response = match answer {
			Ok(Ok(answer)) => Json(answer).into_response(),
			Ok(Err(refused)) => refused.into_response(),
			Err(error) => {
				let failure = unavailable("commander_unavailable", error);
				HttpError::from(failure).into_response()
			}
		};
		let headers = response.headers_mut();
		headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
		response
	}
}

impl Inner {
	async fn answer(
		&self,
		collector: &Collector,
		report: &Report,
		stream: &str,
	) -> Result<Value, Refused> {
		let decision = match self.accounts.report_commander(collector, report).await? {
			linked @ Decision::Linked(_) => linked,
			_ => self.decide(collector, report, stream).await?,
		};
		let page = self.accounts.account_page();
		Ok(match decision {
			Decision::Linked(id) => {
				self.reopen(&id).await?;
				self.commanders.choose(Some(&id))?.app()?;
				json!({"status": "accepted", "commander": id})
			}
			Decision::Declined => json!({"status": "declined", "page": page}),
			Decision::Accepted | Decision::Waiting => {
				json!({"status": "waiting", "page": page})
			}
		})
	}

	async fn reopen(&self, id: &str) -> Result<(), Refused> {
		if self.commanders.choose(Some(id)).is_ok() {
			return Ok(());
		}
		let _adding = self.adding.lock().await;
		let added = self.accounts.added_commanders().await?;
		let Some(added) = added.into_iter().find(|added| added.commander == id) else {
			return Ok(());
		};
		if self.commanders.choose(Some(id)).is_ok() {
			return Ok(());
		}
		let refuse = |error| unavailable("commander_unavailable", error);
		let id = CommanderId::new(id.to_owned()).map_err(refuse)?;
		Ok(self.open(id, added).await.map_err(refuse)?)
	}

	/// Finds or adds the commander, unless a person has to answer first.
	async fn decide(
		&self,
		collector: &Collector,
		report: &Report,
		stream: &str,
	) -> Result<Decision, Refused> {
		let _adding = self.adding.lock().await;
		let decision = self.accounts.report_commander(collector, report).await?;
		if !matches!(decision, Decision::Waiting | Decision::Accepted) {
			return Ok(decision);
		}
		let link = async |commander: &str, is_added| {
			let linked = self
				.accounts
				.link_commander(collector, report, commander, is_added);
			linked.await
		};
		let (same, empty) = self.known(collector.name(), stream).await?;
		if let Some(id) = same {
			// This collector's journal is here already, so nothing is new.
			return if link(&id, false).await? {
				Ok(Decision::Linked(id))
			} else {
				Err(fail(FailureKind::Forbidden, "commander_taken").into())
			};
		}
		if decision == Decision::Waiting {
			return Ok(decision);
		}
		// The settings describe a commander for this collector that has no journal yet.
		if let Some(id) = empty
			&& link(&id, false).await?
		{
			return Ok(Decision::Linked(id));
		}
		if self.commanders.all().len() >= MAX_COMMANDERS {
			return Err(fail(FailureKind::Conflict, "too_many_commanders").into());
		}
		let id = new_id(report.name());
		if !link(id.as_str(), true).await? {
			return Err(fail(FailureKind::Unavailable, "commander_unavailable").into());
		}
		let added = AddedCommander {
			commander: id.as_str().to_owned(),
			name: report.name().to_owned(),
			collector: collector.name().to_owned(),
		};
		self.open(id.clone(), added)
			.await
			.map_err(|error| unavailable("commander_unavailable", error))?;
		Ok(Decision::Linked(id.as_str().to_owned()))
	}

	/// The collector's commander that has this stream, and one that has none yet.
	async fn known(
		&self,
		collector: &str,
		stream: &str,
	) -> Result<(Option<String>, Option<String>), Failure> {
		let mut empty = None;
		for entry in self.commanders.all() {
			if entry.collector != collector {
				continue;
			}
			// Without its data nobody can say whether the stream is there.
			match entry.app()?.stream().await? {
				Some(own) if own == stream => return Ok((Some(entry.id.as_str().into()), None)),
				Some(_) => {}
				None => {
					empty.get_or_insert_with(|| entry.id.as_str().to_owned());
				}
			}
		}
		Ok((None, empty))
	}

	/// Adds a commander to the list, but only if its journal can be opened. So a later
	/// question of its collector can try again.
	async fn open(&self, id: CommanderId, added: AddedCommander) -> Result<()> {
		let is_taken = |entry: &Arc<Entry>| entry.name == added.name;
		let name = if self.commanders.all().iter().any(is_taken) {
			format!("{} ({})", added.name, added.collector)
		} else {
			added.name
		};
		let settings = CommanderSettings {
			name: Some(name),
			collector_id: added.collector,
			data_dir: self.root.join(id.as_str()),
			token_file: PathBuf::new(),
			interest_token_file: None,
			commander_sql_config: None,
			journal_parser_version: Some(self.parser),
		};
		let credentials = self.opening.credentials.for_paired()?;
		std::fs::create_dir_all(&self.root).context("the directory of added commanders")?;
		let (entry, failure) = self.opening.entry(id, settings, credentials).await?;
		if let Some(failure) = failure {
			return Err(failure);
		}
		self.commanders.add(entry);
		Ok(())
	}
}

/// An ID that a person can recognize and that no other commander has.
fn new_id(name: &str) -> CommanderId {
	let words: Vec<String> = name
		.split(|ch: char| !ch.is_ascii_alphanumeric())
		.filter(|word| !word.is_empty())
		.map(str::to_ascii_lowercase)
		.collect();
	let mut start = words.join("-");
	start.truncate(40);
	if start.is_empty() {
		start.push_str("commander");
	}
	let unique = uuid::Uuid::new_v4().simple().to_string();
	CommanderId::new(format!("{start}-{}", &unique[..8])).expect("only letters, digits and hyphens")
}

#[cfg(all(test, unix))]
mod collector_tests;
#[cfg(test)]
mod tests;
