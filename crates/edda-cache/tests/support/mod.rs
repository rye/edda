use edda_cache::{DemandRequest, Policy};
use edda_domain::{CommanderId, PositionLy};
use edda_ingestion::DetailTier;

pub fn policy() -> Policy {
    Policy {
        version: "cache-test-v1".into(),
        commander_id: CommanderId::new("synthetic").unwrap(),
        max_radius_ly: 150.0,
        protected_radius_ly: 150.0,
        stale_after_seconds: 3600,
        requests_per_minute: 4,
        max_active_per_principal: 4,
        max_active_global: 8,
        max_scope_systems: 2,
        max_job_bytes: 1048576,
        max_job_bodies: 1000,
        max_reserved_bytes: 3 * 1048576,
        demand_ttl_seconds: 60,
        cooldown_seconds: 30,
        minimum_normalizer_revision: 2,
        protection_ttl_seconds: 60,
        max_pins: 8,
        background_job_slots: 0,
        allow_eviction: false,
    }
}
pub fn request(x: f64, radius: f64, key: &str) -> DemandRequest {
    DemandRequest {
        center: PositionLy { x, y: 0.0, z: 0.0 },
        radius_ly: radius,
        tier: DetailTier::BodyMaterials,
        query_fingerprint: "a".repeat(64),
        idempotency_key: key.into(),
    }
}
