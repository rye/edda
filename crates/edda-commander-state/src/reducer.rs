use crate::{InventoryCategoryEvidence, InventoryEventKind, InventoryEvidence};
use edda_body_context::BodyContextState;
use edda_exploration::{ExplorationState, Opportunity};
use edda_journal_archive::StoredRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Projection {
    pub parser_version: u32,
    pub processed_through: u64,
    pub confirmed_location: Option<Location>,
    pub material_inventory: BTreeMap<String, BTreeMap<String, u64>>,
    pub inventory_complete: BTreeMap<String, bool>,
    pub inventory_observed_at: Option<String>,
    /// Missing in legacy checkpoints: retain unknown provenance rather than
    /// attributing the global latest event time to every category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory_evidence: Option<InventoryEvidence>,
    pub unknown_events: u64,
    pub malformed_events: u64,
    pub warnings: Vec<String>,
    pub exploration: ExplorationState,
    pub body_context: BodyContextState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub system_name: Option<String>,
    pub system_address: Option<String>,
    pub star_pos_ly: [f64; 3],
    pub observed_at: Option<String>,
    pub received_at_unix: u64,
    pub sequence: u64,
}

impl Projection {
    pub fn current_system_address(&self) -> Option<&str> {
        self.confirmed_location
            .as_ref()
            .and_then(|location| location.system_address.as_deref())
    }

    pub fn opportunities(&self) -> Vec<Opportunity> {
        self.current_system_address()
            .map(|system| self.exploration.opportunities_for(system))
            .unwrap_or_default()
    }

