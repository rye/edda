//! Explicit private-to-tool projections; upstream fields are never forwarded implicitly.
use crate::private_views;
use serde_json::{Value, json};
pub(crate) fn subset(value: &Value, keys: &[&str]) -> Value {
    let mut output = serde_json::Map::new();
    for &key in keys {
        if let Some(field) = value.get(key) {
            output.insert(key.into(), field.clone());
        }
    }
    Value::Object(output)
}

pub(crate) fn evidence(value: &Value) -> Value {
    let mut out = subset(
        value,
        &[
            "source",
            "event_kind",
            "sequence",
            "observed_at",
            "source_time_status",
        ],
    );
    if let Some(observation) = value.get("observation") {
        out["observation"] = private_views::observation(observation);
    }
    private_views::normalize_time(&mut out);
    out
}

pub(crate) fn body_view(value: &Value, system_address: Option<&str>) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    let mut out = subset(value, &["body_id", "body_name", "basis"]);
    out["identity"] = private_views::body_identity(system_address, value);
    if let Some(source) = value.get("evidence") {
        out["evidence"] = evidence(source);
    }
    if let Some(dossier) = value.get("dossier") {
        let mut detail = subset(dossier, &["body_id", "body_name"]);
        detail["identity"] = private_views::body_identity(system_address, dossier);
        if let Some(source) = dossier.get("name_evidence") {
            detail["name_evidence"] = if source.is_null() {
                Value::Null
            } else {
                evidence(source)
            };
        }
        detail["scan"] = dossier
            .get("scan")
            .filter(|scan| !scan.is_null())
            .map(|scan| {
                let mut scan_out = subset(
                    scan,
                    &[
                        "planet_class",
                        "star_type",
                        "landable",
                        "atmosphere_type",
                        "temperature_k",
                        "distance_from_arrival_ls",
                        "was_discovered",
                        "was_mapped",
                        "was_footfalled",
                    ],
                );
                if let Some(source) = scan.get("evidence") {
                    scan_out["evidence"] = evidence(source);
                }
                scan_out
            })
            .unwrap_or(Value::Null);
        detail["signal_reports"] = json!(
            dossier
                .get("signal_reports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(2)
                .map(|report| {
                    let mut out = subset(report, &["truncated"]);
                    if let Some(source) = report.get("evidence") {
                        out["evidence"] = evidence(source);
                    }
                    out["signals"] = match report.get("signals").and_then(Value::as_array) {
                        Some(signals) => {
                            if signals.len() > 128 {
                                out["truncated"] = json!(true);
                            }
                            json!(
                                signals
                                    .iter()
                                    .take(128)
                                    .map(|signal| subset(
                                        signal,
                                        &["canonical_type", "display_name", "category", "count"]
                                    ))
                                    .collect::<Vec<_>>()
                            )
                        }
                        None => Value::Null,
                    };
                    out
                })
                .collect::<Vec<_>>()
        );
        out["dossier"] = detail;
    }
    out
}

pub(crate) fn body_context_view(value: &Value) -> Value {
    let mut out = subset(
        value,
        &[
            "schema_version",
            "processed_through",
            "received_through",
            "transport_gap",
            "caveats",
            "identity_encoding",
            "receipt_evidence",
            "freshness_policy",
            "stale",
        ],
    );
    out["system"] = value
        .get("system")
        .filter(|system| !system.is_null())
        .map(|system| {
            let mut out = subset(system, &["system_address", "system_name"]);
            if let Some(source) = system.get("evidence") {
                out["evidence"] = evidence(source);
            }
            out
        })
        .unwrap_or(Value::Null);
    let system_address =
        private_views::decimal(value.get("system").and_then(|s| s.get("system_address")));
    for key in ["current_body", "last_scanned_body"] {
        out[key] = value
            .get(key)
            .map(|body| body_view(body, system_address.as_deref()))
            .unwrap_or(Value::Null);
    }
    out["selected_target"] = json!({"status":"unsupported", "reason":"journal body context does not establish current navigation selection"});
    if let Some(coverage) = value.get("journal_coverage") {
        out["journal_coverage"] = subset(
            coverage,
            &[
                "scope",
                "bodies_retained",
                "max_bodies",
                "truncated",
                "complete",
            ],
        );
    }
    if let Some(catalog) = value.get("public_catalog") {
        out["public_catalog"] = subset(catalog, &["status", "reason"]);
    }
    out["interpretation"] = json!(
        "Private journal observations with event provenance. Signal counts do not identify individual surface locations, deposits, materials, loot or a selected navigation target. Footfall flags are dated observations, not guarantees of an unvisited body or bonuses."
    );
    if out.get("stale").is_some() {
        out["stale"] = Value::Null;
    }
    private_views::freshness_policy(&mut out, value);
    out
}

