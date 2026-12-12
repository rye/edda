//! Common outward mapping for the minimum-interest read.
use edda_domain::{CoarseInterest, CommanderId, PositionLy};

pub(super) struct InterestProjection {
	pub(super) source_generation: String,
	pub(super) source_revision: u64,
	pub(super) confirmed_position: Option<[f64; 3]>,
	pub(super) observed_at: Option<String>,
	pub(super) received_at_unix: Option<u64>,
	pub(super) transport_gap: bool,
}

impl InterestProjection {
	pub(super) fn into_interest(self, commander_id: CommanderId) -> anyhow::Result<CoarseInterest> {
		let interest = CoarseInterest {
			schema_version: 1,
			commander_id,
			source_generation: self.source_generation,
			source_revision: self.source_revision,
			confirmed_position: self
				.confirmed_position
				.map(|[x, y, z]| PositionLy { x, y, z }),
			observed_at: self.observed_at,
			received_at_unix: self.received_at_unix,
			transport_gap: self.transport_gap,
		};
		interest.validate()?;
		Ok(interest)
	}
}