    pub(crate) fn warn(&mut self, code: &str) {
        if !self.warnings.iter().any(|x| x == code) {
            self.warnings.push(code.into());
        }
    }
    pub(crate) fn invalidate_inventory(&mut self, code: &str) {
        for category in ["Raw", "Manufactured", "Encoded"] {
            self.inventory_complete.insert(category.into(), false);
        }
        self.warn(code);
    }
    pub fn malformed_record(&mut self) -> &'static str {
        self.malformed_events += 1;
        self.invalidate_inventory("MALFORMED_JOURNAL_RECORD");
        "malformed_json"
    }

    pub fn apply_parsed(&mut self, v: &Value, stored: &StoredRecord) -> &'static str {
        if self.parser_version >= crate::CORRECTED_PARSER_VERSION
            && v.get("timestamp").is_some_and(|time| {
                !time
                    .as_str()
                    .is_some_and(|s| s.len() <= 64 && crate::inventory::valid_observed_at(s))
            })
        {
            // Validate the original source clock before the body reducer's
            // display-text sanitization can turn malformed input into a date.
            // This temporary parsed frame changes no retained raw bytes.
            let mut normalized = v.clone();
            if let Some(object) = normalized.as_object_mut() {
                object.remove("timestamp");
            }
            self.warn("INVALID_SOURCE_TIMESTAMP");
            return self.apply_normalized(&normalized, stored);
        }
        self.apply_normalized(v, stored)
    }
    fn apply_normalized(&mut self, v: &Value, stored: &StoredRecord) -> &'static str {
        let Some(event) = v.get("event").and_then(Value::as_str) else {
            self.malformed_events += 1;
            self.invalidate_inventory("MISSING_EVENT_KIND");
            return "missing_event_kind";
        };
        self.exploration.apply(v, stored.record.sequence);
        self.body_context.apply_with_receipt(
            v,
            stored.record.sequence,
            Some(stored.received_at_unix),
        );
        if self.parser_version == crate::EXPANDED_PARSER_VERSION
            && let Some(disposition) = self.apply_expanded_event(event, v, stored)
        {
            return disposition;
        }
        match event {
            "Location" | "FSDJump" | "CarrierJump" => {
                let pos = v
                    .get("StarPos")
                    .and_then(Value::as_array)
                    .filter(|p| p.len() == 3);
                let pos = pos.and_then(|p| Some([p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?]));
                if let Some(pos) = pos.filter(|p| p.iter().all(|x| x.is_finite())) {
                    self.confirmed_location = Some(Location {
                        system_name: v
                            .get("StarSystem")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        system_address: decimal_address(v.get("SystemAddress")),
                        star_pos_ly: pos,
                        observed_at: timestamp(v),
                        received_at_unix: stored.received_at_unix,
                        sequence: stored.record.sequence,
                    });
                    "confirmed_location"
                } else {
                    self.warn("LOCATION_WITHOUT_VALID_POSITION");
                    "invalid_location"
                }
            }
            "Materials" => {
                for category in ["Raw", "Manufactured", "Encoded"] {
                    if let Some(items) = v.get(category).and_then(Value::as_array) {
                        let mut counts = BTreeMap::new();
                        let mut complete = true;
                        for item in items {
                            match (
                                item.get("Name").and_then(Value::as_str),
                                item.get("Count").and_then(Value::as_u64),
                            ) {
                                (Some(name), Some(count)) => {
                                    if counts.insert(name.to_ascii_lowercase(), count).is_some() {
                                        complete = false;
                                    }
                                }
                                _ => complete = false,
                            }
                        }
                        self.material_inventory.insert(category.into(), counts);
                        self.inventory_complete.insert(category.into(), complete);
                        self.inventory_event(category, InventoryEventKind::Materials, v, stored);
                    } else if self.parser_version >= crate::CORRECTED_PARSER_VERSION
                        && v.get(category).is_some()
                    {
                        self.inventory_complete.insert(category.into(), false);
                        self.warn("INVALID_MATERIAL_SNAPSHOT");
                        self.inventory_event(category, InventoryEventKind::Materials, v, stored);
                    }
                }
                self.inventory_observed_at = timestamp(v);
                "inventory_snapshot"
            }
            "MaterialCollected" | "MaterialDiscarded" => {
                let category = v
                    .get("Category")
                    .and_then(Value::as_str)
                    .and_then(canonical_category);
                let name = v.get("Name").and_then(Value::as_str);
                let count = v.get("Count").and_then(Value::as_u64);
                if let (Some(category), Some(name), Some(count)) = (category, name, count) {
                    self.delta(category, name, count, event == "MaterialCollected");
                    self.inventory_event(
                        category,
                        if event == "MaterialCollected" {
                            InventoryEventKind::MaterialCollected
                        } else {
                            InventoryEventKind::MaterialDiscarded
                        },
                        v,
                        stored,
                    );
                    self.inventory_observed_at = timestamp(v);
                    "inventory_delta"
                } else {
                    self.invalidate_inventory("INVALID_MATERIAL_DELTA");
                    "invalid_inventory_delta"
                }
            }
            "MaterialTrade" => {
                // Journal trade provides independent Paid and Received material records.
                let paid = trade_part(v.get("Paid"));
                let received = trade_part(v.get("Received"));
                if let (Some((category_a, name_a, count_a)), Some((category_b, name_b, count_b))) =
                    (paid, received)
                {
                    self.delta(category_a, name_a, count_a, false);
                    self.delta(category_b, name_b, count_b, true);
                    self.inventory_event(category_a, InventoryEventKind::MaterialTrade, v, stored);
                    self.inventory_event(category_b, InventoryEventKind::MaterialTrade, v, stored);
                    self.inventory_observed_at = timestamp(v);
                    "inventory_trade"
                } else {
                    self.invalidate_inventory("INVALID_MATERIAL_TRADE");
                    "invalid_inventory_trade"
                }
            }
            "StartJump" | "FSDTarget" | "Fileheader" | "LoadGame" | "Shutdown" | "Commander" => {
                "ignored_known_event"
            }
            "Scan" | "FSSBodySignals" | "SAASignalsFound" | "SAAScanComplete" => {
                "exploration_observation"
            }
            "ApproachBody" | "SupercruiseExit" | "Touchdown" | "LeaveBody" | "Liftoff" => {
                "body_context_observation"
            }
            _ => {
                self.unknown_events += 1;
                // No client event allowlist: unknown events may affect materials; be conservative.
                self.invalidate_inventory("UNSUPPORTED_JOURNAL_EVENTS");
                "unsupported_event"
            }
        }
    }
    pub(crate) fn inventory_event(
        &mut self,
        category: &str,
        event_kind: InventoryEventKind,
        v: &Value,
        stored: &StoredRecord,
    ) {
        let observed_at = timestamp(v).filter(|time| crate::inventory::valid_observed_at(time));
        self.inventory_evidence
            .get_or_insert_with(InventoryEvidence::default)
            .categories
            .insert(
                category.into(),
                InventoryCategoryEvidence {
                    observed_at,
                    received_at_unix: stored.received_at_unix,
                    sequence: stored.record.sequence,
                    event_kind,
                },
            );
    }
    pub(crate) fn delta(&mut self, category: &str, name: &str, count: u64, add: bool) {
        if !self.inventory_complete.contains_key(category) {
            self.inventory_complete.insert(category.into(), false);
        }
        let counts = self.material_inventory.entry(category.into()).or_default();
        let current = counts.get(&name.to_ascii_lowercase()).copied().unwrap_or(0);
        let next = if add {
            current.checked_add(count)
        } else {
            current.checked_sub(count)
        };
        if let Some(next) = next {
            counts.insert(name.to_ascii_lowercase(), next);
        } else {
            self.inventory_complete.insert(category.into(), false);
            self.warn("INVENTORY_DELTA_OUT_OF_RANGE");
        }
    }
}
pub(crate) fn canonical_category(s: &str) -> Option<&'static str> {
    match s.to_ascii_lowercase().as_str() {
        "raw" => Some("Raw"),
        "manufactured" => Some("Manufactured"),
        "encoded" => Some("Encoded"),
        _ => None,
    }
}
fn trade_part(v: Option<&Value>) -> Option<(&'static str, &str, u64)> {
    let v = v?;
    Some((
        canonical_category(v.get("Category")?.as_str()?)?,
        v.get("Material")?.as_str()?,
        v.get("Quantity")?.as_u64()?,
    ))
}
pub(crate) fn timestamp(v: &Value) -> Option<String> {
    v.get("timestamp")
        .and_then(Value::as_str)
        .map(str::to_owned)
}
fn decimal_address(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => s.parse::<u64>().ok().map(|n| n.to_string()),
        Value::Number(n) => n.as_u64().map(|n| n.to_string()),
        _ => None,
    }
}
