//! Sends captured lines and companion files. A paired collector has one store for each
//! commander in the journal directory, and one that fails doesn't stop the others.
use crate::{
	Store,
	cli::{Args, Interrupt, retry_delay},
	count, pairing,
	recovery::Paused,
	survey::Survey,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use edd_journal_protocol::BatchReceipt;
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use std::{
	collections::BTreeSet,
	time::{Duration, Instant},
};

/// How often to ask about a commander that nobody has accepted yet.
const ASK_AGAIN: Duration = Duration::from_secs(30);
const MAX_COMMANDERS: usize = 64;

/// The credential, and what it lets the collector do.
pub(crate) enum Access {
	/// The server's settings say whose journal this is.
	TokenFile(String),
	/// The server asks for the commander of every upload.
	Paired(String),
}

impl Access {
	/// The credential there is, if any.
	pub(crate) fn load(args: &Args) -> Result<Option<Self>> {
		if let Some(token) = pairing::load(&args.state_dir)? {
			return Ok(Some(Self::Paired(token)));
		}
		let file = args.token_file.as_deref();
		let token = file.map(crate::read_credential_file).transpose()?;
		Ok(token.map(Self::TokenFile))
	}
}

/// The server no longer accepts the credential, which concerns every commander.
#[derive(Debug)]
struct Refused(&'static str);

impl std::fmt::Display for Refused {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(self.0)
	}
}

impl std::error::Error for Refused {}

/// Where the lines of a store go.
enum Standing {
	/// With the server's ID of the commander, if the collector is paired.
	Accepted(Option<String>),
	/// Nobody has accepted the commander. `answer` is what the server said last.
	Waiting { ask: Instant, answer: String },
	/// It failed, and stays so until the collector is started again.
	Stopped,
}

struct Feed {
	store: Store,
	/// The commander's name. Empty until one is known.
	name: String,
	standing: Standing,
	/// The pause after the next failure, in seconds.
	retry_seconds: u64,
	/// When to try again after a failure.
	retry_at: Option<Instant>,
}

impl Feed {
	fn waiting(store: Store, name: String) -> Self {
		Self {
			store,
			name,
			standing: Standing::Waiting {
				ask: Instant::now(),
				answer: String::new(),
			},
			retry_seconds: 1,
			retry_at: None,
		}
	}

	fn is_stopped(&self) -> bool {
		matches!(self.standing, Standing::Stopped)
	}
}

/// The server's answer about a commander.
#[derive(Deserialize)]
struct Answer {
	status: String,
	commander: Option<String>,
	/// Where a person can accept it.
	page: Option<String>,
}

pub(crate) struct Collector {
	args: Args,
	client: reqwest::Client,
	server: Url,
	token: String,
	is_paired: bool,
	interrupt: Interrupt,
	/// `None` if the only store takes every line.
	survey: Option<Survey>,
	/// The first one has the state directory itself.
	feeds: Vec<Feed>,
	/// How many files are held back, if that was said.
	unnamed: Option<usize>,
	/// Commanders whose state directory can't be used, until the next start.
	broken: BTreeSet<String>,
	/// Why the last commander stopped.
	failure: Option<anyhow::Error>,
}

enum Turn {
	/// There may be more to do at once.
	Busy,
	Idle,
	Retry,
	Interrupted,
}

impl Collector {
	pub(crate) fn new(
		args: Args,
		client: reqwest::Client,
		server: Url,
		access: Access,
		store: Store,
		interrupt: Interrupt,
	) -> Self {
		let (token, is_paired) = match access {
			Access::TokenFile(token) => (token, false),
			Access::Paired(token) => (token, true),
		};
		// A store that has a commander never takes another one's lines.
		let is_surveyed = is_paired || store.state.commander.is_some();
		let mut root = Feed::waiting(store, String::new());
		if !is_paired {
			root.standing = Standing::Accepted(None);
		}
		Self {
			args,
			client,
			server,
			token,
			is_paired,
			interrupt,
			survey: is_surveyed.then(Survey::default),
			feeds: vec![root],
			unnamed: None,
			broken: BTreeSet::new(),
			failure: None,
		}
	}

	pub(crate) async fn run(mut self) -> Result<()> {
		loop {
			self.look()?;
			let mut is_busy = false;
			for index in 0..self.feeds.len() {
				let feed = &self.feeds[index];
				if feed.is_stopped() || feed.retry_at.is_some_and(|at| Instant::now() < at) {
					continue;
				}
				self.feeds[index].retry_at = None;
				match self.turn(index).await {
					Ok(Turn::Busy) => is_busy = true,
					Ok(Turn::Idle) => {}
					Ok(Turn::Retry) => {
						// The others don't wait for this one.
						let feed = &mut self.feeds[index];
						feed.retry_at = Some(Instant::now() + retry_delay(feed.retry_seconds)?);
						feed.retry_seconds = (feed.retry_seconds * 2).min(60);
					}
					Ok(Turn::Interrupted) => return Ok(()),
					Err(error)
						if self.feeds.len() + self.broken.len() == 1 || error.is::<Refused>() =>
					{
						return Err(error);
					}
					Err(error) => {
						let feed = &mut self.feeds[index];
						let name = &feed.name;
						if error.is::<Paused>() {
							eprintln!("Commander {name} is left out: {error}");
						} else {
							eprintln!(
								"error: cannot send the journal of commander {name} until the collector is started again: {error:#}"
							);
						}
						feed.standing = Standing::Stopped;
						self.failure = Some(error);
					}
				}
			}
			if self.feeds.iter().all(Feed::is_stopped)
				&& let Some(failure) = self.failure.take()
			{
				return Err(failure.context("no commander's journal can be sent any more"));
			}
			if is_busy {
				// Continue backfill after draining a bounded spool.
				continue;
			}
			if self.args.once {
				return self.failure.take().map_or(Ok(()), |failure| {
					Err(failure.context("not every commander's journal could be sent"))
				});
			}
			let pause = self.pause();
			tokio::select! {
				() = tokio::time::sleep(pause) => {},
				_ = self.interrupt.recv() => return Ok(()),
			}
		}
	}

	/// Until the next poll, or until a retry that is due earlier. If every commander
	/// waits for a retry, until the first of them.
	fn pause(&self) -> Duration {
		let now = Instant::now();
		let poll = Duration::from_secs(self.args.poll_seconds);
		let running = self.feeds.iter().filter(|feed| !feed.is_stopped());
		let waits = running.map(|feed| {
			feed.retry_at
				.map_or(poll, |at| at.saturating_duration_since(now))
		});
		waits.min().unwrap_or(poll)
	}

	/// Finds out who plays in this journal directory.
	fn look(&mut self) -> Result<()> {
		let Some(survey) = &mut self.survey else {
			return Ok(());
		};
		survey.update(&self.args.journal_dir)?;
		let commanders = survey.commanders();
		if self.feeds[0].store.state.commander.is_none()
			&& let Some(main) = main_commander(&self.args, survey, &self.feeds[0].store)?
		{
			self.feeds[0].store.bind(&main)?;
		}
		let unnamed = survey.unnamed();
		if self.unnamed != Some(unnamed) {
			self.unnamed = Some(unnamed);
			if commanders.is_empty() {
				eprintln!(
					"No journal file has the name of a commander yet. Nothing is sent until the game has written one"
				);
			} else if unnamed > 0 {
				eprintln!(
					"The collector does not send {}, because it cannot tell whose journal is in there",
					count(unnamed, "older journal file")
				);
			}
		}
		for (id, name) in commanders {
			let is_own = |feed: &&mut Feed| feed.store.state.commander.as_ref() == Some(&id);
			if let Some(feed) = self.feeds.iter_mut().find(is_own) {
				feed.name = name;
				continue;
			}
			// The token file belongs to one commander.
			if !self.is_paired || self.broken.contains(&id) {
				continue;
			}
			let is_full = self.feeds.len() >= MAX_COMMANDERS;
			let opened = if is_full {
				Err(anyhow!(
					"the collector sends at most {MAX_COMMANDERS} commanders"
				))
			} else {
				own_store(&self.args, &id)
			};
			match opened {
				Ok(store) => self.feeds.push(Feed::waiting(store, name)),
				Err(error) => {
					eprintln!(
						"error: cannot send the journal of commander {name} ({id}) until the collector is started again: {error:#}"
					);
					self.failure = Some(error);
					self.broken.insert(id);
				}
			}
		}
		let root = &mut self.feeds[0];
		if let Some(id) = &root.store.state.commander
			&& root.name.is_empty()
		{
			// None of the files that are left names this one.
			root.name.clone_from(id);
		}
		Ok(())
	}

	/// Sends what one commander has, or asks whether to.
	async fn turn(&mut self, index: usize) -> Result<Turn> {
		let feed = &self.feeds[index];
		if let Standing::Waiting { ask, .. } = &feed.standing {
			if feed.store.state.commander.is_none() || Instant::now() < *ask {
				return Ok(Turn::Idle);
			}
			match self.ask(index).await? {
				Delivery::Complete => {}
				Delivery::Retry => return Ok(Turn::Retry),
				Delivery::Interrupted => return Ok(Turn::Interrupted),
			}
		}
		let Standing::Accepted(commander) = &self.feeds[index].standing else {
			return Ok(Turn::Idle);
		};
		let url = |path: &str| {
			let mut url = self.server.join(path)?;
			if let Some(commander) = commander {
				url.query_pairs_mut().append_pair("commander", commander);
			}
			Ok::<_, anyhow::Error>(url)
		};
		let (events, files) = (url("/v1/collector/events")?, url("/v1/collector/files")?);
		let has_others = self.feeds.len() > 1;
		let feed = &mut self.feeds[index];
		// Only if the collector tells commanders apart.
		let of = if feed.name.is_empty() {
			String::new()
		} else {
			format!(" of commander {}", feed.name)
		};
		let store = &mut feed.store;
		let mut sender = Sender {
			client: &self.client,
			token: &self.token,
			is_paired: self.is_paired,
			once: self.args.once,
			of: &of,
			interrupt: &mut self.interrupt,
			retry_seconds: &mut feed.retry_seconds,
		};
		if !self.args.no_companion_files {
			if has_others && let Some(survey) = &mut self.survey {
				// Someone else may have logged in while the others were sent.
				survey.update(&self.args.journal_dir)?;
			}
			// The files say nothing about whose they are.
			let since = match &self.survey {
				None => Some(None),
				Some(survey) => survey
					.current()
					.filter(|(current, _)| Some(*current) == store.state.commander.as_deref())
					.map(|(_, since)| since),
			};
			if let Some(since) = since {
				store.capture_companions(
					&self.args.journal_dir,
					&self.args.companion_files,
					self.args.max_spool_bytes,
					since,
				)?;
			}
			match sender.upload_companions(&files, store).await? {
				Delivery::Complete => {}
				Delivery::Interrupted => return Ok(Turn::Interrupted),
				Delivery::Retry => {
					ensure!(
						!self.args.once,
						"the server did not take the companion files. They stay on this PC, and the collector sends them again at the next start"
					);
					return Ok(Turn::Retry);
				}
			}
		}
		// Drain previously committed input before reading more journal history.
		let had_pending = !store.state.pending.is_empty();
		let captured = if had_pending {
			0
		} else {
			store.capture_own(
				&self.args.journal_dir,
				self.args.max_spool_bytes,
				self.survey.as_ref(),
			)?
		};
		if captured > 0 {
			eprintln!("Read {}{of}", count(captured, "new journal line"));
		}
		Ok(match sender.upload_journal(&events, store).await? {
			Delivery::Interrupted => Turn::Interrupted,
			Delivery::Retry => Turn::Retry,
			Delivery::Complete if captured > 0 || had_pending => Turn::Busy,
			Delivery::Complete => Turn::Idle,
		})
	}

	/// Asks the server where a commander's lines go.
	async fn ask(&mut self, index: usize) -> Result<Delivery> {
		let feed = &mut self.feeds[index];
		let state = &feed.store.state;
		let request = self
			.client
			.post(self.server.join("/v1/collector/commanders")?)
			.bearer_auth(&self.token)
			.json(&serde_json::json!({
				"frontier_id": state.commander, "name": feed.name, "stream_id": state.stream_id,
			}));
		let answered = async {
			let response = request.send().await?;
			let status = response.status();
			Ok::<_, reqwest::Error>((status, response.bytes().await?))
		};
		let answered = tokio::select! {
			answered = answered => answered,
			_ = self.interrupt.recv() => return Ok(Delivery::Interrupted),
		};
		let (status, body) = match answered {
			Ok((status, _)) if is_temporary(status) => {
				ensure!(
					!self.args.once,
					"the server answered {status}. Nothing was sent"
				);
				eprintln!(
					"warning: the server answered {status} when asked about commander {}. The collector tries again soon",
					feed.name
				);
				return Ok(Delivery::Retry);
			}
			Ok(answered) => answered,
			Err(error) if self.args.once => return Err(error).context("cannot reach the server"),
			Err(error) => {
				eprintln!(
					"warning: cannot reach the server: {error}. The collector tries again soon"
				);
				return Ok(Delivery::Retry);
			}
		};
		check_credential(status, self.is_paired)?;
		if !status.is_success() {
			let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
			let reason = match body["error"].as_str() {
				Some("commander_taken") => "its journal belongs to another paired collector",
				Some("too_many_commanders") => "the server has no room for another commander",
				Some("unknown_commander") => "the server no longer has this commander",
				_ => "the server refused it",
			};
			bail!("{reason} ({status})");
		}
		feed.retry_seconds = 1;
		let answer: Answer = serde_json::from_slice(&body).context("invalid answer")?;
		let id = state.commander.as_deref().unwrap_or_default();
		if let ("accepted", Some(commander)) = (answer.status.as_str(), answer.commander) {
			eprintln!("Sending the journal of commander {} ({id})", feed.name);
			feed.standing = Standing::Accepted(Some(commander));
			return Ok(Delivery::Complete);
		}
		let Standing::Waiting { ask, answer: last } = &mut feed.standing else {
			return Ok(Delivery::Complete);
		};
		*ask = Instant::now() + ASK_AGAIN;
		if *last != answer.status {
			let page = answer.page.as_deref().unwrap_or("the account page");
			let name = &feed.name;
			if answer.status == "declined" {
				eprintln!(
					"Commander {name} ({id}) was declined, so their journal stays on this PC. To accept them after all, open {page}"
				);
			} else {
				eprintln!(
					"Commander {name} ({id}) is new. Their journal stays on this PC until you accept them at {page}"
				);
			}
			*last = answer.status;
		}
		Ok(Delivery::Complete)
	}
}

/// Whose lines the state directory itself has. `None` if no file names anyone yet.
pub(crate) fn main_commander(
	args: &Args,
	survey: &Survey,
	store: &Store,
) -> Result<Option<String>> {
	let named = args.commander.as_deref();
	if let Some(own) = &store.state.commander {
		ensure!(
			named.is_none_or(|named| named == own),
			"the state directory belongs to commander {own}, so --commander can't change it"
		);
		return Ok(Some(own.clone()));
	}
	let Some(named) = named else {
		return survey.main_commander(store.captured());
	};
	ensure!(
		(1..=32).contains(&named.len()) && named.bytes().all(|b| b.is_ascii_alphanumeric()),
		"--commander takes a Frontier ID, such as F1234567"
	);
	Ok(Some(named.to_owned()))
}

/// The state directory of a commander beside the main one.
fn own_store(args: &Args, id: &str) -> Result<Store> {
	let mut store = Store::open(&args.state_dir.join("commanders").join(id))?;
	store.enroll(&args.collector_id)?;
	store.bind(id)?;
	Ok(store)
}

fn is_temporary(status: StatusCode) -> bool {
	status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

fn check_credential(status: StatusCode, is_paired: bool) -> Result<()> {
	if is_paired && status == StatusCode::UNAUTHORIZED {
		return Err(Refused(
			"the server no longer accepts this collector; pair it again with --pair. Nothing is lost",
		)
		.into());
	}
	Ok(())
}

enum Delivery {
	Complete,
	Retry,
	Interrupted,
}

struct Sender<'a> {
	client: &'a reqwest::Client,
	token: &'a str,
	is_paired: bool,
	once: bool,
	/// Ends a message with whose lines these are, or is empty.
	of: &'a str,
	interrupt: &'a mut Interrupt,
	retry_seconds: &'a mut u64,
}

impl Sender<'_> {
	/// Says why journal lines have to be sent again. That is an error if the collector
	/// should run only once.
	fn keep_lines(&self, problem: &str) -> Result<()> {
		ensure!(!self.once, "{problem}. They stay on this PC");
		eprintln!("warning: {problem}. They stay on this PC, and the collector tries again soon");
		Ok(())
	}

	async fn upload_companions(&mut self, url: &Url, store: &mut Store) -> Result<Delivery> {
		let snapshots: Vec<_> = store.state.companion_pending.values().cloned().collect();
		let mut failed = false;
		for snapshot in snapshots {
			let result = tokio::select! {
				result = self.client.post(url.clone()).bearer_auth(self.token).json(&snapshot).send() => result,
				_ = self.interrupt.recv() => return Ok(Delivery::Interrupted),
			};
			match result {
				Ok(mut response) if response.status().is_success() => {
					let mut bytes = Vec::new();
					loop {
						let chunk = tokio::select! {
							result = response.chunk() => result,
							_ = self.interrupt.recv() => return Ok(Delivery::Interrupted),
						};
						let chunk = match chunk {
							Ok(Some(chunk)) => chunk,
							Ok(None) => break,
							Err(_) if self.once => {
								bail!(
									"the connection broke before the server confirmed {}. The collector sends it again at the next start",
									snapshot.name
								)
							}
							Err(_) => {
								failed = true;
								break;
							}
						};
						ensure!(
							bytes.len() + chunk.len() <= 4096,
							"companion receipt too large"
						);
						bytes.extend_from_slice(&chunk);
					}
					if failed {
						break;
					}
					let receipt: serde_json::Value = serde_json::from_slice(&bytes)?;
					ensure!(
						receipt["name"].as_str() == Some(&snapshot.name)
							&& receipt["sha256"].as_str() == Some(&snapshot.sha256),
						"invalid companion receipt"
					);
					store.acknowledge_companion(&snapshot.name, &snapshot.sha256)?;
					*self.retry_seconds = 1;
					eprintln!("The server has stored {}", snapshot.name);
				}
				Ok(response) if !is_temporary(response.status()) => {
					check_credential(response.status(), self.is_paired)?;
					bail!(
						"the server refused {} ({}). It stays on this PC. Check the server address, the collector ID and the credential. If they are right, update the server, or use --no-companion-files",
						snapshot.name,
						response.status()
					)
				}
				_ => {
					failed = true;
					break;
				}
			}
		}
		Ok(if failed {
			Delivery::Retry
		} else {
			Delivery::Complete
		})
	}

	async fn upload_journal(&mut self, url: &Url, store: &mut Store) -> Result<Delivery> {
		let mut network_failed = false;
		while let Some(batch) = store.next_batch()? {
			let payload = serde_json::to_vec(&batch)?;
			eprintln!(
				"Sending {} of {}{}",
				batch.records.len(),
				count(store.state.pending.len(), "waiting journal line"),
				self.of
			);
			let request = self
				.client
				.post(url.clone())
				.bearer_auth(self.token)
				.header(reqwest::header::CONTENT_TYPE, "application/json")
				.body(payload);
			let result = tokio::select! {
				result = request.send() => result,
				_ = self.interrupt.recv() => return Ok(Delivery::Interrupted),
			};
			let response = match result {
				Ok(response) => response,
				Err(error) if self.once => {
					return Err(error).context("cannot send journal lines. They stay on this PC");
				}
				Err(error) => {
					self.keep_lines(&format!(
						"cannot send journal lines, because the server cannot be reached: {error}"
					))?;
					network_failed = true;
					break;
				}
			};
			let status = response.status();
			if !status.is_success() {
				if is_temporary(status) {
					self.keep_lines(&format!(
						"the server did not take the journal lines, but answered {status}"
					))?;
					network_failed = true;
					break;
				}
				check_credential(status, self.is_paired)?;
				bail!(
					"the server refused the journal lines ({status}). They stay on this PC. Check the server address, the collector ID and the credential"
				);
			}
			// Keep response allocation bounded even for a faulty server.
			let mut response = response;
			let mut bytes = Vec::new();
			loop {
				let chunk = tokio::select! {
					result = response.chunk() => result,
					_ = self.interrupt.recv() => return Ok(Delivery::Interrupted),
				};
				let chunk = match chunk {
					Ok(Some(chunk)) => chunk,
					Ok(None) => break,
					Err(_) => {
						self.keep_lines(
							"the connection broke before the server confirmed the journal lines",
						)?;
						network_failed = true;
						break;
					}
				};
				ensure!(
					bytes.len() + chunk.len() <= 1024 * 1024,
					"the server's answer has more than 1 MiB. The journal lines stay on this PC"
				);
				bytes.extend_from_slice(&chunk);
			}
			if network_failed {
				break;
			}
			let receipt: BatchReceipt = serde_json::from_slice(&bytes).context(
				"cannot understand the server's answer. The journal lines stay on this PC",
			)?;
			if let Err(error) = store.acknowledge(&batch, &receipt) {
				if !self.once && error.is::<crate::NoProgressReceipt>() {
					self.keep_lines("the server confirmed none of the journal lines")?;
					network_failed = true;
					break;
				}
				return Err(error);
			}
			eprintln!(
				"The server has stored all journal lines up to number {}{}. Still waiting to be sent: {}",
				receipt.received_through,
				self.of,
				store.state.pending.len()
			);
			*self.retry_seconds = 1;
		}
		Ok(if network_failed {
			Delivery::Retry
		} else {
			Delivery::Complete
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::cli::listen_for_interrupt;
	use clap::Parser;

	#[tokio::test]
	async fn one_commander_that_fails_does_not_delay_the_others() -> Result<()> {
		let folder = std::env::temp_dir().join(format!("edd-sending-{}", uuid::Uuid::new_v4()));
		std::fs::create_dir_all(folder.join("journals"))?;
		std::fs::create_dir_all(folder.join("state/commanders"))?;
		for id in ["F1", "F2", "F3"] {
			std::fs::write(
				folder.join(format!(
					"journals/Journal.2026-01-0{}T000000.01.log",
					&id[1..]
				)),
				format!("{{\"event\":\"Commander\",\"FID\":\"{id}\",\"Name\":\"{id}\"}}\n"),
			)?;
		}
		// Nothing can be stored for this one.
		std::fs::write(folder.join("state/commanders/F2"), "not a directory")?;
		let path = |name: &str| folder.join(name).into_os_string();
		let args = Args::try_parse_from([
			"collector".into(),
			"--server=http://127.0.0.1:9".into(),
			"--collector-id=game-pc".into(),
			"--commander=F1".into(),
			"--journal-dir".into(),
			path("journals"),
			"--state-dir".into(),
			path("state"),
		])?;
		let mut store = Store::open(&args.state_dir)?;
		store.enroll("game-pc")?;
		let (server, access) = (args.server.parse()?, Access::Paired("token".into()));
		let interrupt = listen_for_interrupt()?;
		let client = reqwest::Client::new();
		let mut collector = Collector::new(args, client, server, access, store, interrupt);
		collector.look()?;
		collector.look()?;
		let names: Vec<_> = collector.feeds.iter().map(|feed| &*feed.name).collect();
		assert_eq!(names, ["F1", "F3"]);
		assert!(collector.failure.is_some() && collector.broken.contains("F2"));

		let poll = Duration::from_secs(2);
		assert_eq!(collector.pause(), poll);
		let now = Instant::now();
		collector.feeds[0].retry_at = Some(now + Duration::from_secs(60));
		assert_eq!(collector.pause(), poll);
		collector.feeds[1].retry_at = Some(now + Duration::from_secs(30));
		assert!(collector.pause() > poll * 10);
		collector.feeds[1].standing = Standing::Stopped;
		assert!(collector.pause() > poll * 20);
		drop(collector);
		std::fs::remove_dir_all(folder)?;
		Ok(())
	}
}
