//! Checksums detect corruption. They do not authenticate arbitrary checkpoint
//! semantics supplied by the trusted private reducer/write authority.
use crate::Projection;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointBounds {
    pub max_bytes: u32,
    pub max_material_items_per_category: u32,
    pub max_material_name_bytes: u32,
    pub max_exploration_systems: u32,
    pub max_exploration_bodies_per_system: u32,
    pub max_warning_codes: u32,
}
impl CheckpointBounds {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1024..=1048576).contains(&self.max_bytes)
                && (1..=1024).contains(&self.max_material_items_per_category)
                && (1..=256).contains(&self.max_material_name_bytes)
                && (1..=4096).contains(&self.max_exploration_systems)
                && (1..=1024).contains(&self.max_exploration_bodies_per_system)
                && (1..=64).contains(&self.max_warning_codes),
            "invalid finite normalized checkpoint bounds"
        );
        Ok(())
    }
}
pub fn encode_checkpoint(projection: &Projection, bounds: &CheckpointBounds) -> Result<Vec<u8>> {
    validate_projection(projection, bounds)?;
    let mut output = CappedCheckpoint {
        bytes: Vec::with_capacity(bounds.max_bytes as usize),
        limit: bounds.max_bytes as usize,
    };
    serde_json::to_writer(&mut output,projection).map_err(|error|anyhow::anyhow!("normalized checkpoint serialization/capacity refused; raw replay input retained: {error}"))?;
    Ok(output.bytes)
}
struct CappedCheckpoint {
    bytes: Vec<u8>,
    limit: usize,
}
impl std::io::Write for CappedCheckpoint {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other(
                "normalized checkpoint byte capacity reached",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub fn decode_checkpoint(
    bytes: &[u8],
    expected_sha256: &str,
    bounds: &CheckpointBounds,
) -> Result<Projection> {
    bounds.validate()?;
    ensure!(
        bytes.len() <= bounds.max_bytes as usize,
        "checkpoint byte limit exceeded"
    );
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == expected_sha256,
        "checkpoint checksum mismatch"
    );
    let projection: Projection = serde_json::from_slice(bytes)?;
    validate_projection(&projection, bounds)?;
    Ok(projection)
}
fn validate_projection(p: &Projection, b: &CheckpointBounds) -> Result<()> {
    b.validate()?;
    ensure!(
        p.unknown_events
            .checked_add(p.malformed_events)
            .is_some_and(|n| n <= p.processed_through),
        "checkpoint interpretation counters exceed the applied prefix"
    );
    ensure!(
        (1..=65535).contains(&p.parser_version)
            && p.material_inventory.len() <= 3
            && p.inventory_complete.len() <= 3
            && p.material_inventory
                .keys()
                .chain(p.inventory_complete.keys())
                .all(|category| matches!(category.as_str(), "Raw" | "Manufactured" | "Encoded")),
        "checkpoint contains unsupported normalized category/version"
    );
    ensure!(
        p.inventory_evidence.as_ref().is_none_or(|evidence| evidence
            .within_bounds(p.processed_through)
            && evidence
                .categories
                .keys()
                .all(|category| p.material_inventory.contains_key(category)
                    && p.inventory_complete.contains_key(category))),
        "checkpoint inventory evidence version/category/sequence/time is invalid"
    );
    ensure!(
        p.material_inventory.values().all(|items| items.len()
            <= b.max_material_items_per_category as usize
            && items
                .keys()
                .all(|name| !name.is_empty() && name.len() <= b.max_material_name_bytes as usize)),
        "normalized material checkpoint cardinality/name capacity reached; raw replay input retained"
    );
    ensure!(
        p.warnings.len() <= b.max_warning_codes as usize
            && p.warnings.iter().all(|code| !code.is_empty()
                && code.len() <= 128
                && code.bytes().all(|c| c.is_ascii_uppercase() || c == b'_')),
        "normalized warning checkpoint capacity reached"
    );
    ensure!(
        p.exploration.checkpoint_within_bounds(
            b.max_exploration_systems as usize,
            b.max_exploration_bodies_per_system as usize
        ) && p.body_context.checkpoint_within_bounds(),
        "normalized exploration/body checkpoint cardinality reached; raw replay input retained"
    );
    ensure!(
        p.confirmed_location.as_ref().is_none_or(|location| location
            .star_pos_ly
            .iter()
            .all(|v| v.is_finite())
            && location.sequence <= p.processed_through),
        "checkpoint location is not finite/within its applied prefix"
    );
    Ok(())
}
