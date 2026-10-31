use edda_sources::{
    AdapterKind, ArtifactContext, DigestScope, EdsmPairContext, FailureReason, FailureStage,
    InputScope, SafeIoKind, SourceCapabilities, SourceDigest, SourceFailure, SourceFailureCode,
    StreamFailure, normalizer_revision, read_edsm_pair, stream_spansh_checked,
};
use serde_json::{Value, json};
use std::io::{self, Cursor, Read};

const SPANSH: &[u8] = include_bytes!("fixtures/spansh-array.json");
const SYSTEM: &[u8] = include_bytes!("fixtures/edsm-system.json");
const BODIES: &[u8] = include_bytes!("fixtures/edsm-bodies.json");

fn source_error(raw: &[u8], max: usize) -> SourceFailure {
    let error = stream_spansh_checked(
        &mut Cursor::new(raw),
        max,
        &ArtifactContext::default(),
        |_| Ok::<_, ()>(()),
    )
    .unwrap_err();
    match error {
        StreamFailure::Source(error) => error,
        StreamFailure::Consumer { .. } => panic!("source fault became consumer fault"),
    }
}

#[test]
fn pinned_synthetic_shapes_preserve_identity_unknown_empty_units_and_source_times() {
    let mut rows = vec![];
    stream_spansh_checked(
        &mut Cursor::new(SPANSH),
        4096,
        &ArtifactContext::default(),
        |row| {
            rows.push(serde_json::to_value(row).unwrap());
            Ok::<_, ()>(())
        },
    )
    .unwrap();
    assert_eq!(rows[0]["system_address"], u64::MAX.to_string());
    assert_eq!(rows[0]["bodies"][0]["material_percent"]["polonium"], 1.1);
    assert_eq!(rows[0]["bodies"][0]["surface_temperature_k"], 150.5);
    assert_eq!(rows[0]["observed_at"], "2026-01-02T03:04:05Z");
    assert_eq!(rows[0]["bodies"][0]["observed_at"], "2026-01-01T00:00:00Z");
    assert!(rows[0]["bodies"][0]["arrival_distance_ls"].is_null());
    assert!(rows[1]["bodies"].is_null());
    assert_eq!(rows[2]["bodies"], json!([]));
    assert!(rows[1]["position_ly"].is_null());
    assert!(rows[1]["observed_at"].is_null());
    let pair = read_edsm_pair(
        &mut Cursor::new(SYSTEM),
        &mut Cursor::new(BODIES),
        4096,
        &EdsmPairContext::default(),
    )
    .unwrap();
    let row = serde_json::to_value(pair.observation).unwrap();
    assert_eq!(row["bodies"][0]["arrival_distance_ls"], 1234.5);
    assert_eq!(row["position_ly"], rows[0]["position_ly"]);
    assert_eq!(pair.public_system_json_sha256, SourceDigest::of(SYSTEM));
    assert_eq!(pair.bodies_json_sha256, SourceDigest::of(BODIES));
    assert_eq!(normalizer_revision(AdapterKind::SpanshSystemArray), Some(4));
    assert_eq!(
        normalizer_revision(AdapterKind::EdsmSystemBodyPair),
        Some(5)
    );
}

