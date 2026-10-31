//! Versioned category evidence. New transaction kinds are emitted only by parser v3.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum InventoryEventKind {
    Materials,
    MaterialCollected,
    MaterialDiscarded,
    MaterialTrade,
    EngineerCraft,
    Synthesis,
    MissionCompleted,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryCategoryEvidence {
    pub observed_at: Option<String>,
    pub received_at_unix: u64,
    pub sequence: u64,
    pub event_kind: InventoryEventKind,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryEvidence {
    pub version: u32,
    pub categories: BTreeMap<String, InventoryCategoryEvidence>,
}
impl Default for InventoryEvidence {
    fn default() -> Self {
        Self {
            version: 1,
            categories: BTreeMap::new(),
        }
    }
}
pub(crate) fn valid_observed_at(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && chrono::DateTime::parse_from_rfc3339(value).is_ok()
}
impl InventoryEvidence {
    pub(crate) fn within_bounds(&self, through: u64) -> bool {
        self.version == 1
            && (1..=3).contains(&self.categories.len())
            && self.categories.iter().all(|(category, evidence)| {
                matches!(category.as_str(), "Raw" | "Manufactured" | "Encoded")
                    && evidence.sequence > 0
                    && evidence.sequence <= through
                    && evidence
                        .observed_at
                        .as_deref()
                        .is_none_or(valid_observed_at)
            })
    }
}
