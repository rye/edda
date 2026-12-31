//! Event subscriptions that deliver live journal events to signed webhooks.
//!
//! One process owns a state directory. Every other MCP client can still use the
//! bounded wait and recent-event tools.
mod companion;
mod server;
mod store;
#[cfg(test)]
mod tests;
mod webhook;

pub(crate) use companion::{NoteArgs, ObjectiveArgs};
pub(crate) use server::EventServer;

use crate::{Bridge, event_wait::UpstreamStatus, sse};
use anyhow::{Context, Result, ensure};
use edd_events::StreamMessage;
use rmcp::{ErrorData, model::ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	fmt::Write as _,
	fs::{File, OpenOptions, TryLockError},
	path::{Path, PathBuf},
	sync::{Arc, Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant, SystemTime},
};

/// Wire identifier. It is part of every persisted subscription ID.
const NAME: &str = "edda.journal_event";
const MAX_TTL_SECONDS: f64 = 3600.0;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Filter {
	// The serialized field order is part of the subscription ID.
	#[serde(default = "one_event")]
	max_events: Option<u64>,
	types: Vec<String>,
}

#[expect(
	clippy::unnecessary_wraps,
	reason = "serde needs the default to have the type of the field"
)]
fn one_event() -> Option<u64> {
	Some(1)
}

#[derive(Deserialize)]
struct Delivery {
	mode: String,
	url: String,
	secret: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
	name: String,
	arguments: Filter,
	delivery: Delivery,
	#[serde(default)]
	cursor: Value,
	ttl_ms: Option<u64>,
}

fn invalid(message: &'static str) -> ErrorData {
	ErrorData::invalid_params(message, None)
}

fn refused(message: &'static str) -> ErrorData {
	ErrorData::new(ErrorCode(-32000), message, None)
}

fn unverified(message: &'static str, reason: &str) -> ErrorData {
	ErrorData::new(ErrorCode(-32015), message, Some(json!({"reason": reason})))
}

fn unix_now() -> f64 {
	SystemTime::UNIX_EPOCH
		.elapsed()
		.unwrap_or_default()
		.as_secs_f64()
}

fn iso(unix: f64) -> String {
	#[expect(
		clippy::cast_possible_truncation,
		reason = "microseconds of any real date fit, and a cast of others saturates"
	)]
	chrono::DateTime::from_timestamp_micros((unix * 1e6).round() as i64)
		.unwrap_or_default()
		.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
}

/// One authorized commander per process, so callers never name a principal.
fn subscription_id(url: &str, filter: &Filter) -> Result<String> {
	let identity = serde_json::to_vec(&("local-commander", url, NAME, filter))?;
	let mut id = String::from("sub_");
	for byte in &Sha256::digest(identity)[..20] {
		write!(id, "{byte:02x}")?;
	}
	Ok(id)
}

fn request(params: Value) -> Result<(Request, String)> {
	// Never echo the parser's message, which can quote a secret.
	let mut request: Request = serde_json::from_value(params)
		.map_err(|_withheld| invalid("Invalid subscription request"))?;
	ensure!(request.name == NAME, invalid("Unknown event name"));
	ensure!(
		request.delivery.mode == "webhook",
		invalid("Only webhook delivery is supported")
	);
	request.arguments = store::filter(request.arguments)?;
	webhook::callback(&request.delivery.url)?;
	let id = subscription_id(&request.delivery.url, &request.arguments)?;
	Ok((request, id))
}

pub(crate) struct Push {
	store: Mutex<store::Store>,
	/// Held across a delivery, so stopping or refreshing waits for one in
	/// flight while journal ingestion and status stay available.
	delivery: tokio::sync::Mutex<()>,
	send: webhook::Sender,
	status_file: Option<PathBuf>,
	/// Released when the process ends.
	_owner: File,
}

fn own(directory: &Path, patience: Duration) -> Result<File> {
	let file = OpenOptions::new()
		.create(true)
		.truncate(false)
		.write(true)
		.open(directory.join("listener.lock"))?;
	let deadline = Instant::now() + patience;
	loop {
		match file.try_lock() {
			Ok(()) => return Ok(file),
			// A replaced process may still be exiting.
			Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
				std::thread::sleep(Duration::from_millis(100));
			}
			Err(TryLockError::WouldBlock) => {
				anyhow::bail!("another process already delivers events from this state directory")
			}
			Err(TryLockError::Error(error)) => return Err(error.into()),
		}
	}
}

