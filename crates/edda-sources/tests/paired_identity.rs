use edda_sources::{
    ArtifactContext, DigestScope, EdsmPairContext, FailureReason, FailureStage, SourceDigest,
    SourceFailureCode, edsm_system_checked, read_edsm_pair,
};
use serde_json::{Value, json};
use std::io::Cursor;

fn pair() -> (Value, Value) {
    (
        json!({"id64":42,"id":7,"name":"Synthetic pair","coords":{"x":-1,"y":2,"z":3}}),
        json!({"id64":42,"id":7,"name":"Synthetic pair","bodies":[]}),
    )
}

#[test]
fn every_supplied_provider_identity_must_validate_and_agree_even_with_matching_game_address() {
    let (public, body) = pair();
    for malformed in [
        json!([]),
        json!({}),
        json!(true),
        json!(-1),
        json!(7.5),
        json!("private-invalid-id"),
    ] {
        let mut public = public.clone();
        public["id"] = malformed;
        let result = edsm_system_checked(&public, &body, &ArtifactContext::default());
        assert!(
            result.is_err(),
            "malformed supplied provider ID was ignored"
        );
    }
}

#[test]
fn matching_game_address_does_not_hide_conflicting_provider_identity() {
    let (public, body) = pair();
    let mut conflict = body;
    conflict["id"] = json!(8);
    let failure = edsm_system_checked(&public, &conflict, &ArtifactContext::default()).unwrap_err();
    assert_eq!(failure.code, SourceFailureCode::InvalidRecord);
    assert_eq!(failure.stage, FailureStage::PairedIdentity);
}

#[test]
fn every_supplied_identity_field_reports_its_wrapper_without_exposing_values() {
    for public_role in [true, false] {
        for key in ["id", "id64"] {
            for invalid in [
                json!([]),
                json!({}),
                json!(true),
                json!(-1),
                json!(7.5),
                json!("18446744073709551616"),
                json!("PRIVATE /source/path secret"),
            ] {
                let (mut public, mut body) = pair();
                if public_role {
                    public[key] = invalid;
                } else {
                    body[key] = invalid;
                }
                let public = serde_json::to_vec(&public).unwrap();
                let body = serde_json::to_vec(&body).unwrap();
                let context = EdsmPairContext {
                    public_system: ArtifactContext {
                        sha256: Some(SourceDigest::parse(&"a".repeat(64)).unwrap()),
                    },
                    bodies: ArtifactContext {
                        sha256: Some(SourceDigest::parse(&"b".repeat(64)).unwrap()),
                    },
                };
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
                    if public_role {
                        FailureStage::PublicSystem
                    } else {
                        FailureStage::BodyResponse
                    }
                );
                assert_eq!(
                    error.artifact_sha256,
                    if public_role {
                        context.public_system.sha256
                    } else {
                        context.bodies.sha256
                    }
                );
                assert_eq!(
                    error.record_sha256,
                    Some(SourceDigest::of(if public_role { &public } else { &body }))
                );
                assert_eq!(error.record_digest_scope, Some(DigestScope::CompleteRecord));
                let encoded = serde_json::to_string(&error).unwrap();
                assert!(
                    encoded.len() < 1024
                        && !encoded.contains("PRIVATE")
                        && !encoded.contains("/source/path")
                );
            }
        }
    }
}

#[test]
fn valid_missing_and_null_identity_fallbacks_preserve_projection_and_unknowns() {
    for (public_address, body_address, public_id, body_id, address, provider) in [
        (
            json!(42),
            json!(42),
            Value::Null,
            Value::Null,
            Some(42),
            None,
        ),
        (json!(42), json!(42), json!(7), Value::Null, Some(42), None),
        (
            json!(42),
            json!(42),
            Value::Null,
            json!(7),
            Some(42),
            Some("7"),
        ),
        (
            json!(42),
            Value::Null,
            json!(7),
            json!(7),
            Some(42),
            Some("7"),
        ),
        (
            Value::Null,
            json!(42),
            json!(7),
            json!(7),
            Some(42),
            Some("7"),
        ),
        (
            Value::Null,
            Value::Null,
            json!(7),
            json!(7),
            None,
            Some("7"),
        ),
    ] {
        for remove_nulls in [false, true] {
            let (mut public, mut body) = pair();
            public["id64"] = public_address.clone();
            public["id"] = public_id.clone();
            body["id64"] = body_address.clone();
            body["id"] = body_id.clone();
            if remove_nulls {
                for wrapper in [&mut public, &mut body] {
                    for key in ["id", "id64"] {
                        if wrapper[key].is_null() {
                            wrapper.as_object_mut().unwrap().remove(key);
                        }
                    }
                }
            }
            let output = edsm_system_checked(&public, &body, &ArtifactContext::default()).unwrap();
            assert_eq!(output.system_address.map(|v| v.get()), address);
            assert_eq!(output.provider_id.as_deref(), provider);
            assert_eq!(output.position_ly.unwrap().x, -1.0);
            assert_eq!(output.bodies.unwrap().len(), 0);
            assert!(output.observed_at.is_none());
        }
    }
    let (mut public, mut body) = pair();
    public["id64"] = json!(u64::MAX);
    body["id64"] = json!(u64::MAX.to_string());
    body["id"] = json!("7");
    body["bodies"] = json!([{"bodyId":1,"name":"Synthetic pair 1","distanceToArrival":42.5}]);
    let output = edsm_system_checked(&public, &body, &ArtifactContext::default()).unwrap();
    assert_eq!(output.system_address.unwrap().get(), u64::MAX);
    let body = &output.bodies.unwrap()[0];
    assert_eq!(body.arrival_distance_ls.unwrap().get(), 42.5);
    assert!(body.landable.is_none() && body.parents.is_none() && body.material_percent.is_none());
}

#[test]
fn names_never_replace_a_shared_identity_and_every_shared_identity_must_agree() {
    let (public, body) = pair();
    let mut other = body.clone();
    other["id64"] = json!(43);
    assert_eq!(
        edsm_system_checked(&public, &other, &ArtifactContext::default())
            .unwrap_err()
            .reason,
        FailureReason::IdentityMismatch
    );
    let mut no_common = body;
    no_common.as_object_mut().unwrap().remove("id64");
    let mut public = public;
    public.as_object_mut().unwrap().remove("id");
    assert!(edsm_system_checked(&public, &no_common, &ArtifactContext::default()).is_err());
}
