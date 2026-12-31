use anyhow::{Result, ensure};
use edd_domain::CommanderId;
use serde::{Deserialize, Serialize};

/// The limits that an operator gives the cache controller for one commander.
///
/// The controller has one policy at a time and does nothing without one. [`configure`] stores
/// it, and [`validate`](Self::validate) checks the ranges that are given here. A demand keeps
/// the policy under which it was accepted.
///
/// [`configure`]: crate::configure
///
/// ```
/// let policy: edd_cache::Policy = serde_json::from_value(serde_json::json!({
///     "version": "example-1",
///     "commander_id": "commander-0001",
///     "max_radius_ly": 100.0,
///     "protected_radius_ly": 50.0,
///     "stale_after_seconds": 900,
///     "requests_per_minute": 30,
///     "max_active_per_principal": 4,
///     "max_active_global": 16,
///     "max_scope_systems": 32,
///     "max_job_bytes": 1_048_576,
///     "max_job_bodies": 1_000,
///     "max_reserved_bytes": 67_108_864,
///     "demand_ttl_seconds": 600,
///     "cooldown_seconds": 60,
///     "background_job_slots": 8,
///     "minimum_normalizer_revision": 1,
///     "protection_ttl_seconds": 60,
///     "max_pins": 64,
///     "allow_eviction": false
/// }))?;
/// policy.validate()?;
/// # Ok::<(), anyhow::Error>(())
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
	/// A name for this policy that the operator chooses: 1 to 128 ASCII letters, digits and
	/// characters of `-_.`.
	///
	/// It appears in plans and reports. The controller counts the revisions of the policy itself.
	pub version: String,
	/// The commander whose position is followed and whose demands are accepted.
	///
	/// It cannot be changed in a stored policy.
	pub commander_id: CommanderId,
	/// The largest radius that a demand can have, in light-years, from 0 to 1000.
	pub max_radius_ly: f64,
	/// How far around the commander details are loaded in the background and kept, in light-years.
	///
	/// It is at most [`max_radius_ly`](Self::max_radius_ly).
	pub protected_radius_ly: f64,
	/// The age at which the commander's interest counts as stale, 1 to 86400 seconds.
	///
	/// The age runs from the time in the game's journal until now. The interest is also stale if its
	/// time is unknown or in the future, or if the API server says that journal data is missing.
	///
	/// Work around a stale position has a lower priority. The systems there stay protected, and
	/// [`plan_eviction`](crate::plan_eviction) still works, but
	/// [`select_watermark_plan`](crate::select_watermark_plan) makes no plan.
	pub stale_after_seconds: u32,
	/// How many demands one caller can send in a minute, 1 to 120. Repeated and most refused ones
	/// count too. Asking for the status of a demand does not count.
	///
	/// The minute starts with the caller's first request. The count is stored in the database, so a
	/// restart does not reset it.
	pub requests_per_minute: u32,
	/// How many active demands one caller can have, 1 to 64.
	pub max_active_per_principal: u32,
	/// How many active demands there can be in total, 1 to 256.
	///
	/// It is not less than [`max_active_per_principal`](Self::max_active_per_principal).
	pub max_active_global: u32,
	/// How many systems one demand can cover, 1 to 64.
	///
	/// It also limits how many systems around the commander one [`tick`](crate::tick) looks at for
	/// background work.
	pub max_scope_systems: u32,
	/// How much data the job for one system can take in, 1 byte to 64 MiB.
	///
	/// This much is reserved for each system of a demand.
	pub max_job_bytes: u64,
	/// How many bodies the job for one system can take in, 1 to 100000.
	pub max_job_bodies: u64,
	/// How much data all demands and the background work can reserve together, at most 4 GiB.
	pub max_reserved_bytes: u64,
	/// How long a demand lasts, 1 to 3600 seconds.
	pub demand_ttl_seconds: u32,
	/// How long the same caller has to wait before it can repeat a request whose demand has ended,
	/// 1 to 3600 seconds.
	pub cooldown_seconds: u32,
	/// How many systems get work without a demand at the same time, 0 to 64. Pinned systems and
	/// systems around the commander share these places.
	///
	/// Their [`max_job_bytes`](Self::max_job_bytes) are reserved from
	/// [`max_reserved_bytes`](Self::max_reserved_bytes).
	pub background_job_slots: u32,
	/// The lowest version of the code that prepares details, 1 to 65535.
	///
	/// Details from an older version count as missing.
	pub minimum_normalizer_revision: u32,
	/// How long the protection from one refresh lasts, 1 to 300 seconds.
	///
	/// No details can be removed after that until the next refresh.
	pub protection_ttl_seconds: u32,
	/// How many systems can be pinned, 1 to 4096.
	pub max_pins: u32,
	/// Whether [`execute_eviction`](crate::execute_eviction) can remove details. Plans can be made
	/// in any case.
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
/// Who sends a demand, and for which commander.
///
/// A server makes this after it has checked the caller's token. The caller is called the
/// principal here.
#[derive(Debug, Clone)]
pub struct AuthScope {
	principal_id: String,
	commander_id: CommanderId,
}
impl AuthScope {
	/// Names a caller that the server has authenticated.
	///
	/// Never take these values from a request. The principal is 1 to 128 ASCII letters, digits and
	/// characters of `-_.:`. It owns its demands, so it has to stay the same when the token changes.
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
/// The score of a pinned system in the background work.
///
/// A higher score goes first, and 100 is the highest.
pub const PIN_SCORE: u32 = 100;

/// The score in the background work of a system near the commander's confirmed position.
///
/// It falls by up to 10 with distance: from 75 to 65, or from 35 to 25 if the position is
/// stale. A system outside `radius` light-years, or at an unknown distance, scores 0.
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
