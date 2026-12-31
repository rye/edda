//! Searches that ran out of time and can go on from their last whole shell.
//!
//! The server keeps what such a search had, in memory only, and the client gets a
//! token that works once. No transaction or connection is open in between. The
//! search goes on only for the same caller and commander, and only while nothing
//! at all has been written to the database server since it began.
use super::{Error, error, typed::failure};
use crate::{database::Session, failure::warn};
use axum::{
	body::Bytes,
	http::{HeaderMap, StatusCode, header},
};
use edd_accounts::Guard;
use edd_domain::CommanderId;
use edd_galaxy_search::{
	Checkpoint, DataVersion, Execution, Near, SearchKind, data_version, obstacle,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	collections::HashMap,
	fmt::Write,
	sync::{Arc, Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant},
};

/// The name in the path of a request to go on, in place of the kind of search.
pub(super) const CONTINUE: &str = "continue";
/// How long after its first request a search can go on. Going on does not extend it.
const LIFETIME: Duration = Duration::from_secs(600);
/// Requests that one search may take, the first and those that failed included. Each
/// has the time budget of an ordinary search.
const MOST_STEPS: u32 = 15;
/// Searches kept for one caller. A new one takes the place of the oldest.
const MOST_PER_CALLER: usize = 4;
/// Searches kept for everybody.
const MOST: usize = 64;
/// Bytes of rows, for one search and for all.
const MOST_BYTES: usize = 2 * 1024 * 1024;
const MOST_BYTES_OF_ALL: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Continue {
	pub(super) token: String,
}

/// Who sends a request: the credential, and with accounts the session. Without
/// accounts everybody who has the credential is the same caller.
#[derive(Clone)]
pub(super) struct Caller {
	credential: [u8; 32],
	session: Option<Guard>,
}

impl Caller {
	/// The routes have checked the credential and the session already.
	pub(super) fn new(headers: &HeaderMap, session: Option<Guard>) -> Self {
		let credential = headers.get(header::AUTHORIZATION);
		Self {
			credential: Sha256::digest(credential.map_or(&[][..], |value| value.as_bytes())).into(),
			session,
		}
	}

	fn is_same(&self, other: &Self) -> bool {
		let same_session = match (&self.session, &other.session) {
			(Some(one), Some(other)) => one.is_same(other),
			(None, None) => true,
			_ => false,
		};
		same_session && self.credential == other.credential
	}

	fn is_signed_in(&self) -> bool {
		self.session.as_ref().is_none_or(Guard::is_valid)
	}
}

/// A search that can go on. It never changes.
struct Search {
	caller: Caller,
	commander: Option<CommanderId>,
	kind: SearchKind,
	/// The first request as it came.
	body: Bytes,
	/// How its center was found.
	context: Value,
	checkpoint: Checkpoint,
	version: DataVersion,
	until: Instant,
	bytes: usize,
}

struct Saved {
	search: Arc<Search>,
	steps: u32,
	is_running: bool,
}

/// The hash of a token. The token itself is not kept.
type Key = [u8; 32];

#[derive(Clone, Default)]
pub(super) struct Continuations(Arc<Mutex<HashMap<Key, Saved>>>);

/// Why a search does not go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
	/// The token was used, has expired, is of another caller, or never was one. The
	/// answer doesn't say which.
	Gone,
	/// Another request goes on with it right now.
	Running,
	OtherCommander,
	/// The data have changed.
	Stale,
	/// It had all the requests that one search may take.
	WorkLimit,
}

impl From<Refusal> for Error {
	fn from(refusal: Refusal) -> Self {
		let (status, code) = match refusal {
			Refusal::Gone => (StatusCode::GONE, "search_continuation_gone"),
			Refusal::Running => (StatusCode::CONFLICT, "search_continuation_running"),
			Refusal::OtherCommander => {
				(StatusCode::CONFLICT, "search_continuation_other_commander")
			}
			Refusal::Stale => (StatusCode::CONFLICT, "search_continuation_stale"),
			Refusal::WorkLimit => (StatusCode::CONFLICT, "search_continuation_work_limit"),
		};
		error(status, code)
	}
}