impl Push {
	pub(crate) fn open(directory: &Path, status_file: Option<PathBuf>) -> Result<Self> {
		Self::with_sender(
			directory,
			status_file,
			webhook::sender()?,
			Duration::from_secs(5),
		)
	}

	fn with_sender(
		directory: &Path,
		status_file: Option<PathBuf>,
		send: webhook::Sender,
		patience: Duration,
	) -> Result<Self> {
		std::fs::create_dir_all(directory).context("cannot create the event state directory")?;
		private(directory, 0o700)?;
		let owner = own(directory, patience)?;
		let file = directory.join("subscriptions.sqlite3");
		let store = store::Store::open(&file)?;
		private(&file, 0o600)?;
		Ok(Self {
			store: Mutex::new(store),
			delivery: tokio::sync::Mutex::default(),
			send,
			status_file,
			_owner: owner,
		})
	}

	fn store(&self) -> MutexGuard<'_, store::Store> {
		// SQLite transactions roll back on unwind, so the state stays usable.
		self.store.lock().unwrap_or_else(PoisonError::into_inner)
	}

	async fn subscribe(&self, params: Value) -> Result<Value> {
		let (request, id) = request(params)?;
		ensure!(
			request.cursor.is_null(),
			invalid("Historical replay is unavailable")
		);
		ensure!(
			request.ttl_ms != Some(0),
			invalid("ttlMs must be positive or null")
		);
		let secret = request
			.delivery
			.secret
			.ok_or_else(|| invalid("Expected a whsec_ signing secret"))?;
		webhook::signing_key(&secret)?;
		// A subscription always ends; the client refreshes it.
		let ttl = request.ttl_ms.map_or(MAX_TTL_SECONDS, |ttl| {
			Duration::from_millis(ttl)
				.as_secs_f64()
				.min(MAX_TTL_SECONDS)
		});
		let now = unix_now();
		let expires = now + ttl;
		let previous = self.store().admit(&id, now)?;
		let target = webhook::Target {
			id,
			url: request.delivery.url,
			old_secret: previous.filter(|old| *old != secret),
			secret,
		};
		self.verify(&target).await?;
		let _delivery = self.delivery.lock().await;
		self.store()
			.activate(&target, &request.arguments, expires, unix_now())?;
		Ok(json!({
			"id": target.id,
			"refreshBefore": iso(expires),
			"cursor": null,
			"truncated": false,
		}))
	}

	/// Only a receiver that echoes the challenge gets events.
	async fn verify(&self, target: &webhook::Target) -> Result<()> {
		let random = || uuid::Uuid::new_v4().simple().to_string();
		let challenge = random() + &random();
		let body = json!({"type": "verification", "challenge": challenge}).to_string();
		let reply = (self.send)(webhook::Message {
			target: target.clone(),
			event_id: format!("msg_verification_{}", random()),
			body: body.into_bytes(),
		})
		.await
		.map_err(|error| {
			if error
				.chain()
				.any(|cause| cause.downcast_ref::<webhook::UnsafeAddress>().is_some())
			{
				unverified("Callback address is not public", "unsafe_address")
			} else {
				unverified("Callback verification failed", "challenge_failed")
			}
		})?;
		let echoed = serde_json::from_slice::<Value>(&reply.body)
			.is_ok_and(|reply| reply["challenge"] == *challenge);
		ensure!(
			(200..300).contains(&reply.status) && echoed,
			unverified("Callback verification failed", "challenge_failed")
		);
		Ok(())
	}

	async fn unsubscribe(&self, params: Value) -> Result<Value> {
		let (_, id) = request(params)?;
		let _delivery = self.delivery.lock().await;
		self.store().unsubscribe(&id)?;
		Ok(json!({}))
	}

	pub(crate) fn status(&self) -> Result<Value> {
		self.store().status(unix_now())
	}

	pub(crate) fn context(&self) -> Result<Value> {
		self.store().context()
	}

	pub(crate) fn set_objective(&self, args: &ObjectiveArgs) -> Result<Value> {
		self.store().edit_context(|context, latest| {
			companion::set_objective(context, args, latest, unix_now())
		})
	}

	pub(crate) fn clear_objective(&self) -> Result<Value> {
		self.store().edit_context(|context, _| {
			companion::clear_objective(context);
			Ok(())
		})
	}

	pub(crate) fn remember(&self, args: &NoteArgs) -> Result<Value> {
		self.store()
			.edit_context(|context, _| companion::remember(context, args, unix_now()))
	}

	/// Send the oldest due delivery. Returns false when there is none.
	async fn deliver_one(&self) -> Result<bool> {
		let _delivery = self.delivery.lock().await;
		let Some(due) = self.store().due(unix_now())? else {
			return Ok(false);
		};
		let status = (self.send)(webhook::Message {
			target: due.target.clone(),
			event_id: due.event_id.clone(),
			body: due.body.clone(),
		})
		.await
		.map_or(0, |reply| reply.status);
		let state = self.store().delivered(&due, status, unix_now())?;
		let answer = if status == 0 {
			"no answer".to_owned()
		} else {
			format!("HTTP {status}")
		};
		let attempt = due.attempts + 1;
		match state {
			"accepted" => {
				eprintln!("A subscriber received an event ({answer}, attempt {attempt})");
			}
			"retry" => eprintln!(
				"warning: a subscriber did not take an event ({answer}, attempt {attempt}). It is sent again later"
			),
			_ => eprintln!(
				"error: a subscriber did not take an event ({answer}, attempt {attempt}). It is not sent again"
			),
		}
		Ok(true)
	}

	/// Tell a supervising role one bounded word, never event data.
	fn report(&self, state: &str) {
		if let Some(file) = &self.status_file {
			let temporary = file.with_extension("tmp");
			if let Err(error) =
				std::fs::write(&temporary, state).and_then(|()| std::fs::rename(&temporary, file))
			{
				eprintln!("warning: cannot write the file for --event-status-file: {error}");
			}
		}
	}
}

