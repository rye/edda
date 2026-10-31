//! Read-time policy only. Source age never changes completeness, retained facts,
//! receipt clocks, cache-interest admission or event delivery.
use serde_json::{Value, json};
use std::num::NonZeroU32;

#[derive(Clone, Copy)]
pub(crate) struct SourceAgePolicy {
    max_age_seconds: NonZeroU32,
}
impl SourceAgePolicy {
    pub(crate) fn new(max_age_seconds: NonZeroU32) -> Self {
        Self { max_age_seconds }
    }
    fn descriptor(self) -> Value {
        json!({"version":1,"basis":"source_observation_age","max_age_seconds":self.max_age_seconds.get()})
    }
    fn stale(self, observation: &Value) -> Value {
        if observation.get("source_age_status").and_then(Value::as_str) == Some("known") {
            observation
                .get("source_age_seconds")
                .and_then(Value::as_u64)
                .map(|age| json!(age > u64::from(self.max_age_seconds.get())))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    }
    fn evidence(self, evidence: &mut Value) {
        if let Some(observation) = evidence.get_mut("observation") {
            observation["stale"] = self.stale(observation);
        }
    }
    pub(crate) fn context(self, view: &mut Value) {
        view["freshness_policy"] = self.descriptor();
        view["stale"] = Value::Null;
        if let Some(observation) = view
            .get_mut("confirmed_location")
            .and_then(|location| location.get_mut("observation"))
        {
            observation["stale"] = self.stale(observation);
            let stale = observation["stale"].clone();
            view["stale"] = stale;
        }
    }
    pub(crate) fn inventory(self, view: &mut Value) {
        view["freshness_policy"] = self.descriptor();
        view["stale"] = Value::Null;
        for category in ["Raw", "Manufactured", "Encoded"] {
            if let Some(status) = view
                .get_mut("category_status")
                .and_then(|status| status.get_mut(category))
            {
                status["stale"] = self.stale(status);
            }
        }
        view["interpretation"] = json!(
            "Confidence describes counts in the applied prefix. Source-age policy applies independently per category; receipt time and completeness do not establish source freshness. Unknown or future source age stays unknown."
        );
    }
    pub(crate) fn body_context(self, view: &mut Value) {
        view["freshness_policy"] = self.descriptor();
        view["stale"] = Value::Null;
        if let Some(evidence) = view
            .get_mut("system")
            .and_then(|system| system.get_mut("evidence"))
        {
            self.evidence(evidence);
        }
        for key in ["current_body", "last_scanned_body"] {
            if let Some(body) = view.get_mut(key) {
                if let Some(evidence) = body.get_mut("evidence") {
                    self.evidence(evidence);
                }
                if let Some(dossier) = body.get_mut("dossier") {
                    if let Some(evidence) = dossier.get_mut("name_evidence") {
                        self.evidence(evidence);
                    }
                    if let Some(evidence) = dossier
                        .get_mut("scan")
                        .and_then(|scan| scan.get_mut("evidence"))
                    {
                        self.evidence(evidence);
                    }
                    if let Some(reports) = dossier
                        .get_mut("signal_reports")
                        .and_then(Value::as_array_mut)
                    {
                        for report in reports {
                            if let Some(evidence) = report.get_mut("evidence") {
                                self.evidence(evidence);
                            }
                        }
                    }
                }
            }
        }
        // Mixed-age snapshots have no single evidence time. Their existing
        // top-level stale remains null; individual observations carry flags.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn threshold_boundary_is_source_only_and_unknowns_never_become_fresh() {
        let policy = SourceAgePolicy::new(NonZeroU32::new(60).unwrap());
        for (age, status, expected) in [
            (Some(59), "known", json!(false)),
            (Some(60), "known", json!(false)),
            (Some(61), "known", json!(true)),
            (None, "unknown", Value::Null),
            (Some(0), "future_timestamp", Value::Null),
            (None, "known", Value::Null),
        ] {
            let observation = json!({"source_age_seconds":age,"source_age_status":status,
                "receipt_age_seconds":0,"receipt_age_status":"known"});
            assert_eq!(policy.stale(&observation), expected);
        }
        let mut inventory = json!({"stale":null,"materials":{"Raw":{"iron":9}},
            "category_status":{"Raw":{"complete":true,"source_age_seconds":61,"source_age_status":"known"},
                "Encoded":{"complete":false,"source_age_seconds":0,"source_age_status":"future_timestamp"}}});
        policy.inventory(&mut inventory);
        assert_eq!(inventory["category_status"]["Raw"]["stale"], true);
        assert_eq!(inventory["category_status"]["Raw"]["complete"], true);
        assert!(inventory["category_status"]["Encoded"]["stale"].is_null());
        assert_eq!(inventory["materials"]["Raw"]["iron"], 9);
        assert!(inventory["stale"].is_null());
    }
}