#[test]
fn declarations_never_promote_unclassified_window_or_point_inputs_to_baselines() {
    for kind in [
        AdapterKind::SpanshSystemArray,
        AdapterKind::EdsmSystemBodyPair,
        AdapterKind::Unknown,
    ] {
        let capability = SourceCapabilities::for_adapter(kind);
        assert_eq!(capability.adapter(), kind);
        assert!(!capability.certifies_complete_baseline());
        let raw = serde_json::to_vec(&capability).unwrap();
        assert!(raw.len() < 4096);
        let value: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(value["contract_version"], 2);
        assert_eq!(value["complete_baseline"], "not_established");
        assert_eq!(value["deletion_guarantee"], "not_established");
        assert_eq!(
            value["terms_evidence"],
            "not_verified_no_redistribution_grant"
        );
        if kind == AdapterKind::Unknown {
            assert_eq!(value["supported"], false);
            assert_eq!(value["fields"], json!([]));
            assert!(value["mapping_revision"].is_null());
            assert!(value["raw_object_policy"].is_null());
        } else {
            assert_eq!(
                value["raw_object_policy"]["duplicate_decoded_names_rejected"],
                true
            );
            assert_eq!(
                value["raw_object_policy"]["max_keys_per_object"],
                edda_sources::MAX_KEYS_PER_OBJECT
            );
            assert_eq!(
                value["raw_object_policy"]["max_keys_per_record"],
                edda_sources::MAX_KEYS_PER_RECORD
            );
        }
    }
    assert_eq!(
        SourceCapabilities::for_adapter(AdapterKind::SpanshSystemArray).input_scope(),
        InputScope::UnclassifiedArtifact
    );
    assert_eq!(
        SourceCapabilities::for_adapter(AdapterKind::EdsmSystemBodyPair).input_scope(),
        InputScope::PointObservations
    );
}

