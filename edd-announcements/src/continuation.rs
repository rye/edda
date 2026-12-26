use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
pub struct BodyMessage {
	pub system: String,
	pub name: String,
	pub followup: String,
}

#[derive(Debug)]
pub struct Continuation<T = Instant> {
	last: Option<(String, String, T)>,
}

impl<T> Default for Continuation<T> {
	fn default() -> Self {
		Self { last: None }
	}
}

/// A clock reading that a [`Continuation`] can compare.
pub trait Moment: Copy {
	fn elapsed_since(self, earlier: Self) -> Duration;
}

impl Moment for Instant {
	fn elapsed_since(self, earlier: Self) -> Duration {
		self.saturating_duration_since(earlier)
	}
}

impl Moment for u64 {
	fn elapsed_since(self, earlier: Self) -> Duration {
		Duration::from_secs(self.saturating_sub(earlier))
	}
}

impl<T: Moment> Continuation<T> {
	#[must_use]
	pub fn text<'a>(&self, full: &'a str, body: Option<&'a BodyMessage>, at: T) -> &'a str {
		if let (Some((system, name, last)), Some(body)) = (&self.last, body)
			&& system == &body.system
			&& name == &body.name
			&& at.elapsed_since(*last) < WINDOW
		{
			&body.followup
		} else {
			full
		}
	}

	pub fn record(&mut self, body: Option<&BodyMessage>, at: T) {
		self.last = body.map(|body| (body.system.clone(), body.name.clone(), at));
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_recent_consecutive_mentions_of_the_same_body_continue() {
		let at = Instant::now();
		let body = BodyMessage {
			system: "42".into(),
			name: "Example A 5 a".into(),
			followup: "Biological signals: 6.".into(),
		};
		let full = "Body A 5 a. Biological signals: 6.";
		let mut state = Continuation::default();
		assert_eq!(state.text(full, Some(&body), at), full);
		state.record(Some(&body), at);
		assert_eq!(
			state.text(full, Some(&body), at + Duration::from_secs(14)),
			body.followup
		);
		assert_eq!(state.text(full, Some(&body), at + WINDOW), full);
		let other_system = BodyMessage {
			system: "43".into(),
			..body.clone()
		};
		assert_eq!(state.text(full, Some(&other_system), at), full);
		let other_body = BodyMessage {
			name: "Example B 1".into(),
			..body.clone()
		};
		state.record(Some(&other_body), at);
		assert_eq!(state.text(full, Some(&body), at), full);
		state.record(Some(&body), at);
		state.record(None, at);
		assert_eq!(state.text(full, Some(&body), at), full);
	}
}
