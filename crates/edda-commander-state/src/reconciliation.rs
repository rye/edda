//! Read-only checks against a subsequent independent journal snapshot. These
//! diagnostics never enter a checkpoint or change parser/version semantics.
use crate::Projection;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationStatus {
    Match,
    Mismatch,
    Unverifiable,
    InvalidSnapshot,
}
#[derive(Debug, Serialize)]
pub struct MaterialDifference {
    pub name: String,
    pub calculated: u64,
    pub reported: u64,
}
#[derive(Debug, Serialize)]
pub struct InventoryReconciliation {
    pub category: &'static str,
    pub status: ReconciliationStatus,
    pub differences: Vec<MaterialDifference>,
}
impl Projection {
    /// Call immediately BEFORE applying a Materials record. Only categories
    /// previously complete can be verified. Missing categories are not empty
    /// snapshots; missing material entries in a valid full category mean zero.
    /// Input/report size is bounded independently of checkpoint configuration.
    pub fn reconcile_materials(&self, value: &Value) -> Vec<InventoryReconciliation> {
        if value.get("event").and_then(Value::as_str) != Some("Materials") {
            return Vec::new();
        }
        ["Raw", "Manufactured", "Encoded"]
            .into_iter()
            .filter_map(|category| {
                let snapshot = value.get(category)?;
                let reported = parse_category(snapshot);
                let (status, differences) = match reported {
                    None => (ReconciliationStatus::InvalidSnapshot, Vec::new()),
                    Some(_)
                        if self.inventory_complete.get(category) != Some(&true)
                            || !self.material_inventory.contains_key(category) =>
                    {
                        (ReconciliationStatus::Unverifiable, Vec::new())
                    }
                    Some(reported) => {
                        let calculated = &self.material_inventory[category];
                        if calculated.len() > 1024
                            || calculated
                                .keys()
                                .any(|name| name.is_empty() || name.len() > 256)
                        {
                            return Some(InventoryReconciliation {
                                category,
                                status: ReconciliationStatus::Unverifiable,
                                differences: Vec::new(),
                            });
                        }
                        let names: BTreeSet<_> = calculated.keys().chain(reported.keys()).collect();
                        let differences: Vec<_> = names
                            .into_iter()
                            .filter_map(|name| {
                                let calculated = calculated.get(name).copied().unwrap_or(0);
                                let reported = reported.get(name).copied().unwrap_or(0);
                                (calculated != reported).then(|| MaterialDifference {
                                    name: name.clone(),
                                    calculated,
                                    reported,
                                })
                            })
                            .collect();
                        (
                            if differences.is_empty() {
                                ReconciliationStatus::Match
                            } else {
                                ReconciliationStatus::Mismatch
                            },
                            differences,
                        )
                    }
                };
                Some(InventoryReconciliation {
                    category,
                    status,
                    differences,
                })
            })
            .collect()
    }
}
fn parse_category(value: &Value) -> Option<BTreeMap<String, u64>> {
    let items = value.as_array()?;
    if items.len() > 1024 {
        return None;
    }
    let mut counts = BTreeMap::new();
    for item in items {
        let name = item.get("Name")?.as_str()?;
        if name.is_empty() || name.len() > 256 {
            return None;
        }
        if counts
            .insert(name.to_ascii_lowercase(), item.get("Count")?.as_u64()?)
            .is_some()
        {
            return None;
        }
    }
    Some(counts)
}