#[test]
fn corrupt_frames_fail_at_first_record_without_resynchronizing_or_skipping() {
    for (raw, code, reason) in [
        (
            b"{}".as_slice(),
            SourceFailureCode::UnsupportedSchema,
            FailureReason::UnsupportedFraming,
        ),
        (
            b"[{\"name\":\"s\"]}]",
            SourceFailureCode::InvalidRecord,
            FailureReason::MismatchedDelimiter,
        ),
        (
            b"[{\"name\":\"s\",}]",
            SourceFailureCode::InvalidRecord,
            FailureReason::InvalidJson,
        ),
        (
            b"[{\"name\":\"s\"} {\"name\":\"t\"}]",
            SourceFailureCode::InvalidRecord,
            FailureReason::MissingSeparator,
        ),
        (
            b"[{\"name\":\"s\"},]",
            SourceFailureCode::InvalidRecord,
            FailureReason::MissingObject,
        ),
        (
            b"[{\"name\":\"s\"}]{}",
            SourceFailureCode::InvalidRecord,
            FailureReason::TrailingContent,
        ),
        (
            b"[{\"name\":\"s\"}",
            SourceFailureCode::TruncatedStream,
            FailureReason::UnexpectedEof,
        ),
        (
            b"[{\"name\":\"s",
            SourceFailureCode::TruncatedStream,
            FailureReason::UnexpectedEof,
        ),
        (
            b"",
            SourceFailureCode::TruncatedStream,
            FailureReason::UnexpectedEof,
        ),
    ] {
        let error = source_error(raw, 4096);
        assert_eq!(error.code, code, "{raw:?}");
        assert_eq!(error.reason, reason, "{raw:?}");
    }
    let mut count = 0;
    let error = stream_spansh_checked(
        &mut Cursor::new(br#"[{"name":"ok"},{"name":false},{"name":"never"}]"#),
        4096,
        &ArtifactContext::default(),
        |_| {
            count += 1;
            Ok::<_, ()>(())
        },
    )
    .unwrap_err();
    assert_eq!(count, 1);
    assert!(matches!(
        error,
        StreamFailure::Source(SourceFailure {
            record_ordinal: Some(2),
            code: SourceFailureCode::InvalidRecord,
            ..
        })
    ));
}

#[test]
fn malformed_known_fields_fail_and_safe_diagnostics_have_only_bounded_context() {
    let secret = "PRIVATE-PROVIDER-VALUE-/home/sensitive";
    let record =
        serde_json::to_vec(&json!({"name":secret,"coords":{"x":secret,"y":0,"z":0}})).unwrap();
    let mut raw = vec![b'['];
    raw.extend_from_slice(&record);
    raw.push(b']');
    let artifact = SourceDigest::of(b"immutable-compressed-artifact");
    let error = stream_spansh_checked(
        &mut Cursor::new(&raw),
        4096,
        &ArtifactContext {
            sha256: Some(artifact.clone()),
        },
        |_| Ok::<_, ()>(()),
    )
    .unwrap_err();
    let StreamFailure::Source(error) = error else {
        panic!("not source fault")
    };
    assert_eq!(error.artifact_sha256, Some(artifact));
    assert_eq!(error.record_sha256, Some(SourceDigest::of(&record)));
    assert_eq!(error.record_digest_scope, Some(DigestScope::CompleteRecord));
    assert_eq!(error.record_ordinal, Some(1));
    assert_eq!(error.decoded_byte_offset, Some(record.len() as u64 + 1));
    let rendered = error.to_string();
    assert!(rendered.len() < 2048 && !rendered.contains(secret));
    assert!(!format!("{error:?}").contains(secret));
    for field in [
        json!({"bodies":{}}),
        json!({"bodies":[{"name":"p","distanceToArrival":"100"}]}),
        json!({"bodies":[{"name":"p","materials":{"Polonium":1,"polonium":2}}]}),
        json!({"id64":-1}),
    ] {
        let mut row = json!({"name":"s"});
        row.as_object_mut()
            .unwrap()
            .extend(field.as_object().unwrap().clone());
        assert_eq!(
            source_error(&serde_json::to_vec(&json!([row])).unwrap(), 4096).code,
            SourceFailureCode::InvalidRecord
        );
    }
    assert!(SourceDigest::parse(secret).is_err());
    assert_eq!(
        SourceDigest::of(b"abc").as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(SourceDigest::parse(&"a".repeat(65)).is_err());
    assert_eq!(
        SourceDigest::parse(&"A".repeat(64)).unwrap().as_str(),
        "a".repeat(64)
    );
}

#[test]
fn record_and_nesting_budgets_are_finite() {
    let raw = br#"[{"name":"long"}]"#;
    let error = source_error(raw, 8);
    assert_eq!(error.code, SourceFailureCode::OversizedRecord);
    assert_eq!(error.record_sha256, Some(SourceDigest::of(&raw[1..9])));
    assert_eq!(
        error.record_digest_scope,
        Some(DigestScope::ConsumedRecordPrefix)
    );
    assert_eq!(source_error(raw, 0).reason, FailureReason::InvalidLimits);
    assert_eq!(
        source_error(raw, edda_sources::MAX_RECORD_BYTES + 1).reason,
        FailureReason::InvalidLimits
    );
    let nested = format!(
        "[{{\"name\":\"s\",\"extra\":{}0{}}}]",
        "[".repeat(129),
        "]".repeat(129)
    );
    assert_eq!(
        source_error(nested.as_bytes(), 4096).reason,
        FailureReason::ExcessiveNesting
    );
}

struct FaultReader {
    before: Cursor<Vec<u8>>,
    kind: io::ErrorKind,
}
impl Read for FaultReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.before.position() < (self.before.get_ref().len() as u64) {
            return self.before.read(out);
        }
        Err(io::Error::new(
            self.kind,
            "SECRET private I/O exception /path",
        ))
    }
}
#[test]
fn decoder_or_io_faults_never_become_successful_eof() {
    for (kind, code) in [
        (
            io::ErrorKind::UnexpectedEof,
            SourceFailureCode::TruncatedStream,
        ),
        (io::ErrorKind::InvalidData, SourceFailureCode::Io),
        (io::ErrorKind::PermissionDenied, SourceFailureCode::Io),
    ] {
        let mut reader = FaultReader {
            before: Cursor::new(b"[]".to_vec()),
            kind,
        };
        let error = stream_spansh_checked(&mut reader, 4096, &ArtifactContext::default(), |_| {
            Ok::<_, ()>(())
        })
        .unwrap_err();
        let StreamFailure::Source(error) = error else {
            panic!("not source")
        };
        assert_eq!(error.code, code);
        assert_eq!(error.io_kind, Some(SafeIoKind::from(kind)));
        assert!(!error.to_string().contains("SECRET"));
    }
}

