//! Sends captured lines and companion files. A paired collector has one store for each
//! commander in the journal directory, and one that fails doesn't stop the others.
use crate::{
	Store,
	cli::{Args, Interrupt, retry_delay},
	pairing,
	survey::Survey,
};
use anyhow::{Context, Result, bail, ensure};
use edd_journal_protocol::BatchReceipt;
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use std::time::{Duration, Instant};

/// How often to ask about a commander that nobody has accepted yet.
const ASK_AGAIN: Duration = Duration::from_secs(30);
const MAX_COMMANDERS: usize = 64;

/// The credential, and what it lets the collector do.
pub(crate) enum Access {
	/// The server's settings say whose journal this is.
	TokenFile(String),
	/// The server asks for the commander of every upload.
	Paired(String),
	/// There is none yet.
	Unpaired,
}

impl Access {
	pub(crate) fn load(args: &Args) -> Result<Self> {
		if let Some(token) = pairing::load(&args.state_dir)? {
			return Ok(Self::Paired(token));
		}
		let file = args.token_file.as_deref();
		Ok(match file.map(crate::read_credential_file).transpose()? {
			Some(token) => Self::TokenFile(token),
			None => Self::Unpaired,
		})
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
	retry_seconds: u64,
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
			Access::Unpaired => unreachable!("the collector was paired first"),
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
			retry_seconds: 1,
		}
	}

	pub(crate) async fn run(mut self) -> Result<()> {
		let mut failure = None;
		loop {
			self.look()?;
			let (mut is_busy, mut retries) = (false, false);
			for index in 0..self.feeds.len() {
				if self.feeds[index].is_stopped() {
					continue;
				}
				match self.turn(index).await {
					Ok(Turn::Busy) => is_busy = true,
					Ok(Turn::Idle) => {}
					Ok(Turn::Retry) => retries = true,
					Ok(Turn::Interrupted) => return Ok(()),
					Err(error) if self.feeds.len() == 1 || error.is::<Refused>() => {
						return Err(error);
					}
					Err(error) => {
						let feed = &mut self.feeds[index];
						eprintln!("commander {} stopped: {error:#}", feed.name);
						feed.standing = Standing::Stopped;
						failure = Some(error);
					}
				}
			}
			if self.feeds.iter().all(Feed::is_stopped)
				&& let Some(failure) = failure
			{
				return Err(failure.context("every commander stopped"));
			}
			let pause = if retries {
				let pause = retry_delay(self.retry_seconds)?;
				self.retry_seconds = (self.retry_seconds * 2).min(60);
				pause
			} else if is_busy {
				// Continue backfill after draining a bounded spool.
				continue;
			} else if self.args.once {
				return failure.map_or(Ok(()), |failure| {
					Err(failure.context("a commander stopped; the others were sent"))
				});
			} else {
				Duration::from_secs(self.args.poll_seconds)
			};
			tokio::select! {
				() = tokio::time::sleep(pause) => {},
				_ = self.interrupt.recv() => return Ok(()),
			}
		}
	}

	/// Finds out who plays in this journal directory.
	fn look(&mut self) -> Result<()> {
		let Some(survey) = &mut self.survey else {
			return Ok(());
		};
		survey.update(&self.args.journal_dir)?;
		let commanders = survey.commanders();
		if self.feeds[0].store.state.commander.is_none()
			&& let Some(main) = survey.main_commander(self.feeds[0].store.captured())
		{
			self.feeds[0].store.bind(&main)?;
		}
		let unnamed = survey.unnamed();
		if self.unnamed != Some(unnamed) {
			self.unnamed = Some(unnamed);
			if commanders.is_empty() {
				eprintln!("no journal file names a commander yet; nothing is sent until one does");
			} else if unnamed > 0 {
				eprintln!("{unnamed} journal files name no known commander and are not sent");
			}
		}
		for (id, name) in commanders {
			let is_own = |feed: &&mut Feed| feed.store.state.commander.as_ref() == Some(&id);
			if let Some(feed) = self.feeds.iter_mut().find(is_own) {
				feed.name = name;
				continue;
			}
			// The token file belongs to one commander.
			if !self.is_paired {
				continue;
			}
			ensure!(
				self.feeds.len() < MAX_COMMANDERS,
				"the journal directory names more than {MAX_COMMANDERS} commanders"
			);
			let directory = self.args.state_dir.join("commanders").join(&id);
			let mut store = Store::open(&directory)?;
			store.enroll(&self.args.collector_id)?;
			store.bind(&id)?;
			self.feeds.push(Feed::waiting(store, name));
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
		let store = &mut self.feeds[index].store;
		let mut sender = Sender {
			client: &self.client,
			token: &self.token,
			is_paired: self.is_paired,
			once: self.args.once,
			interrupt: &mut self.interrupt,
			retry_seconds: &mut self.retry_seconds,
		};
		if !self.args.no_companion_files {
			// The files say nothing about whose they are.
			let since = match &self.survey {
				None => Some(None),
				Some(survey) => survey
					.current()
					.filter(|(current, _)| Some(*current) == store.state.commander.as_deref())
					.map(|(_, since)| since),
			};
			if let Some(since) = since {
				store.capture_companions_since(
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
						"companion delivery unavailable; pending snapshot retained"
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
			eprintln!("captured {captured} complete journal lines");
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
					"server returned {status}; nothing was sent"
				);
				eprintln!("server returned {status}; asking again");
				return Ok(Delivery::Retry);
			}
			Ok(answered) => answered,
			Err(error) if self.args.once => return Err(error).context("cannot reach the server"),
			Err(error) => {
				eprintln!("server unavailable: {error}");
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
		self.retry_seconds = 1;
		let answer: Answer = serde_json::from_slice(&body).context("invalid answer")?;
		let id = state.commander.as_deref().unwrap_or_default();
		if let ("accepted", Some(commander)) = (answer.status.as_str(), answer.commander) {
			eprintln!("sending the journal of commander {} ({id})", feed.name);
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
				eprintln!("commander {name} ({id}) was declined; to accept it, open {page}");
			} else {
				eprintln!(
					"commander {name} ({id}) is new; its journal stays here until you accept it at {page}"
				);
			}
			*last = answer.status;
		}
		Ok(Delivery::Complete)
	}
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
	interrupt: &'a mut Interrupt,
	retry_seconds: &'a mut u64,
}

impl Sender<'_> {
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
								bail!("companion receipt interrupted; snapshot retained")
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
					eprintln!("companion delivered: {}", snapshot.name);
				}
				Ok(response) if !is_temporary(response.status()) => {
					check_credential(response.status(), self.is_paired)?;
					bail!(
						"companion upload returned {}; pending snapshot retained; upgrade server or use --no-companion-files",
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
				"sending {} journal records; pending={}",
				batch.records.len(),
				store.state.pending.len()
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
					return Err(error)
						.context("delivery failed; pending journal lines remain durable");
				}
				Err(error) => {
					eprintln!("delivery unavailable; pending lines retained: {error}");
					network_failed = true;
					break;
				}
			};
			let status = response.status();
			if !status.is_success() {
				if is_temporary(status) {
					ensure!(
						!self.once,
						"server returned {status}; pending journal lines remain durable"
					);
					eprintln!("server returned {status}; pending lines retained");
					network_failed = true;
					break;
				}
				check_credential(status, self.is_paired)?;
				bail!(
					"server returned {status}; check enrollment/token/request; pending lines remain durable"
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
					Err(_) if self.once => {
						bail!("receipt interrupted; pending journal lines remain durable")
					}
					Err(_) => {
						eprintln!("receipt unavailable; pending lines retained");
						network_failed = true;
						break;
					}
				};
				ensure!(
					bytes.len() + chunk.len() <= 1024 * 1024,
					"receipt exceeds 1 MiB; pending lines retained"
				);
				bytes.extend_from_slice(&chunk);
			}
			if network_failed {
				break;
			}
			let receipt: BatchReceipt = serde_json::from_slice(&bytes)
				.context("invalid receipt; pending lines retained")?;
			if let Err(error) = store.acknowledge(&batch, &receipt) {
				if !self.once && error.is::<crate::NoProgressReceipt>() {
					eprintln!("receipt made no progress; pending lines retained");
					network_failed = true;
					break;
				}
				return Err(error);
			}
			eprintln!(
				"delivery durable through sequence {}; pending={}",
				receipt.received_through,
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
