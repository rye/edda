use anyhow::{Result, ensure};
pub use edda_cache_client::{DemandReceipt, DemandRequest};
use edda_domain::CommanderId;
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
                && (1..=100000).contains(&self.max_job_bodies),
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Priority {
    pub score: u32,
    pub reasons: Vec<&'static str>,
}
pub fn priority(
    pinned: bool,
    demanded: bool,
    distance: Option<f64>,
    stale: bool,
    radius: f64,
) -> Priority {
    if pinned {
        return Priority {
            score: 100,
            reasons: vec!["operator_pin"],
        };
    }
    if demanded {
        return Priority {
            score: 90,
            reasons: vec!["explicit_demand"],
        };
    }
    match distance.filter(|d| d.is_finite() && *d >= 0.0 && *d <= radius) {
        Some(d) => Priority {
            score: (if stale { 35 } else { 75 }) - ((d / radius.max(1.0)) * 10.0) as u32,
            reasons: vec![if stale {
                "stale_confirmed_interest"
            } else {
                "confirmed_interest"
            }],
        },
        None => Priority {
            score: 0,
            reasons: vec!["outside_interest"],
        },
    }
}
