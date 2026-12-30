use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(15);

/// The body that an announcement is about, and its shorter text.
#[derive(Clone, Debug)]
pub struct BodyMessage {
	/// The game's number for the star system, as decimal text.
	pub system: String,
	/// The full name of the body, as the game writes it.
	pub name: String,
	/// The announcement without the name of the body.
	///
	/// It is empty if there is nothing more to say than the name. Then say nothing.
	pub followup: String,
}

/// Chooses the shorter text when announcements about one body follow each other.
///
/// After "Body A 5 a. Biological signals: 6." a second message about the same body need
/// not name it again. This holds for 15 seconds, and only if no other announcement came
/// between.
///
/// For each announcement call [`text`](Self::text), show or speak the result, and then
/// call [`record`](Self::record). If the result is empty, there is nothing to say: then
/// don't call `record`. `T` is the clock: an [`Instant`], or a `u64` with Unix seconds.
///
/// Use one for the screen and another for the voice, because they have different texts and
/// may not show and say the same announcements.
///
/// ```
/// use edd_announcements::{BodyMessage, Continuation};
///
/// let body = BodyMessage {
///     system: "42".into(),
///     name: "Example A 5 a".into(),
///     followup: "Detailed surface scan complete.".into(),
/// };
/// let full = "Body A 5 a. Detailed surface scan complete.";
///
/// let mut last = Continuation::<u64>::default();
/// assert_eq!(last.text(full, Some(&body), 100), full);
/// last.record(Some(&body), 100);
/// assert_eq!(last.text(full, Some(&body), 110), "Detailed surface scan complete.");
/// ```
#[derive(Debug)]
pub struct Continuation<T = Instant> {
	last: Option<(String, String, T)>,
}

impl<T> Default for Continuation<T> {
	fn default() -> Self {
		Self { last: None }
	}
}

/// A reading of a clock that a [`Continuation`] can compare.
pub trait Moment: Copy {
	/// How long after `earlier` this is. Zero if `earlier` is the later one.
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
	/// Chooses between the full text and the follow-up of `body`.
	///
	/// It is the follow-up if the last recorded announcement was about the same body,
	/// less than 15 seconds before `at`. The result can be empty: then there is nothing
	/// to say.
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

	/// Notes that an announcement was made at that time.
	///
	/// Pass `None` if it was not about a body, so that the next one gives the full name
	/// again.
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