impl Continuations {
	fn lock(&self) -> MutexGuard<'_, HashMap<Key, Saved>> {
		self.0.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Takes the search with this token to go on with it. Nobody else can until the
	/// lease is dropped.
	pub(super) fn take(
		&self,
		token: &str,
		caller: &Caller,
		commander: Option<&CommanderId>,
	) -> Result<Lease, Refusal> {
		let key = Sha256::digest(token).into();
		let mut all = self.lock();
		prune(&mut all);
		let saved = all
			.get_mut(&key)
			.filter(|saved| saved.search.caller.is_same(caller))
			.ok_or(Refusal::Gone)?;
		if saved.search.commander.as_ref() != commander {
			return Err(Refusal::OtherCommander);
		}
		if saved.is_running {
			return Err(Refusal::Running);
		}
		if saved.steps >= MOST_STEPS {
			all.remove(&key);
			return Err(Refusal::WorkLimit);
		}
		saved.is_running = true;
		// Counted now, so that a request that fails or is given up counts too.
		saved.steps += 1;
		Ok(Lease {
			store: self.clone(),
			key,
			search: Arc::clone(&saved.search),
			steps: saved.steps,
		})
	}

	/// Keeps a search and answers its new token, or why it can't be kept.
	fn save(&self, search: Search, steps: u32) -> Result<String, &'static str> {
		if search.bytes > MOST_BYTES {
			return Err("too_large");
		}
		let mut secret = [0_u8; 32];
		if let Err(cause) = getrandom::fill(&mut secret) {
			warn(
				"cannot get random numbers, so a search can't be continued",
				cause,
			);
			return Err("busy");
		}
		let token = secret.iter().fold(String::new(), |mut text, byte| {
			let _infallible = write!(text, "{byte:02x}");
			text
		});
		let mut all = self.lock();
		prune(&mut all);
		let own = |saved: &&Saved| saved.search.caller.is_same(&search.caller);
		if all.values().filter(own).count() >= MOST_PER_CALLER {
			let oldest = all
				.iter()
				.filter(|(_, saved)| own(saved) && !saved.is_running)
				.min_by_key(|(_, saved)| saved.search.until)
				.map(|(key, _)| *key);
			all.remove(&oldest.ok_or("busy")?);
		}
		let bytes: usize = all.values().map(|saved| saved.search.bytes).sum();
		if all.len() >= MOST || bytes + search.bytes > MOST_BYTES_OF_ALL {
			return Err("busy");
		}
		self.forget_at(search.until);
		all.insert(
			Sha256::digest(&token).into(),
			Saved {
				search: Arc::new(search),
				steps,
				is_running: false,
			},
		);
		Ok(token)
	}

	/// Expired searches go away also when nobody sends another request.
	fn forget_at(&self, until: Instant) {
		let store = Arc::downgrade(&self.0);
		tokio::spawn(async move {
			tokio::time::sleep_until(until.into()).await;
			if let Some(store) = store.upgrade() {
				prune(&mut Self(store).lock());
			}
		});
	}
}

fn prune(all: &mut HashMap<Key, Saved>) {
	let now = Instant::now();
	all.retain(|_, saved| now < saved.search.until && saved.search.caller.is_signed_in());
}

/// The right to go on with a search. If it is dropped, because the request failed or
/// the client went away, the same token works again.
pub(super) struct Lease {
	store: Continuations,
	key: Key,
	search: Arc<Search>,
	steps: u32,
}

impl Lease {
	pub(super) fn kind(&self) -> SearchKind {
		self.search.kind
	}

	pub(super) fn body(&self) -> Bytes {
		self.search.body.clone()
	}

	/// Ends the token.
	fn end(&self) {
		self.store.lock().remove(&self.key);
	}
}

impl Drop for Lease {
	fn drop(&mut self) {
		if let Some(saved) = self.store.lock().get_mut(&self.key) {
			saved.is_running = false;
		}
	}
}

/// One request of a search that can go on.
pub(super) struct Step {
	store: Continuations,
	caller: Caller,
	commander: Option<CommanderId>,
	kind: SearchKind,
	body: Bytes,
	started: Instant,
	/// What it goes on with, after the first request.
	lease: Option<Lease>,
	/// The data before the search read any.
	version: Option<DataVersion>,
	left: Option<Checkpoint>,
}

impl Step {
	pub(super) fn first(
		store: &Continuations,
		caller: Caller,
		commander: Option<CommanderId>,
		kind: SearchKind,
		body: Bytes,
	) -> Self {
		Self {
			store: store.clone(),
			caller,
			commander,
			kind,
			body,
			started: Instant::now(),
			lease: None,
			version: None,
			left: None,
		}
	}

	pub(super) fn next(lease: Lease, caller: Caller) -> Self {
		let commander = lease.search.commander.clone();
		let (kind, body) = (lease.kind(), lease.body());
		let mut step = Self::first(&lease.store, caller, commander, kind, body);
		step.lease = Some(lease);
		step
	}