pub(crate) fn commander_context_view(v: &Value) -> Value {
    let mut out = subset(
        v,
        &[
            "received_through",
            "processed_through",
            "transport_gap",
            "parser_version",
            "unknown_events",
            "malformed_events",
            "warnings",
            "schema_version",
            "location_confidence",
            "stale",
            "freshness_policy",
        ],
    );
    out["confirmed_location"] = v
        .get("confirmed_location")
        .map(|l| {
            if l.is_null() {
                Value::Null
            } else {
                let mut location = subset(
                    l,
                    &[
                        "system_name",
                        "system_address",
                        "star_pos_ly",
                        "observed_at",
                        "received_at_unix",
                        "sequence",
                        "source_time_status",
                    ],
                );
                if let Some(observation) = l.get("observation") {
                    location["observation"] = private_views::observation(observation);
                }
                private_views::normalize_time(&mut location);
                location
            }
        })
        .unwrap_or(Value::Null);
    if out.get("stale").is_some() {
        out["stale"] = out["confirmed_location"]
            .get("observation")
            .and_then(|observation| observation.get("stale"))
            .cloned()
            .unwrap_or(Value::Null);
    }
    private_views::freshness_policy(&mut out, v);
    out
}

pub(crate) fn opportunities_view(v: &Value) -> Value {
    let mut out = subset(
        v,
        &[
            "system_address",
            "rule_version",
            "processed_through",
            "transport_gap",
            "caveat",
        ],
    );
    let rows = v.get("opportunities").and_then(Value::as_array);
    out["opportunities"] = json!(
        rows.into_iter()
            .flatten()
            .take(100)
            .map(|o| subset(
                o,
                &[
                    "id",
                    "evidence_key",
                    "rule_version",
                    "system_address",
                    "body_id",
                    "body_name",
                    "biological_signals",
                    "was_mapped",
                    "footfall_status",
                    "reason_codes",
                    "observed_at",
                    "source_sequence",
                    "evidence_change_sequence",
                    "evidence_change_observed_at",
                    "landable_observed_at",
                    "biology_observed_at",
                    "footfall_observed_at",
                    "explanation"
                ]
            ))
            .collect::<Vec<_>>()
    );
    out["truncated"] = json!(rows.is_some_and(|r| r.len() > 100));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_context_keeps_departed_current_unknown_and_last_scan_historical() {
        let value = json!({
            "schema_version":1,
            "current_body":null,
            "last_scanned_body":{
                "body_id":7,"body_name":"Example 7","basis":"scanned",
                "evidence":{"source":"private_journal","event_kind":"Scan","sequence":5,"observed_at":null},
                "dossier":{"body_id":7,"body_name":"Example 7","scan":null,
                    "signal_reports":[{"evidence":{"source":"private_journal","event_kind":"FSSBodySignals","sequence":6,"observed_at":null},"signals":null,"truncated":false}],
                    "individual_locations":[{"loot":"unsupported"}]}
            },
            "selected_target":{"status":"unsupported"},
            "journal_coverage":{"complete":false},
            "public_catalog":{"status":"unavailable"}
        });
        let projected = body_context_view(&value);
        assert!(projected["current_body"].is_null());
        assert_eq!(projected["last_scanned_body"]["basis"], "scanned");
        assert!(projected["last_scanned_body"]["dossier"]["scan"].is_null());
        assert!(
            projected["last_scanned_body"]["dossier"]["signal_reports"][0]["signals"].is_null()
        );
        assert!(projected["last_scanned_body"]["evidence"]["observed_at"].is_null());
        assert_eq!(projected["selected_target"]["status"], "unsupported");
        assert!(!projected.to_string().contains("individual_locations"));
    }
}
