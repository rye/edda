//! Collectors that wait for a person to approve them: the state of the OAuth 2.0
//! device authorization flow (RFC 8628).
//!
//! It is kept in memory, so after a restart a collector has to start again.
use crate::{
	database::NewCollector,
	failure::Failure,
	secret::{Token, TokenHash},
};
use std::{
	collections::HashMap,
	sync::{Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant},
};
use uuid::Uuid;

/// How long a code works.
pub(crate) const LIFETIME: Duration = Duration::from_mins(10);
/// How often a collector may ask at first.
pub(crate) const INTERVAL: Duration = Duration::from_secs(5);
/// Anyone can start these, and each lasts for its lifetime, which limits the rate too.
const MAX_WAITING: usize = 64;
/// Wrong codes that one account may enter in a [`LIFETIME`].
const MAX_GUESSES: u32 = 10;
/// Letters that spell no words and look different. RFC 8628 suggests them.
const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
const CODE_LETTERS: usize = 8;

/// The code that a person types. It has a hyphen only for reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UserCode(String);

impl UserCode {
	fn new() -> anyhow::Result<Self> {
		let mut code = String::new();
		while code.len() < CODE_LETTERS {
			let mut bytes = [0u8; 16];
			getrandom::fill(&mut bytes)
				.map_err(|error| anyhow::anyhow!("cannot create a code: {error}"))?;
			// The largest multiple of 20, so that every letter is as likely.
			let usable = bytes.iter().filter(|byte| **byte < 240);
			code.extend(
				usable
					.map(|byte| char::from(LETTERS[usize::from(*byte) % LETTERS.len()]))
					.take(CODE_LETTERS - code.len()),
			);
		}
		Ok(Self(code))
	}

	/// What a person typed, whatever the case and the separators.
	pub(crate) fn read(text: &str) -> Option<Self> {
		let code: String = text
			.chars()
			.take(64)
			.filter(char::is_ascii_alphanumeric)
			.map(|ch| ch.to_ascii_uppercase())
			.collect();
		(code.len() == CODE_LETTERS).then_some(Self(code))
	}

	/// As the collector shows it.
	pub(crate) fn shown(&self) -> String {
		let (start, end) = self.0.split_at(CODE_LETTERS / 2);
		format!("{start}-{end}")
	}
}

/// Why a collector gets no credential, or not yet. RFC 8628, section 3.5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
	Pending,
	SlowDown,
	Denied,
	Expired,
	/// The code is unknown, or was used.
	Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
	Waiting,
	Approved(Uuid),
	Denied,
}

struct Request {
	device: TokenHash,
	code: UserCode,
	collector: NewCollector,
	started: Instant,
	interval: Duration,
	asked: Option<Instant>,
	answer: Answer,
}

impl Request {
	fn is_expired(&self, now: Instant) -> bool {
		now.duration_since(self.started) >= LIFETIME
	}
}

/// What the collector needs to go on.
pub(crate) struct Started {
	/// Only the collector knows it.
	pub(crate) device: Token,
	pub(crate) code: UserCode,
}

/// An approved collector, for which a credential has to be stored.
pub(crate) struct Approved {
	request: Request,
	pub(crate) by: Uuid,
}

impl Approved {
	pub(crate) fn collector(&self) -> &NewCollector {
		&self.request.collector
	}
}

#[derive(Default)]
struct Open {
	requests: Vec<Request>,
	/// Wrong codes by account, since the first of them.
	guesses: HashMap<Uuid, (Instant, u32)>,
}

impl Open {
	/// Expired requests stay a while longer, to tell the collector so.
	fn clean(&mut self, now: Instant) {
		self.requests
			.retain(|request| now.duration_since(request.started) < 2 * LIFETIME);
		self.guesses
			.retain(|_, (since, _)| now.duration_since(*since) < LIFETIME);
	}

