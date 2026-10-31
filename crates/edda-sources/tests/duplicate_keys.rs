use edda_sources::{
    ArtifactContext, DigestScope, EdsmPairContext, FailureReason, FailureStage,
    MAX_KEYS_PER_OBJECT, MAX_KEYS_PER_RECORD, SourceDigest, SourceFailure, SourceFailureCode,
    StreamFailure, edsm_system, read_edsm_pair, stream_spansh_checked,
};
use serde_json::{Value, json};
use std::io::Cursor;

fn spansh(raw: &[u8], limit: usize) -> Result<Vec<Value>, SourceFailure> {
    let mut rows = Vec::new();
    match stream_spansh_checked(
        &mut Cursor::new(raw),
        limit,
        &ArtifactContext::default(),
        |row| {
            rows.push(serde_json::to_value(row).unwrap());
            Ok::<_, ()>(())
        },
    ) {
        Ok(_) => Ok(rows),
        Err(StreamFailure::Source(error)) => Err(error),
        Err(StreamFailure::Consumer { .. }) => panic!("not a source failure"),
    }
}
#[test]
fn malformed_or_conflicting_values_cannot_hide_behind_duplicate_decoded_keys() {
    for record in [
        r#"{"name":"s","id64":-1,"id64":7}"#,
        r#"{"name":"s","id64":7,"\u0069d64":8}"#,
        r#"{"name":"s","bodies":[{"name":"s 1","materials":{"Polonium":101,"Polonium":1.1}}]}"#,
        r#"{"name":"s","future":{"PRIVATE-SENSITIVE-KEY":1,"PRIVATE-SENSITIVE-KEY":2}}"#,
        r#"{"name":"s","future":{"é":1,"\u00e9":2}}"#,
        r#"{"name":"s","future":{"a\\b":1,"a\u005cb":2}}"#,
        r#"{"name":"s","future":{"a\"b":1,"a\u0022b":2}}"#,
    ] {
        let raw = format!("[{record}]");
        let error = spansh(raw.as_bytes(), 4096).unwrap_err();
        assert_eq!(error.code, SourceFailureCode::InvalidRecord);
        assert_eq!(error.reason, FailureReason::DuplicateObjectKey);
        assert_eq!(
            error.record_sha256,
            Some(SourceDigest::of(record.as_bytes()))
        );
        assert_eq!(error.record_digest_scope, Some(DigestScope::CompleteRecord));
        assert_eq!(error.record_ordinal, Some(1));
        assert!(!format!("{error} {error:?}").contains("PRIVATE-SENSITIVE-KEY"));
    }
}
#[test]
fn each_edsm_raw_response_retains_its_own_failure_role_and_digest() {
    let valid = br#"{"name":"s","id64":7,"bodies":[]}"#;
    let invalid = br#"{"name":"s","id64":-1,"id64":7,"bodies":[]}"#;
    let context = EdsmPairContext {
        public_system: ArtifactContext {
            sha256: Some(SourceDigest::of(b"public artifact")),
        },
        bodies: ArtifactContext {
            sha256: Some(SourceDigest::of(b"body artifact")),
        },
    };
    for public_error in [true, false] {
        let mut public = Cursor::new(if public_error {
            invalid.as_slice()
        } else {
            valid.as_slice()
        });
        let mut body = Cursor::new(if public_error {
            valid.as_slice()
        } else {
            invalid.as_slice()
        });
        let error = read_edsm_pair(&mut public, &mut body, 4096, &context)
            .err()
            .unwrap();
        assert_eq!(
            error.stage,
            if public_error {
                FailureStage::PublicSystem
            } else {
                FailureStage::BodyResponse
            }
        );
        assert_eq!(error.reason, FailureReason::DuplicateObjectKey);
        assert_eq!(
            error.artifact_sha256,
            if public_error {
                context.public_system.sha256.clone()
            } else {
                context.bodies.sha256.clone()
            }
        );
        assert_eq!(error.record_sha256, Some(SourceDigest::of(invalid)));
        if public_error {
            assert_eq!(body.position(), 0);
        }
    }
}
#[test]
fn valid_escaped_strings_siblings_and_unsigned_values_keep_exact_output() {
    let public=br#"{"id64":18446744073709551615,"id":7,"name":"s","coords":{"x":-1,"y":2,"z":3},"future":[{"same":1},{"same":2}],"text":"escaped \\\"quote\" : [ { } ]"}"#;
    let body=br#"{"id64":18446744073709551615,"id":7,"name":"s","bodies":[{"name":"s 1","materials":{"Polonium":1.1}},{"name":"s 2","materials":{"Polonium":2.2}}]}"#;
    let raw = read_edsm_pair(
        &mut Cursor::new(public),
        &mut Cursor::new(body),
        4096,
        &EdsmPairContext::default(),
    )
    .unwrap();
    let legacy = edsm_system(
        &serde_json::from_slice(public).unwrap(),
        &serde_json::from_slice(body).unwrap(),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_vec(&raw.observation).unwrap(),
        serde_json::to_vec(&legacy).unwrap()
    );
    assert_eq!(raw.observation.system_address.unwrap().get(), u64::MAX);
    let rows=spansh(br#"[{"name":"s","id64":18446744073709551615,"bodies":[],"future":[{"x":1},{"x":2}],"quoted":"\\\" : [{\"x\":0}] \\\\"}]"#,4096).unwrap();
    assert_eq!(serde_json::to_vec(&rows).unwrap(),br#"[{"bodies":[],"name":"s","observed_at":null,"position_ly":null,"provider":"spansh","system_address":"18446744073709551615"}]"#);
    for raw in [
        br#"[{"name":"s","extra":"unterminated}]"#.as_slice(),
        br#"[{"name":"s","extra":"bad\q"}]"#,
        br#"[{"name":"s","extra":{"x" 1}}]"#,
        br#"[{"name":"s","extra":{"x":1} "y":2}]"#,
    ] {
        assert!(spansh(raw, 4096).is_err());
    }
}
#[test]
fn duplicate_record_stops_before_callback_or_any_later_record() {
    let first = r#"{"name":"one"}"#;
    let second = r#"{"name":"two","id64":1,"id64":2}"#;
    let raw = format!("[{first},{second},{{\"name\":\"never\"}}]");
    let mut input = Cursor::new(raw.as_bytes());
    let mut called = 0;
    let error = stream_spansh_checked(&mut input, 4096, &ArtifactContext::default(), |_| {
        called += 1;
        Ok::<_, ()>(())
    })
    .unwrap_err();
    let StreamFailure::Source(error) = error else {
        panic!("not source fault")
    };
    assert_eq!(called, 1);
    assert_eq!(error.record_ordinal, Some(2));
    assert_eq!(
        input.position(),
        (1 + first.len() + 1 + second.len()) as u64
    );
    assert_eq!(
        error.record_sha256,
        Some(SourceDigest::of(second.as_bytes()))
    );
}
#[test]
fn object_and_aggregate_key_budgets_are_enforced_inside_the_raw_byte_budget() {
    let object = (0..MAX_KEYS_PER_OBJECT)
        .map(|i| format!("\"k{i}\":0"))
        .collect::<Vec<_>>()
        .join(",");
    // The root name itself is a key; exactly the object bound remains valid.
    let valid = format!("[{{\"name\":\"s\",\"extra\":{{{object}}}}}]");
    assert!(spansh(valid.as_bytes(), valid.len()).is_ok());
    let invalid = format!("[{{\"name\":\"s\",\"extra\":{{{object},\"one-more\":0}}}}]");
    let error = spansh(invalid.as_bytes(), invalid.len()).unwrap_err();
    assert_eq!(
        (error.code, error.reason),
        (
            SourceFailureCode::OversizedRecord,
            FailureReason::ObjectKeyLimit
        )
    );
    let groups = MAX_KEYS_PER_RECORD / MAX_KEYS_PER_OBJECT + 1;
    let raw = format!(
        "[{{\"name\":\"s\",\"extra\":[{}]}}]",
        std::iter::repeat_n(format!("{{{object}}}"), groups)
            .collect::<Vec<_>>()
            .join(",")
    );
    assert!(raw.len() < edda_sources::MAX_RECORD_BYTES);
    let error = spansh(raw.as_bytes(), raw.len()).unwrap_err();
    assert_eq!(
        (error.code, error.reason),
        (
            SourceFailureCode::OversizedRecord,
            FailureReason::ObjectKeyLimit
        )
    );
    assert!(serde_json::to_vec(&error).unwrap().len() < 2048);
    // A quoted fake object never creates keys or containers.
    assert!(
        spansh(
            serde_json::to_vec(&json!([{"name":"s","extra":"{\"x\":0,\"x\":1}"}]))
                .unwrap()
                .as_slice(),
            4096
        )
        .is_ok()
    );
}
