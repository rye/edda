use edda_sources::{
    ArtifactContext, DigestScope, FailureReason, QuarantineLimits, SourceDigest, SourceFailureCode,
    SourceRecord, StreamFailure, stream_spansh_checked, stream_spansh_quarantined,
};
use std::io::Cursor;
fn limits() -> QuarantineLimits {
    QuarantineLimits {
        max_records: 8,
        max_diagnostic_bytes: 16384,
    }
}
#[test]
fn semantic_complete_records_are_counted_and_quarantined_without_raw_diagnostics() {
    let bad = r#"{"name":"PRIVATE-NAME","id64":2,"coords":{"x":"PRIVATE-PATH","y":0,"z":0}}"#;
    let raw = format!("[{{\"name\":\"first\",\"id64\":1}},{bad},{{\"name\":\"last\",\"id64\":3}}]");
    let (mut valid, mut quarantined) = (vec![], vec![]);
    let report = stream_spansh_quarantined(
        &mut Cursor::new(raw.as_bytes()),
        4096,
        &ArtifactContext::default(),
        limits(),
        |event| {
            match event {
                SourceRecord::Accepted(s) => valid.push(s.system_address.unwrap().get()),
                SourceRecord::Quarantined(e) => quarantined.push(e),
            }
            Ok::<_, ()>(())
        },
    )
    .unwrap();
    assert_eq!(valid, [1, 3]);
    assert_eq!(
        (report.seen, report.accepted, report.quarantined),
        (3, 2, 1)
    );
    let error = &quarantined[0];
    assert_eq!(error.record_ordinal, Some(2));
    assert_eq!(error.reason, FailureReason::InvalidValues);
    assert_eq!(error.record_sha256, Some(SourceDigest::of(bad.as_bytes())));
    assert_eq!(error.record_digest_scope, Some(DigestScope::CompleteRecord));
    assert!(!format!("{error} {error:?}").contains("PRIVATE"));
    assert!(
        stream_spansh_checked(
            &mut Cursor::new(raw.as_bytes()),
            4096,
            &ArtifactContext::default(),
            |_| Ok::<_, ()>(())
        )
        .is_err()
    );
}
#[test]
fn duplicate_keys_require_independent_full_json_grammar_before_recovery() {
    let mut dispositions = vec![];
    let report = stream_spansh_quarantined(
        &mut Cursor::new(br#"[{"name":"bad","id64":-1,"id64":2},{"name":"good"}]"#),
        4096,
        &ArtifactContext::default(),
        limits(),
        |e| {
            dispositions.push(matches!(e, SourceRecord::Quarantined(_)));
            Ok::<_, ()>(())
        },
    )
    .unwrap();
    assert_eq!(dispositions, [true, false]);
    assert_eq!(report.quarantined, 1);
    let mut called = 0;
    assert!(
        stream_spansh_quarantined(
            &mut Cursor::new(br#"[{"name":"bad","id64":-1,"id64":2,"broken":},{"name":"never"}]"#),
            4096,
            &ArtifactContext::default(),
            limits(),
            |_| {
                called += 1;
                Ok::<_, ()>(())
            }
        )
        .is_err()
    );
    assert_eq!(called, 0);
}
#[test]
fn corrupted_or_truncated_framing_and_record_bounds_never_certify_eof() {
    for raw in [
        br#"[{"name":false},]"#.as_slice(),
        br#"[{"name":false},{"name":"unfinished"}"#,
        br#"[{"name":false} {"name":"missing separator"}]"#,
        br#"[{"name":false},{"name":"mismatched"}]{}"#,
        br#"[{"name":false},{"name":} ]"#,
    ] {
        assert!(
            stream_spansh_quarantined(
                &mut Cursor::new(raw),
                4096,
                &ArtifactContext::default(),
                limits(),
                |_| Ok::<_, ()>(())
            )
            .is_err()
        );
    }
    let error = stream_spansh_quarantined(
        &mut Cursor::new(br#"[{"name":"over budget"}]"#),
        8,
        &ArtifactContext::default(),
        limits(),
        |_| Ok::<_, ()>(()),
    )
    .unwrap_err();
    assert!(matches!(error,StreamFailure::Source(e) if e.code==SourceFailureCode::OversizedRecord));
}
#[test]
fn bounded_diagnostics_and_consumer_errors_abort_instead_of_skipping() {
    for limits in [
        QuarantineLimits {
            max_records: 1,
            max_diagnostic_bytes: 16384,
        },
        QuarantineLimits {
            max_records: 8,
            max_diagnostic_bytes: 1,
        },
    ] {
        let mut count = 0;
        let error = stream_spansh_quarantined(
            &mut Cursor::new(br#"[{"name":false},{"name":false},{"name":"never"}]"#),
            4096,
            &ArtifactContext::default(),
            limits,
            |_| {
                count += 1;
                Ok::<_, ()>(())
            },
        )
        .unwrap_err();
        assert!(count <= 1);
        assert!(
            matches!(error,StreamFailure::Source(e) if e.reason==FailureReason::DiagnosticLimit)
        );
    }
    let mut input = Cursor::new(br#"[{"name":false},{"name":"never"}]"#);
    let error = stream_spansh_quarantined(
        &mut input,
        4096,
        &ArtifactContext::default(),
        limits(),
        |_| Err("PRIVATE-WRITE-FAILURE"),
    )
    .unwrap_err();
    assert!(!format!("{error} {error:?}").contains("PRIVATE"));
    assert!(matches!(
        error,
        StreamFailure::Consumer {
            error: "PRIVATE-WRITE-FAILURE",
            ..
        }
    ));
    assert!(input.position() < input.get_ref().len() as u64);
}
