use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
pub struct BodyMessage {
	pub system: String,
	pub name: String,
	pub followup: String,
}

#[derive(Default)]
pub struct Continuation {
	last: Option<(String, String, Instant)>,
}

impl Continuation {
	pub fn text<'a>(&self, full: &'a str, body: Option<&'a BodyMessage>, at: Instant) -> &'a str {
		if let (Some((system, name, last)), Some(body)) = (&self.last, body)
			&& system == &body.system
			&& name == &body.name
			&& at.saturating_duration_since(*last) < WINDOW
		{
			&body.followup
		} else {
			full
		}
	}

	pub fn record(&mut self, body: Option<&BodyMessage>, at: Instant) {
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
