//! Independent quarantine eligibility: duplicate detection must not hide a hard bound.
use edda_sources::{
    ArtifactContext, FailureReason, QuarantineLimits, SourceFailureCode, StreamFailure,
    stream_spansh_quarantined,
};
use std::io::Cursor;

#[test]
fn duplicate_early_in_record_cannot_hide_a_later_object_key_limit() {
    for repeated in [false, true] {
        let mut record = String::from(
            r#"{"id64":1,"id64":2,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"extra":{"#,
        );
        for key in 0..=65536 {
            if key > 0 {
                record.push(',');
            }
            record.push_str(&format!("\"k{}\":0", if repeated { 0 } else { key }));
        }
        record.push_str("}}");
        let input = format!(
            "[{record},{{\"id64\":3,\"name\":\"Synthetic second\",\"coords\":{{\"x\":0,\"y\":0,\"z\":0}},\"bodies\":[]}}]"
        );
        let mut callbacks = 0;
        let result = stream_spansh_quarantined(
            &mut Cursor::new(input),
            2 * 1024 * 1024,
            &ArtifactContext::default(),
            QuarantineLimits {
                max_records: 8,
                max_diagnostic_bytes: 65536,
            },
            |_| -> Result<(), ()> {
                callbacks += 1;
                Ok(())
            },
        );
        match result {
            Err(StreamFailure::Source(error)) => {
                assert_eq!(error.code, SourceFailureCode::OversizedRecord);
                assert_eq!(error.reason, FailureReason::ObjectKeyLimit);
            }
            _ => panic!(
                "quarantine accepted a record whose later object exceeds the hard key budget"
            ),
        }
        assert_eq!(
            callbacks, 0,
            "hard source bounds cannot become recoverable diagnostics or permit later records"
        );
    }
}
