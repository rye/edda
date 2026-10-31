use edda_sources::{
    AdapterKind, ArtifactContext, DigestScope, EdsmPairContext, FailureReason, FailureStage,
    SourceCapabilities, SourceDigest, SourceFailureCode, read_edsm_pair,
};
use serde_json::{Value, json};
use std::io::Cursor;

fn observation(public: &Value, body: &Value) -> edda_domain::SystemObservation {
    read_edsm_pair(
        &mut Cursor::new(serde_json::to_vec(public).unwrap()),
        &mut Cursor::new(serde_json::to_vec(body).unwrap()),
        4096,
        &EdsmPairContext::default(),
    )
    .unwrap()
    .observation
}
#[test]
fn wrapper_dates_never_establish_coordinate_observation_time() {
    for public_date in [
        None,
        Some(Value::Null),
        Some(json!("2099-01-02T03:04:05Z")),
        Some(json!("unverified provider date")),
    ] {
        for body_date in [None, Some(Value::Null), Some(json!("2099-02-03T04:05:06Z"))] {
            let mut public = json!({"id64":7,"name":"s","coords":{"x":1,"y":2,"z":3}});
            let mut body = json!({"id64":7,"name":"s","bodies":[{"name":"s 1","bodyId":1,"updateTime":"2026-01-01T00:00:00Z"},{"name":"s 2","bodyId":2}]});
            if let Some(date) = &public_date {
                public["date"] = date.clone();
            }
            if let Some(date) = body_date {
                body["date"] = date;
            }
            let result = observation(&public, &body);
            assert_eq!(result.position_ly.unwrap().x, 1.0);
            assert!(result.observed_at.is_none());
            let bodies = result.bodies.unwrap();
            assert_eq!(
                bodies[0].observed_at.as_deref(),
                Some("2026-01-01T00:00:00Z")
            );
            assert!(bodies[1].observed_at.is_none());
        }
    }
    let caps = serde_json::to_value(SourceCapabilities::for_adapter(
        AdapterKind::EdsmSystemBodyPair,
    ))
    .unwrap();
    assert_eq!(caps["mapping_revision"], 5);
    assert_eq!(
        caps["source_time"],
        "edsm_coordinate_time_unknown_body_update_time_preserved_no_receipt_fallback"
    );
}
#[test]
fn coordinates_are_only_public_evidence_even_when_body_wrapper_conflicts() {
    let body = json!({"id64":7,"name":"s","coords":{"x":90,"y":80,"z":70},"bodies":[]});
    for position in [None, Some(Value::Null), Some(json!({"x":1,"y":2,"z":3}))] {
        let mut public = json!({"id64":7,"name":"s"});
        if let Some(point) = position {
            public["coords"] = point;
        }
        let result = observation(&public, &body);
        if public["coords"].is_null() {
            assert!(result.position_ly.is_none());
        } else {
            assert_eq!(result.position_ly.unwrap().x, 1.0);
        }
        assert!(result.observed_at.is_none());
    }
}
#[test]
fn malformed_wrapper_fields_report_the_correct_raw_role_without_values() {
    let context = EdsmPairContext {
        public_system: ArtifactContext {
            sha256: Some(SourceDigest::of(b"public artifact")),
        },
        bodies: ArtifactContext {
            sha256: Some(SourceDigest::of(b"body artifact")),
        },
    };
    for (public_error, field) in [(true, "date"), (false, "date"), (false, "coords")] {
        let mut public = json!({"id64":7,"name":"s","coords":{"x":1,"y":2,"z":3}});
        let mut body = json!({"id64":7,"name":"s","bodies":[]});
        let invalid = json!({"PRIVATE-FIELD-VALUE":"PRIVATE-PATH"});
        if public_error {
            public[field] = invalid;
        } else {
            body[field] = invalid;
        }
        let public = serde_json::to_vec(&public).unwrap();
        let body = serde_json::to_vec(&body).unwrap();
        let error = read_edsm_pair(
            &mut Cursor::new(&public),
            &mut Cursor::new(&body),
            4096,
            &context,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, SourceFailureCode::InvalidRecord);
        assert_eq!(error.reason, FailureReason::InvalidValues);
        assert_eq!(
            error.stage,
            if public_error {
                FailureStage::PublicSystem
            } else {
                FailureStage::BodyResponse
            }
        );
        assert_eq!(
            error.artifact_sha256,
            if public_error {
                context.public_system.sha256.clone()
            } else {
                context.bodies.sha256.clone()
            }
        );
        assert_eq!(
            error.record_sha256,
            Some(SourceDigest::of(if public_error { &public } else { &body }))
        );
        assert_eq!(error.record_digest_scope, Some(DigestScope::CompleteRecord));
        assert!(!format!("{error} {error:?}").contains("PRIVATE"));
    }
    for date in [json!(false), json!(17), json!([])] {
        let public = json!({"id64":7,"name":"s","date":date});
        let body = json!({"id64":7,"name":"s","bodies":[]});
        let error = read_edsm_pair(
            &mut Cursor::new(serde_json::to_vec(&public).unwrap()),
            &mut Cursor::new(serde_json::to_vec(&body).unwrap()),
            4096,
            &context,
        )
        .err()
        .unwrap();
        assert_eq!(error.stage, FailureStage::PublicSystem);
    }
}