	fn find(&mut self, account: Uuid, code: &str, now: Instant) -> Result<&mut Request, Failure> {
		self.clean(now);
		if self
			.guesses
			.get(&account)
			.is_some_and(|(_, count)| *count >= MAX_GUESSES)
		{
			return Err(Failure::TooSoon);
		}
		let code = UserCode::read(code);
		let found = self.requests.iter().position(|request| {
			Some(&request.code) == code.as_ref()
				&& request.answer == Answer::Waiting
				&& !request.is_expired(now)
		});
		let Some(index) = found else {
			self.guesses.entry(account).or_insert((now, 0)).1 += 1;
			return Err(Failure::CodeInvalid);
		};
		Ok(&mut self.requests[index])
	}
}

/// The collectors that wait.
#[derive(Default)]
pub(crate) struct Devices(Mutex<Open>);

impl Devices {
	fn open(&self) -> MutexGuard<'_, Open> {
		self.0.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// `None` if too many wait already.
	pub(crate) fn start(&self, collector: NewCollector) -> anyhow::Result<Option<Started>> {
		self.start_at(collector, Instant::now())
	}

	fn start_at(&self, collector: NewCollector, now: Instant) -> anyhow::Result<Option<Started>> {
		let device = Token::new()?;
		let mut open = self.open();
		open.clean(now);
		let waiting = |request: &&Request| !request.is_expired(now);
		if open.requests.iter().filter(waiting).count() >= MAX_WAITING {
			return Ok(None);
		}
		let code = loop {
			let code = UserCode::new()?;
			if open.requests.iter().all(|request| request.code != code) {
				break code;
			}
		};
		open.requests.push(Request {
			device: device.hash(),
			code: code.clone(),
			collector,
			started: now,
			interval: INTERVAL,
			asked: None,
			answer: Answer::Waiting,
		});
		Ok(Some(Started { device, code }))
	}

	/// The collector that shows this code.
	pub(crate) fn look(&self, account: Uuid, code: &str) -> Result<NewCollector, Failure> {
		let mut open = self.open();
		let request = open.find(account, code, Instant::now())?;
		Ok(request.collector.clone())
	}

	/// Answers for the collector that shows this code.
	pub(crate) fn answer(&self, account: Uuid, code: &str, approve: bool) -> Result<(), Failure> {
		self.answer_at(account, code, approve, Instant::now())
	}

	fn answer_at(
		&self,
		account: Uuid,
		code: &str,
		approve: bool,
		now: Instant,
	) -> Result<(), Failure> {
		self.open().find(account, code, now)?.answer = if approve {
			Answer::Approved(account)
		} else {
			Answer::Denied
		};
		Ok(())
	}

	/// What a collector is told when it asks. An approval is handed out once.
	pub(crate) fn poll(&self, device: TokenHash) -> Result<Approved, Refusal> {
		self.poll_at(device, Instant::now())
	}

	fn poll_at(&self, device: TokenHash, now: Instant) -> Result<Approved, Refusal> {
		let mut open = self.open();
		open.clean(now);
		let index = open
			.requests
			.iter()
			.position(|request| request.device == device)
			.ok_or(Refusal::Unknown)?;
		let request = &mut open.requests[index];
		if request.is_expired(now) {
			return Err(Refusal::Expired);
		}
		let too_soon = request
			.asked
			.replace(now)
			.is_some_and(|asked| now.duration_since(asked) < request.interval);
		if too_soon {
			request.interval += INTERVAL;
			return Err(Refusal::SlowDown);
		}
		match request.answer {
			Answer::Waiting => Err(Refusal::Pending),
			Answer::Denied => {
				open.requests.swap_remove(index);
				Err(Refusal::Denied)
			}
			Answer::Approved(by) => Ok(Approved {
				request: open.requests.swap_remove(index),
				by,
			}),
		}
	}