	/// Notes the version of the data. Nothing may have been read before.
	pub(super) async fn begin(&mut self, db: &mut Session) -> Result<(), Error> {
		let version = data_version(db).await;
		if let Some(lease) = &self.lease {
			let version = version.map_err(failure)?;
			if version != lease.search.version {
				lease.end();
				return Err(Refusal::Stale.into());
			}
			self.version = Some(version);
		} else {
			// The search itself needs no version.
			self.version = version.ok();
		}
		Ok(())
	}

	/// Where a search that goes on looks, and how the first request found the center.
	pub(super) fn place(&self) -> Option<(Near, Value)> {
		let search = &self.lease.as_ref()?.search;
		Some((search.checkpoint.near(), search.context.clone()))
	}

	/// Record the completed execution before checking version and offering a token.
	pub(super) fn record(&mut self, execution: &mut Execution) {
		self.left = execution.take_checkpoint();
	}

	/// What the answer says about going on, or nothing if it is complete. An answer
	/// whose parts can be from different data is refused.
	pub(super) async fn end<T: Serialize + Default>(
		mut self,
		db: &mut Session,
		filter: &T,
		context: &Value,
		answer: &Value,
	) -> Result<Option<Value>, Error> {
		// Some answers have several lists, each with its own coverage.
		let is_partial = |part: &Value| part["search_complete"] == false;
		let mut parts = answer
			.as_object()
			.into_iter()
			.flat_map(|answer| answer.values());
		let is_complete = !is_partial(answer) && !parts.any(is_partial);
		if self.lease.is_none() {
			if is_complete {
				return Ok(None);
			}
			match obstacle(self.kind, filter) {
				Ok(None) => {}
				Ok(Some(obstacle)) => return Ok(Some(json!({"unavailable": obstacle}))),
				Err(_unwritable) => return Ok(unavailable("unsupported_search")),
			}
		}
		let now = data_version(db).await;
		let is_steady = match (&self.lease, now, &self.version) {
			(Some(_), Err(error), _) => return Err(failure(error)),
			(Some(lease), Ok(now), version) => {
				if Some(&now) != version.as_ref() {
					lease.end();
					return Err(Refusal::Stale.into());
				}
				true
			}
			(None, Ok(now), Some(version)) => now == *version,
			(None, ..) => return Ok(unavailable("not_verified")),
		};
		if let Some(lease) = &self.lease {
			lease.end();
		}
		if is_complete {
			return Ok(None);
		}
		if !is_steady {
			return Ok(unavailable("data_changed"));
		}
		Ok(self.offer(context))
	}

	/// Keeps the search, if another request can get farther than this one did.
	fn offer(&mut self, context: &Value) -> Option<Value> {
		let (steps, until, begun) = match &self.lease {
			Some(lease) => (
				lease.steps,
				lease.search.until,
				lease.search.checkpoint.searched_radius_ly(),
			),
			None => (1, self.started + LIFETIME, 0.0),
		};
		let left = self.left.take();
		let Some(checkpoint) = left.filter(|left| left.searched_radius_ly() > begun) else {
			return unavailable("no_progress");
		};
		if steps >= MOST_STEPS {
			return unavailable("work_limit");
		}
		if Instant::now() >= until {
			return unavailable("expired");
		}
		let search = Search {
			caller: self.caller.clone(),
			commander: self.commander.clone(),
			kind: self.kind,
			body: self.body.clone(),
			context: context.clone(),
			bytes: checkpoint.bytes(),
			checkpoint,
			version: self.version.take()?,
			until,
		};
		match self.store.save(search, steps) {
			Ok(token) => Some(json!({
				"token": token,
				"expires_in_seconds": until.saturating_duration_since(Instant::now()).as_secs(),
				"requests_left": MOST_STEPS - steps,
			})),
			Err(reason) => unavailable(reason),
		}
	}
}

#[expect(clippy::unnecessary_wraps, reason = "every caller answers an option")]
fn unavailable(reason: &str) -> Option<Value> {
	Some(json!({"unavailable": reason}))
}

/// Create the explicit execution for a foreground request. A normal request
/// cannot save continuation state; a leased step starts from its saved walk.
pub(super) fn execution(step: Option<&Step>) -> Execution {
	step.map_or_else(Execution::ordinary, |step| {
		Execution::from_checkpoint(
			step.lease
				.as_ref()
				.map(|lease| lease.search.checkpoint.clone()),
		)
	})
}

#[cfg(test)]
mod tests;
