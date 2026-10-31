use edda_commander_state::{Projection, StoredRecord};
use serde_json::json;

fn apply(state: &mut Projection, sequence: u64, value: serde_json::Value) {
    let mut record:StoredRecord=serde_json::from_value(json!({"record":{"sequence":sequence,"file_id":"fixture","byte_offset":sequence*4096,"raw_line":format!("{value}\n"),"event_id":"fixture"},"received_at_unix":100+sequence})).unwrap();
    // Reduction has no transport-authentication responsibility; this fixture
    // keeps the opaque record exact and supplies already parsed game JSON.
    record.record.sequence = sequence;
    state.apply_parsed(&value, &record);
    state.processed_through = sequence;
}
#[test]
fn legacy_parser_fixture_records_the_existing_materials_type_bug() {
    let mut state = Projection {
        parser_version: 1,
        ..Default::default()
    };
    apply(
        &mut state,
        1,
        json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}]}),
    );
    apply(&mut state, 2, json!({"event":"Materials","Raw":false}));
    assert!(
        state.inventory_complete["Raw"],
        "legacy semantics changed without a versioned rebuild"
    );
    assert_eq!(state.material_inventory["Raw"]["polonium"], 13);
}
#[test]
fn corrected_parser_refuses_completeness_for_present_malformed_materials_categories() {
    let mut state = Projection {
        parser_version: 2,
        ..Default::default()
    };
    apply(
        &mut state,
        1,
        json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}],"Encoded":[{"Name":"datamined wake exceptions","Count":7}]}),
    );
    apply(&mut state, 2, json!({"event":"Materials","Raw":false}));
    assert!(
        !state.inventory_complete["Raw"],
        "present malformed Raw retained a false completeness claim"
    );
    assert!(
        state.inventory_complete["Encoded"],
        "absent category was invalidated"
    );
    assert_eq!(state.material_inventory["Raw"]["polonium"], 13);
}
#[test]
fn corrected_parser_validates_raw_source_time_before_body_text_sanitization() {
    for invalid in ["2000-01-01T00:00:00Z\0".to_owned(), "x".repeat(129)] {
        let mut corrected = Projection {
            parser_version: 2,
            ..Default::default()
        };
        apply(
            &mut corrected,
            1,
            json!({"event":"Location","timestamp":invalid,"SystemAddress":u64::MAX,"StarPos":[-1,2,3]}),
        );
        apply(
            &mut corrected,
            2,
            json!({"event":"Scan","timestamp":invalid,"BodyID":9007199254740993u64,"Landable":false}),
        );
        apply(
            &mut corrected,
            3,
            json!({"event":"ApproachBody","timestamp":invalid,"BodyID":9007199254740993u64}),
        );
        assert!(
            corrected
                .confirmed_location
                .as_ref()
                .unwrap()
                .observed_at
                .is_none()
        );
        let body = corrected.body_context.snapshot();
        assert_eq!(
            body["current_body"]["body_id"].as_u64(),
            Some(9007199254740993)
        );
        assert!(body["current_body"]["evidence"].is_object());
        assert!(body["current_body"]["evidence"]["observed_at"].is_null());
        assert!(body["last_scanned_body"]["dossier"]["scan"]["evidence"]["observed_at"].is_null());
        assert_eq!(
            body["last_scanned_body"]["dossier"]["scan"]["landable"],
            false
        );
        assert!(
            corrected
                .warnings
                .iter()
                .any(|code| code == "INVALID_SOURCE_TIMESTAMP")
        );
    }
}
