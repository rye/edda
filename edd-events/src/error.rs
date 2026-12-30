use std::fmt;

/// Why the hub refused a request. Its text is the code that clients receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubError {
	/// A name in the list of event types fails [`valid_event_type`](crate::valid_event_type), or
	/// the list has more than 64 names.
	InvalidEventTypes,
	/// The queue capacity is not between 1 and 32.
	InvalidQueueCapacity,
	/// The hub already has [`MAX_SUBSCRIBERS`](crate::MAX_SUBSCRIBERS) subscriptions.
	///
	/// A slot becomes free when one of them is dropped.
	TooManySubscribers,
	/// The subscription does not belong to this hub.
	SubscriptionUnavailable,
	/// The hub cannot be used anymore, because a thread panicked while it changed the hub.
	Unavailable,
}

impl HubError {
	/// The code for this error in answers to clients, such as `too_many_subscribers`.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::InvalidEventTypes => "invalid_event_types",
			Self::InvalidQueueCapacity => "invalid_queue_capacity",
			Self::TooManySubscribers => "too_many_subscribers",
			Self::SubscriptionUnavailable => "subscription_unavailable",
			Self::Unavailable => "event_hub_unavailable",
		}
	}
}

impl fmt::Display for HubError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.as_str())
	}
}

impl std::error::Error for HubError {}
