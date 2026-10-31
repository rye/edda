//! Explicit allowlists for additional private read-model fields.
use super::subset;
use serde_json::Value;

pub(super) fn normalize_time(value: &mut Value) {
    let source = value.get("observed_at");
    let valid = source
        .and_then(Value::as_str)
        .is_some_and(|s| s.len() <= 128 && chrono::DateTime::parse_from_rfc3339(s).is_ok());
    let status = if valid {
        "reported"
    } else if source.is_none_or(Value::is_null)
        && value.get("source_time_status").and_then(Value::as_str) != Some("invalid")
    {
        "unknown"
    } else {
        "invalid"
    };
    if !valid {
        value["observed_at"] = Value::Null;
        if value.get("source_age_seconds").is_some() {
            value["source_age_seconds"] = Value::Null;
        }
        if value.get("source_age_status").is_some() {
            value["source_age_status"] = serde_json::json!("unknown");
        }
        if value.get("stale").is_some() {
            value["stale"] = Value::Null;
        }
    }
    value["source_time_status"] = serde_json::json!(status);
}

pub(super) fn freshness_policy(out: &mut Value, source: &Value) {
    if let Some(policy) = source.get("freshness_policy") {
        out["freshness_policy"] = match (
            policy.get("version").and_then(Value::as_u64),
            policy.get("basis").and_then(Value::as_str),
            policy.get("max_age_seconds").and_then(Value::as_u64),
        ) {
            (Some(1), Some("source_observation_age"), Some(maximum))
                if (1..=u64::from(u32::MAX)).contains(&maximum) =>
            {
                serde_json::json!({"version":1,"basis":"source_observation_age","max_age_seconds":maximum})
            }
            _ => Value::Null,
        };
    }
    if out.get("freshness_policy").is_none_or(Value::is_null) {
        clear_staleness(out);
    }
}
fn clear_staleness(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if let Some(stale) = fields.get_mut("stale") {
                *stale = Value::Null;
            }
            for value in fields.values_mut() {
                clear_staleness(value);
            }
        }
        Value::Array(values) => {
            for value in values {
                clear_staleness(value);
            }
        }
        _ => {}
    }
}
pub(super) fn decimal(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Number(n) => n.as_u64().map(|n| n.to_string()),
        Value::String(s) if s.len() <= 20 => s.parse::<u64>().ok().map(|n| n.to_string()),
        _ => None,
    }
}
pub(super) fn body_identity(system: Option<&str>, value: &Value) -> Value {
    match (system, decimal(value.get("body_id"))) {
        (Some(system), Some(body)) => {
            serde_json::json!({"version":1,"system_address":system,"body_id":body})
        }
        _ => Value::Null,
    }
}

pub(super) fn observation(value: &Value) -> Value {
    let mut out = subset(
        value,
        &[
            "version",
            "source",
            "event_kind",
            "sequence",
            "observed_at",
            "source_time_status",
            "source_age_seconds",
            "source_age_status",
            "received_at_unix",
            "receipt_age_seconds",
            "receipt_age_status",
            "stale",
        ],
    );
    normalize_time(&mut out);
    out
}

pub(super) fn inventory(value: &Value) -> Value {
    let mut out = subset(
        value,
        &[
            "schema_version",
            "materials",
            "category_complete",
            "observed_at",
            "observed_at_scope",
            "transport_gap",
            "warnings",
            "processed_through",
            "received_through",
            "freshness_policy",
            "stale",
            "interpretation",
        ],
    );
    if let Some(status) = value.get("category_status") {
        let mut categories = serde_json::Map::new();
        for category in ["Raw", "Manufactured", "Encoded"] {
            if let Some(status) = status.get(category) {
                let mut safe = subset(
                    status,
                    &[
                        "complete",
                        "confidence",
                        "source_age_seconds",
                        "source_age_status",
                        "receipt_age_seconds",
                        "receipt_age_status",
                        "stale",
                    ],
                );
                safe["evidence"] = status
                    .get("evidence")
                    .filter(|e| !e.is_null())
                    .map(|e| {
                        subset(
                            e,
                            &[
                                "version",
                                "source",
                                "event_kind",
                                "sequence",
                                "observed_at",
                                "received_at_unix",
                            ],
                        )
                    })
                    .unwrap_or(Value::Null);
                categories.insert(category.into(), safe);
            }
        }
        out["category_status"] = Value::Object(categories);
    }
    if out.get("stale").is_some() {
        out["stale"] = Value::Null;
    }
    freshness_policy(&mut out, value);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsupported_or_missing_policy_cannot_preserve_asserted_freshness() {
        for policy in [
            Value::Null,
            serde_json::json!({"version":2,"basis":"source_observation_age","max_age_seconds":60}),
            serde_json::json!({"version":1,"basis":"source_observation_age","max_age_seconds":0}),
        ] {
            let mut out = serde_json::json!({"freshness_policy":policy,"stale":false,
                "category_status":{"Raw":{"stale":true,"source_age_seconds":100}}});
            let source = out.clone();
            freshness_policy(&mut out, &source);
            assert!(out["stale"].is_null() && out["category_status"]["Raw"]["stale"].is_null());
            assert_eq!(out["category_status"]["Raw"]["source_age_seconds"], 100);
        }
        let mut legacy = serde_json::json!({"stale":false});
        freshness_policy(&mut legacy, &serde_json::json!({}));
        assert!(legacy["stale"].is_null());
        assert!(legacy.get("freshness_policy").is_none());
    }
}
