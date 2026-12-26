//! Passkey questions that wait for the browser's answer. They are kept in memory,
//! so an answer after a restart is refused and the user starts again.
use crate::secret::TokenHash;
use std::{
	collections::{HashMap, VecDeque},
	sync::{Mutex, PoisonError},
	time::{Duration, Instant},
};
use uuid::Uuid;
use webauthn_rs::prelude::{
	DiscoverableAuthentication, PasskeyAuthentication, PasskeyRegistration,
};

const LIFETIME: Duration = Duration::from_mins(5);
/// Anyone can start these, so they can only push out each other. Pushing one out
/// before its user has answered takes well over a thousand requests per second.
const ANONYMOUS: usize = 16_384;
const KNOWN: usize = 4096;

pub(crate) enum Ceremony {
	SignIn(DiscoverableAuthentication),
	/// Registers the first passkey of a link.
	Enroll {
		link: TokenHash,
		name: String,
		state: PasskeyRegistration,
	},
	/// Checks the signed-in user again before a sensitive change.
	Verify {
		session: Uuid,
		state: PasskeyAuthentication,
	},
	AddPasskey {
		session: Uuid,
		name: String,
		state: PasskeyRegistration,
	},
}

/// Who started a ceremony, for those that anyone can't.
#[derive(PartialEq, Eq)]
enum Starter {
	Link(TokenHash),
	Session(Uuid),
}

impl Ceremony {
	fn starter(&self) -> Option<Starter> {
		match self {
			Self::SignIn(_) => None,
			Self::Enroll { link, .. } => Some(Starter::Link(*link)),
			Self::Verify { session, .. } | Self::AddPasskey { session, .. } => {
				Some(Starter::Session(*session))
			}
		}
	}
}

#[derive(Default)]
pub(crate) struct Ceremonies(Mutex<Open>);

#[derive(Default)]
struct Open {
	anonymous: Waiting,
	known: Waiting,
}

/// Ceremonies by ID, and the order in which they started. Those already
/// answered keep their place in the order, so that it stays bounded too.
#[derive(Default)]
struct Waiting {
	ceremonies: HashMap<Uuid, (Instant, Ceremony)>,
	order: VecDeque<(Instant, Uuid)>,
}

impl Waiting {
	fn insert(&mut self, id: Uuid, ceremony: Ceremony, now: Instant, limit: usize) {
		while let Some((started, oldest)) = self.order.front()
			&& (self.order.len() >= limit || now.duration_since(*started) >= LIFETIME)
		{
			self.ceremonies.remove(oldest);
			self.order.pop_front();
		}
		self.order.push_back((now, id));
		self.ceremonies.insert(id, (now, ceremony));
	}
}

impl Ceremonies {
	pub(crate) fn start(&self, ceremony: Ceremony) -> Uuid {
		self.start_at(ceremony, Instant::now())
	}

	fn start_at(&self, ceremony: Ceremony, now: Instant) -> Uuid {
		let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let id = Uuid::new_v4();
		if let Some(starter) = ceremony.starter() {
			// One user can't fill the places of the others.
			open.known
				.ceremonies
				.retain(|_, (_, other)| other.starter().as_ref() != Some(&starter));
			open.known.insert(id, ceremony, now, KNOWN);
		} else {
			open.anonymous.insert(id, ceremony, now, ANONYMOUS);
		}
		id
	}

	/// Each ceremony can be answered once, also when the answer turns out to be wrong.
	pub(crate) fn take(&self, id: Uuid) -> Option<Ceremony> {
		self.take_at(id, Instant::now())
	}

	fn take_at(&self, id: Uuid, now: Instant) -> Option<Ceremony> {
		let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		let (started, ceremony) = open
			.known
			.ceremonies
			.remove(&id)
			.or_else(|| open.anonymous.ceremonies.remove(&id))?;
		(now.duration_since(started) < LIFETIME).then_some(ceremony)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::relying_party::RelyingParty;

	fn party() -> RelyingParty {
		RelyingParty::new("localhost", "http://localhost".parse().unwrap()).unwrap()
	}

	fn sign_in() -> Ceremony {
		Ceremony::SignIn(party().start_sign_in().unwrap().1)
	}

	#[test]
	fn an_answer_is_accepted_once_and_not_for_long() {
		let ceremonies = Ceremonies::default();
		let now = Instant::now();
		let id = ceremonies.start_at(sign_in(), now);
		assert!(ceremonies.take_at(id, now).is_some());
		assert!(ceremonies.take_at(id, now).is_none());
		let late = ceremonies.start_at(sign_in(), now);
		assert!(ceremonies.take_at(late, now + LIFETIME).is_none());
	}

	fn add_passkey(session: Uuid) -> Ceremony {
		let (_, state) = party()
			.start_registration(Uuid::new_v4(), "a@example.com", "A", Vec::new())
			.unwrap();
		Ceremony::AddPasskey {
			session,
			name: "Laptop".into(),
			state,
		}
	}

	#[test]
	fn anonymous_starts_cannot_push_out_known_users() {
		let ceremonies = Ceremonies::default();
		let now = Instant::now();
		let known = ceremonies.start_at(add_passkey(Uuid::new_v4()), now);
		let first = ceremonies.start_at(sign_in(), now);
		for _ in 0..ANONYMOUS {
			ceremonies.start_at(sign_in(), now);
		}
		{
			let open = ceremonies.0.lock().unwrap();
			assert_eq!(open.anonymous.ceremonies.len(), ANONYMOUS);
			assert_eq!(open.anonymous.order.len(), ANONYMOUS);
		}
		assert!(ceremonies.take_at(first, now).is_none());
		ceremonies.take_at(known, now).unwrap();

		// Old ones make room, whether or not they were answered.
		ceremonies.start_at(sign_in(), now + LIFETIME);
		assert_eq!(ceremonies.0.lock().unwrap().anonymous.order.len(), 1);
	}

	#[test]
	fn a_session_has_one_open_ceremony() {
		let ceremonies = Ceremonies::default();
		let now = Instant::now();
		let session = Uuid::new_v4();
		let other = ceremonies.start_at(add_passkey(Uuid::new_v4()), now);
		let first = ceremonies.start_at(add_passkey(session), now);
		let second = ceremonies.start_at(add_passkey(session), now);
		assert!(ceremonies.take_at(first, now).is_none());
		ceremonies.take_at(second, now).unwrap();
		ceremonies.take_at(other, now).unwrap();
	}
}
