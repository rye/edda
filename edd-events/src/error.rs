use std::fmt;

/// Why the hub refused a request. Its text is the code that clients receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubError {
	InvalidEventTypes,
	InvalidQueueCapacity,
	TooManySubscribers,
	/// The subscription is not one of this hub's, or no longer.
	SubscriptionUnavailable,
	Unavailable,
}

impl HubError {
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