fn private(path: &Path, mode: u32) -> Result<()> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
	}
	#[cfg(not(unix))]
	let _ = (path, mode);
	Ok(())
}

/// Follow the journal stream and deliver events until the future is dropped.
pub(crate) async fn run(bridge: Bridge, push: Arc<Push>) {
	tokio::join!(follow(&bridge, &push), deliver(&push));
}

async fn deliver(push: &Push) -> ! {
	loop {
		match push.deliver_one().await {
			Ok(true) => {}
			Ok(false) => tokio::time::sleep(Duration::from_millis(250)).await,
			Err(error) => {
				eprintln!(
					"warning: cannot deliver events, because of a problem with the folder for --event-state-dir: {error:#}. Trying again in 2 s"
				);
				tokio::time::sleep(Duration::from_secs(2)).await;
			}
		}
	}
}

async fn follow(bridge: &Bridge, push: &Push) -> ! {
	loop {
		let error = read_stream(bridge, push).await.err();
		push.store().disconnected(error.is_some());
		let unauthorized = error
			.as_ref()
			.and_then(|error| error.downcast_ref::<UpstreamStatus>())
			.is_some_and(|status| matches!(status.0, 401 | 403));
		push.report(if unauthorized {
			"unauthorized"
		} else {
			"disconnected"
		});
		if let Some(error) = error {
			eprintln!(
				"warning: no connection to the API for journal events: {error}. Connecting again in 2 s. Events that happen until then are not delivered"
			);
		}
		tokio::time::sleep(Duration::from_secs(2)).await;
	}
}

async fn read_stream(bridge: &Bridge, push: &Push) -> Result<()> {
	let connect = tokio::time::Instant::now() + Duration::from_secs(10);
	let url = bridge.base.join("/v1/commander/events")?;
	// One response, one commander: a restarted API may have another.
	let bridge = bridge.anew();
	let mut response = bridge.connect_events(url, connect).await?;
	if let Some(commander) = bridge.commander.answered() {
		push.store().follow(commander)?;
	}
	let mut decoder = sse::Decoder::default();
	let mut last_event = None::<Instant>;
	// The stream sends keepalives, so silence means a dead connection.
	while let Some(chunk) = tokio::time::timeout(Duration::from_secs(90), response.chunk())
		.await
		.context("event stream went silent")??
	{
		for data in decoder.feed(&chunk)? {
			let message: StreamMessage = serde_json::from_str(&data)
				.map_err(|_withheld| anyhow::anyhow!("invalid stream message"))?;
			let state = match message {
				StreamMessage::Ready { .. } => Some("waiting"),
				StreamMessage::Event { .. } => Some("receiving"),
				_ => None,
			};
			push.store().message(message, unix_now())?;
			if let Some(state) = state {
				last_event = (state == "receiving").then(Instant::now);
				push.report(state);
			}
		}
		if last_event.is_some_and(|at| at.elapsed() > Duration::from_secs(60)) {
			last_event = None;
			push.report("waiting");
		}
	}
	Ok(())
}