#[test]
fn consumer_failure_preserves_value_and_backpressure_without_source_misclassification() {
    struct ConsumerError(&'static str);
    let raw = br#"[{"name":"one"},{"name":"two"}]"#;
    let mut reader = Cursor::new(raw);
    let error = stream_spansh_checked(&mut reader, 4096, &ArtifactContext::default(), |_| {
        Err(ConsumerError("SECRET write failed"))
    })
    .unwrap_err();
    assert!(!error.to_string().contains("SECRET"));
    assert!(!format!("{error:?}").contains("SECRET"));
    assert_eq!(reader.position(), 15);
    match error {
        StreamFailure::Consumer {
            record_ordinal: 1,
            decoded_byte_offset: 15,
            error,
        } => assert_eq!(error.0, "SECRET write failed"),
        _ => panic!("consumer failure was lost"),
    }
}

#[test]
fn paired_reader_bounds_both_inputs_and_attributes_failures_to_the_correct_role() {
    let context = EdsmPairContext {
        public_system: ArtifactContext {
            sha256: Some(SourceDigest::of(b"system artifact")),
        },
        bodies: ArtifactContext {
            sha256: Some(SourceDigest::of(b"body artifact")),
        },
    };
    let error = read_edsm_pair(
        &mut Cursor::new(SYSTEM),
        &mut Cursor::new(BODIES),
        8,
        &context,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, SourceFailureCode::OversizedRecord);
    assert_eq!(error.stage, FailureStage::PublicSystem);
    assert_eq!(error.artifact_sha256, context.public_system.sha256);
    let mut body = Cursor::new(
        serde_json::to_vec(&json!({"name":"s","id64":1,"extra":"x".repeat(100)})).unwrap(),
    );
    let error = read_edsm_pair(
        &mut Cursor::new(br#"{"name":"s","id64":1}"#),
        &mut body,
        64,
        &context,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, SourceFailureCode::OversizedRecord);
    assert_eq!(error.stage, FailureStage::BodyResponse);
    assert_eq!(
        body.position(),
        65,
        "reader consumed beyond the bounded prefix"
    );
    assert_eq!(error.artifact_sha256, context.bodies.sha256);
    let mut body = FaultReader {
        before: Cursor::new(b"{\"name\":".to_vec()),
        kind: io::ErrorKind::InvalidData,
    };
    let error = read_edsm_pair(&mut Cursor::new(SYSTEM), &mut body, 4096, &context)
        .err()
        .unwrap();
    assert_eq!(error.code, SourceFailureCode::Io);
    assert_eq!(error.io_kind, Some(SafeIoKind::InvalidData));
    assert_eq!(error.stage, FailureStage::BodyResponse);
    assert!(!error.to_string().contains("SECRET"));
    let error = read_edsm_pair(
        &mut Cursor::new(SYSTEM),
        &mut Cursor::new(br#"{"name":"Synthetic Contract","id64":4}"#),
        4096,
        &context,
    )
    .err()
    .unwrap();
    assert_eq!(error.reason, FailureReason::IdentityMismatch);
    assert_eq!(error.artifact_sha256, context.bodies.sha256);
    let mut untouched = Cursor::new(BODIES);
    let error = read_edsm_pair(&mut Cursor::new(b"[]"), &mut untouched, 4096, &context)
        .err()
        .unwrap();
    assert_eq!(error.code, SourceFailureCode::UnsupportedSchema);
    assert_eq!(untouched.position(), 0);
    let error = read_edsm_pair(
        &mut Cursor::new(SYSTEM),
        &mut Cursor::new(b"{\"name\":"),
        4096,
        &context,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, SourceFailureCode::TruncatedStream);
    assert_eq!(
        error.record_digest_scope,
        Some(DigestScope::ConsumedRecordPrefix)
    );
    let malformed = br#"{"name":"Synthetic Contract","id64":18446744073709551615,"coords":false}"#;
    let error = read_edsm_pair(
        &mut Cursor::new(malformed),
        &mut Cursor::new(BODIES),
        4096,
        &context,
    )
    .err()
    .unwrap();
    assert_eq!(error.stage, FailureStage::PublicSystem);
    assert_eq!(error.artifact_sha256, context.public_system.sha256);
    assert_eq!(error.record_sha256, Some(SourceDigest::of(malformed)));
}
