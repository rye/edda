use anyhow::{Result, ensure};
pub use edd_cache_client::{DemandPhase, DemandReceipt, DemandRequest, ReceiptStatus, Refusal};
use edd_domain::CommanderId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
	pub version: String,
	pub commander_id: CommanderId,
	pub max_radius_ly: f64,
	pub protected_radius_ly: f64,
	pub stale_after_seconds: u32,
	pub requests_per_minute: u32,
	pub max_active_per_principal: u32,
	pub max_active_global: u32,
	pub max_scope_systems: u32,
	pub max_job_bytes: u64,
	pub max_job_bodies: u64,
	pub max_reserved_bytes: u64,
	pub demand_ttl_seconds: u32,
	pub cooldown_seconds: u32,
	pub background_job_slots: u32,
	pub minimum_normalizer_revision: u32,
	pub protection_ttl_seconds: u32,
	pub max_pins: u32,
	pub allow_eviction: bool,
}
impl Policy {
	/// Checks the policy against the supported ranges.
	///
	/// # Errors
	/// Returns an error if policy identity, radii, rate, storage, or work limits are invalid.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.version.is_empty()
				&& self.version.len() <= 128
				&& self
					.version
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
			"invalid cache policy version"
		);
		ensure!(
			self.max_radius_ly.is_finite()
				&& (0.0..=1000.0).contains(&self.max_radius_ly)
				&& self.protected_radius_ly.is_finite()
				&& (0.0..=self.max_radius_ly).contains(&self.protected_radius_ly),
			"invalid finite cache radii"
		);
		ensure!(
			(1..=86400).contains(&self.stale_after_seconds)
				&& (1..=120).contains(&self.requests_per_minute),
			"invalid age/rate budget"
		);
		ensure!(
			(1..=64).contains(&self.max_active_per_principal)
				&& (1..=256).contains(&self.max_active_global)
				&& self.max_active_per_principal <= self.max_active_global,
			"invalid active demand budget"
		);
		ensure!(
			(1..=64).contains(&self.max_scope_systems)
				&& (1..=64 * 1024 * 1024).contains(&self.max_job_bytes)
				&& (1..=100_000).contains(&self.max_job_bodies),
			"invalid bounded work budget"
		);
		ensure!(
			self.max_reserved_bytes >= self.max_job_bytes
				&& self.max_reserved_bytes <= 4 * 1024 * 1024 * 1024,
			"invalid global pending byte budget"
		);
		ensure!(
			self.background_job_slots <= 64
				&& self.max_job_bytes * u64::from(self.background_job_slots)
					<= self.max_reserved_bytes,
			"invalid background work reservation"
		);
		ensure!(
			(1..=3600).contains(&self.demand_ttl_seconds)
				&& (1..=3600).contains(&self.cooldown_seconds)
				&& (1..=65535).contains(&self.minimum_normalizer_revision)
				&& (1..=300).contains(&self.protection_ttl_seconds)
				&& (1..=4096).contains(&self.max_pins),
			"invalid finite policy limits"
		);
		Ok(())
	}
}
#[derive(Debug, Clone)]
pub struct AuthScope {
	principal_id: String,
	commander_id: CommanderId,
}
impl AuthScope {
	/// Called only by authenticated server composition, never from tool args.
	///
	/// # Errors
	/// Returns an error if the authenticated principal is empty, oversized, or contains
	/// disallowed characters.
	pub fn authenticated(principal: impl Into<String>, commander_id: CommanderId) -> Result<Self> {
		let principal_id = principal.into();
		ensure!(
			!principal_id.is_empty()
				&& principal_id.len() <= 128
				&& principal_id
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
			"invalid authenticated principal"
		);
		Ok(Self {
			principal_id,
			commander_id,
		})
	}
	pub(crate) fn principal(&self) -> &str {
		&self.principal_id
	}
	pub(crate) fn commander(&self) -> &CommanderId {
		&self.commander_id
	}
}
/// Score of an operator pin. Scores rank background work: a higher score goes
/// first and 100 is the highest. The SQL function `set_background_work` computes
/// the same numbers.
pub const PIN_SCORE: u32 = 100;

/// Score of a system near the commander's confirmed position.
///
/// It falls by up to 10 with distance: from 75 to 65, or from 35 to 25 if the position is
/// stale. A system outside `radius` light years, or at an unknown distance, scores 0.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "the distance filter keeps the deliberately truncated penalty between 0 and 10"
)]
#[must_use]
pub fn interest_score(distance: Option<f64>, stale: bool, radius: f64) -> u32 {
	distance
		.filter(|d| d.is_finite() && *d >= 0.0 && *d <= radius)
		.map_or(0, |d| {
			(if stale { 35 } else { 75 }) - ((d / radius.max(1.0)) * 10.0) as u32
		})
}