	/// Lets the collector ask again, because its credential could not be stored.
	pub(crate) fn put_back(&self, approved: Approved) {
		self.open().requests.push(approved.request);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn collector() -> NewCollector {
		NewCollector {
			installation: Uuid::new_v4(),
			name: "game-pc".into(),
		}
	}

	#[test]
	fn a_code_can_be_typed_in_any_way() {
		let code = UserCode::new().unwrap();
		let shown = code.shown();
		assert_eq!(shown.len(), 9);
		assert!(shown.replace('-', "").bytes().all(|b| LETTERS.contains(&b)));
		for typed in [
			shown.clone(),
			shown.to_lowercase(),
			shown.replace('-', " "),
			format!(" {} ", shown.replace('-', "")),
		] {
			assert_eq!(UserCode::read(&typed), Some(code.clone()));
		}
		assert_eq!(UserCode::read("BCDF-GHJ"), None);
	}

	#[test]
	fn an_approval_works_once_and_a_denial_ends_the_request() {
		let devices = Devices::default();
		let (now, person) = (Instant::now(), Uuid::new_v4());
		let started = devices.start_at(collector(), now).unwrap().unwrap();
		let device = started.device.hash();
		let poll = |at| devices.poll_at(device, at).map(|approved| approved.by);
		assert_eq!(poll(now), Err(Refusal::Pending));
		let code = started.code.shown();
		devices.answer_at(person, &code, true, now).unwrap();
		// It has been answered.
		assert_eq!(
			devices.answer_at(person, &code, false, now),
			Err(Failure::CodeInvalid)
		);
		let later = now + INTERVAL;
		assert_eq!(poll(later), Ok(person));
		assert_eq!(poll(later + INTERVAL), Err(Refusal::Unknown));

		let denied = devices.start_at(collector(), now).unwrap().unwrap();
		devices
			.answer_at(person, &denied.code.shown(), false, now)
			.unwrap();
		let refused = devices.poll_at(denied.device.hash(), now).err();
		assert_eq!(refused, Some(Refusal::Denied));
	}

	#[test]
	fn a_collector_that_asks_too_often_has_to_wait_longer() {
		let devices = Devices::default();
		let now = Instant::now();
		let device = devices.start_at(collector(), now).unwrap().unwrap();
		let ask = |after| {
			devices
				.poll_at(device.device.hash(), now + Duration::from_secs(after))
				.err()
		};
		assert_eq!(ask(0), Some(Refusal::Pending));
		assert_eq!(ask(1), Some(Refusal::SlowDown));
		assert_eq!(ask(7), Some(Refusal::SlowDown));
		assert_eq!(ask(22), Some(Refusal::Pending));
	}

	#[test]
	fn codes_expire_and_only_so_many_wait() {
		let devices = Devices::default();
		let (now, person) = (Instant::now(), Uuid::new_v4());
		let first = devices.start_at(collector(), now).unwrap().unwrap();
		for _ in 1..MAX_WAITING {
			devices.start_at(collector(), now).unwrap().unwrap();
		}
		assert!(devices.start_at(collector(), now).unwrap().is_none());
		let late = now + LIFETIME;
		assert_eq!(
			devices.answer_at(person, &first.code.shown(), true, late),
			Err(Failure::CodeInvalid)
		);
		let refused = devices.poll_at(first.device.hash(), late).err();
		assert_eq!(refused, Some(Refusal::Expired));
		assert!(devices.start_at(collector(), late).unwrap().is_some());
	}

	#[test]
	fn nobody_can_try_many_codes() {
		let devices = Devices::default();
		let (now, person) = (Instant::now(), Uuid::new_v4());
		let started = devices.start_at(collector(), now).unwrap().unwrap();
		let code = started.code.shown();
		let answer = |who, code: &str, at| devices.answer_at(who, code, true, at);
		for _ in 0..MAX_GUESSES {
			assert_eq!(answer(person, "BBBB-BBBB", now), Err(Failure::CodeInvalid));
		}
		assert_eq!(answer(person, &code, now), Err(Failure::TooSoon));
		// Someone else still can.
		answer(Uuid::new_v4(), &code, now).unwrap();
		assert_eq!(
			answer(person, &code, now + LIFETIME),
			Err(Failure::CodeInvalid)
		);
	}
}
